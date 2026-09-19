use crate::wire::*;
use std::{
    collections::hash_map::DefaultHasher,
    ffi::CString,
    fs::{File, OpenOptions},
    hash::{Hash, Hasher},
    io::Read,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
    path::{Component, Path, PathBuf},
};

pub fn revision(data: impl Hash) -> u64 {
    let mut hash = DefaultHasher::new();
    data.hash(&mut hash);
    hash.finish()
}

pub struct Root {
    pub canonical: PathBuf,
    directory: File,
}
impl Root {
    pub fn new(path: &Path) -> Result<Self, Fault> {
        let canonical = std::fs::canonicalize(path)?;
        let directory = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(&canonical)?;
        Ok(Self {
            canonical,
            directory,
        })
    }
    pub fn resolve(&self, relative: &Path) -> Result<PathBuf, Fault> {
        if relative.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        }) {
            return Err(Fault::OutsideRoot);
        }
        let current = std::fs::metadata(&self.canonical)?;
        let pinned = self.directory.metadata()?;
        if (current.dev(), current.ino()) != (pinned.dev(), pinned.ino()) {
            return Err(Fault::Changed);
        }
        let resolved = std::fs::canonicalize(self.canonical.join(relative))?;
        if !resolved.starts_with(&self.canonical) {
            return Err(Fault::OutsideRoot);
        }
        Ok(resolved)
    }
    pub fn open(&self, relative: &Path) -> Result<File, Fault> {
        let resolved = self.resolve(relative)?;
        let components: Vec<_> = resolved
            .strip_prefix(&self.canonical)
            .map_err(|_| Fault::OutsideRoot)?
            .components()
            .collect();
        let mut current = self.directory.try_clone()?;
        // Canonicalization alone is racy. Walk again from the pinned root fd,
        // refusing substituted symlinks at every component, including parents.
        for (i, component) in components.iter().enumerate() {
            let name =
                CString::new(component.as_os_str().as_bytes()).map_err(|_| Fault::Unsupported)?;
            let flags = libc::O_RDONLY
                | libc::O_CLOEXEC
                | libc::O_NOFOLLOW
                | libc::O_NONBLOCK
                | if i + 1 < components.len() {
                    libc::O_DIRECTORY
                } else {
                    0
                };
            let fd = unsafe { libc::openat(current.as_raw_fd(), name.as_ptr(), flags) };
            if fd < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            current = unsafe { File::from_raw_fd(fd) };
        }
        Ok(current)
    }
    pub fn list(
        &self,
        path: &Path,
        offset: usize,
        expected: Option<u64>,
        page_size: usize,
    ) -> Result<Page, Fault> {
        if page_size == 0 || (offset != 0 && expected.is_none()) {
            return Err(Fault::Changed);
        }
        let directory = self.open(path)?;
        if !directory.metadata()?.is_dir() {
            return Err(Fault::Unsupported);
        }
        // Linux spike: enumeration follows the pinned fd, not a pathname a
        // concurrent rename could redirect. Darwin needs its fdopendir adapter.
        let fd_path = PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd()));
        let mut entries = Vec::new();
        let mut identities = Vec::new();
        for entry in std::fs::read_dir(fd_path)? {
            let entry = entry?;
            let name = entry.file_name();
            let relative = path.join(&name);
            let meta = std::fs::symlink_metadata(entry.path())?;
            let symlink = meta.file_type().is_symlink();
            let target = if symlink {
                self.resolve(&relative).ok()
            } else {
                None
            };
            let directory = if symlink {
                target.as_ref().is_some_and(|p| p.is_dir())
            } else {
                meta.is_dir()
            };
            // A link to an ancestor would indefinitely reintroduce the branch.
            let cycle = target
                .as_ref()
                .is_some_and(|p| self.canonical.join(path).starts_with(p));
            identities.push((
                name.as_bytes().to_vec(),
                meta.ino(),
                meta.len(),
                meta.mtime(),
                meta.mtime_nsec(),
            ));
            entries.push(Entry {
                path: PathBytes::new(relative),
                name: name.to_string_lossy().into_owned(),
                directory,
                symlink,
                accessible: (!symlink || target.is_some()) && !cycle,
            });
        }
        identities.sort();
        let rev = revision(identities);
        if expected.is_some_and(|v| v != rev) {
            return Err(Fault::Changed);
        }
        entries.sort_by(|a, b| b.directory.cmp(&a.directory).then(a.path.cmp(&b.path)));
        let total = entries.len();
        if offset > total {
            return Err(Fault::Changed);
        }
        let end = offset.saturating_add(page_size).min(total);
        let next = (end < total).then_some(end);
        Ok(Page {
            entries: entries.drain(offset..end).collect(),
            revision: rev,
            next,
            total,
        })
    }
    pub fn read(&self, path: &Path) -> Result<Document, Fault> {
        let mut file = self.open(path)?;
        let before = file.metadata()?;
        if !before.is_file() {
            return Err(Fault::Unsupported);
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        let after = file.metadata()?;
        if (
            before.len(),
            before.mtime(),
            before.mtime_nsec(),
            before.ctime(),
            before.ctime_nsec(),
        ) != (
            after.len(),
            after.mtime(),
            after.mtime_nsec(),
            after.ctime(),
            after.ctime_nsec(),
        ) {
            return Err(Fault::Changed);
        }
        // Reject a concurrently replaced pathname rather than presenting the
        // old inode as a fresh version of the current document.
        let current = self.open(path)?.metadata()?;
        if (after.dev(), after.ino()) != (current.dev(), current.ino()) {
            return Err(Fault::Changed);
        }
        if bytes.contains(&0) {
            return Err(Fault::Binary);
        }
        let revision = revision(&bytes);
        let len = bytes.len();
        let text = String::from_utf8(bytes).map_err(|_| Fault::InvalidEncoding)?;
        Ok(Document {
            text,
            revision,
            bytes: len,
        })
    }
}

pub fn execute(request: &Request) -> Payload {
    let result = Root::new(&request.root.path()).and_then(|root| match &request.operation {
        Operation::List {
            path,
            offset,
            revision,
            page_size,
        } => root
            .list(&path.path(), *offset, *revision, *page_size)
            .map(Payload::Page),
        Operation::Read { path } => root.read(&path.path()).map(Payload::Document),
        _ => Ok(Payload::Watching),
    });
    result.unwrap_or_else(Payload::Error)
}
