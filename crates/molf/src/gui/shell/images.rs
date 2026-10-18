//! The images projects are marked with (S12, D393): a website's favicon or
//! an image by its address, fetched once by the window and kept in its state
//! folder, `icons/`, by a hash of the address. Until it is there — and when
//! it cannot be had — the project's initial stands in; a failed fetch is
//! tried again by the next window process, not by this one.
//!
//! Fetched by the system's `curl`, as Orca's state is read by its `sqlite3`
//! and hosts are reached by its `ssh`: the window links no HTTP client and
//! no TLS of its own (D101). `https` only, redirects included; a time limit,
//! a size limit, and bytes that are not an image are thrown away.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
};

use gpui_kit::Context;
use molf_core::projects::Mark;

use super::Shell;

/// How an image is fetched to a file: `curl` in the window, a stand-in in
/// the tests (TS2), which must not reach the network.
pub type Fetch = Arc<dyn Fn(&str, &Path) -> Result<(), String> + Send + Sync>;

/// The most an image may weigh: a favicon is a few kilobytes, a logo a few
/// dozen.
const MOST: u64 = 512 * 1024;
/// Seconds for the whole fetch, and for the connection alone.
const WAIT: &str = "20";
const CONNECT: &str = "10";

/// What the window has of each image, by its address.
#[derive(Default)]
pub(in crate::gui) struct Images {
    by_url: HashMap<String, State>,
}

#[derive(Debug, Clone, PartialEq)]
enum State {
    Fetching,
    Ready(PathBuf),
    Failed,
}

/// Where the image of `url` is kept under the state folder `state`.
pub fn cached(state: &Path, url: &str) -> PathBuf {
    // FNV-1a: the same file for the same address in every build.
    let hash = url.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
    state.join("icons").join(format!("{hash:016x}"))
}

/// `url` into `to` through `curl`: into a file beside it first, moved in
/// place only once it is whole and an image.
pub fn fetch_with_curl(url: &str, to: &Path) -> Result<(), String> {
    let url = molf_core::projects::https(url).ok_or_else(|| format!("not an https address: {url}"))?;
    if let Some(folder) = to.parent() {
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    }
    let part = to.with_extension("part");
    let program = if Path::new("/usr/bin/curl").is_file() { "/usr/bin/curl" } else { "curl" };
    let mut curl = Command::new(program);
    curl.args(["--fail", "--silent", "--show-error", "--location", "--max-redirs", "5"])
        .args(["--proto", "=https", "--proto-redir", "=https"])
        // The address is one address: `[1-9]` and `{a,b}` in it are not
        // curl's ranges to fetch many.
        .arg("--globoff")
        .args(["--connect-timeout", CONNECT, "--max-time", WAIT])
        .arg("--max-filesize")
        .arg(MOST.to_string())
        .arg("--output")
        .arg(&part)
        .arg(url)
        .stdin(Stdio::null());
    molf_platform::process::no_console(&mut curl);
    let output = curl.output().map_err(|e| format!("curl: {e}"));
    let kept = output.and_then(|output| {
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
        }
        let bytes = std::fs::read(&part).map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MOST || !an_image(&bytes) {
            return Err(format!("{} bytes that are not an image", bytes.len()));
        }
        std::fs::rename(&part, to).map_err(|e| e.to_string())
    });
    if kept.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    kept
}

/// Whether `bytes` start as an image GPUI draws: PNG, JPEG, GIF, WebP, ICO,
/// BMP or SVG. An error page answered with a success is none of them.
pub fn an_image(bytes: &[u8]) -> bool {
    let starts = |magic: &[u8]| bytes.starts_with(magic);
    let raster = starts(b"\x89PNG\r\n\x1a\n")
        || starts(b"\xff\xd8\xff")
        || starts(b"GIF87a")
        || starts(b"GIF89a")
        || (starts(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"))
        || starts(b"\0\0\x01\0")
        || starts(b"BM");
    if raster {
        return true;
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]);
    let head = head.trim_start_matches('\u{feff}').trim_start();
    (head.starts_with("<svg") || head.starts_with("<?xml")) && head.contains("<svg")
}

impl Shell {
    /// Every image a project is marked with, fetched unless it is kept
    /// already or was asked for in this run: at the start, and whenever the
    /// settings change.
    pub(in crate::gui) fn fetch_images(&mut self, cx: &mut Context<Self>) {
        let urls: Vec<String> = self
            .settings()
            .projects
            .iter()
            .filter_map(|project| Mark::parse(project.icon.as_deref()?)?.image())
            .collect();
        for url in urls {
            if self.images.by_url.contains_key(&url) {
                continue;
            }
            let path = cached(&self.dirs.state, &url);
            if path.is_file() {
                self.images.by_url.insert(url, State::Ready(path));
                continue;
            }
            self.images.by_url.insert(url.clone(), State::Fetching);
            let fetch = self.fetch_image.clone();
            let (asked, to) = (url.clone(), path.clone());
            let fetched = cx.background_executor().spawn(async move { fetch(&asked, &to) });
            cx.spawn(async move |this, cx| {
                let result = fetched.await;
                let _ = this.update(cx, |shell, cx| {
                    let state = match result {
                        Ok(()) => State::Ready(path),
                        Err(error) => {
                            tracing::warn!(url = %url, "a project's image was not fetched: {error}");
                            State::Failed
                        }
                    };
                    shell.images.by_url.insert(url, state);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// The file of the image the mark `icon` names, once the window has it.
    pub fn image_of(&self, icon: &str) -> Option<&Path> {
        let url = Mark::parse(icon)?.image()?;
        match self.images.by_url.get(&url)? {
            State::Ready(path) => Some(path),
            State::Fetching | State::Failed => None,
        }
    }
}

#[cfg(test)]
pub(in crate::gui) mod tests {
    use super::*;

    /// A PNG of one pixel in the focus colour: what the tests' stand-in
    /// "fetches".
    pub const PIXEL: [u8; 70] = [
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00,
        0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00,
        0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xa8, 0x5a, 0xf4, 0xfd, 0x3f, 0x00, 0x06, 0xc0, 0x03, 0x13,
        0xcf, 0xe3, 0x70, 0x2a, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    /// The tests' fetch: an address with `ok.` in it gives the pixel, any
    /// other fails, and nothing leaves the machine.
    pub fn stand_in() -> Fetch {
        Arc::new(|url: &str, to: &Path| {
            if !url.contains("ok.") {
                return Err("no network in the tests".into());
            }
            std::fs::create_dir_all(to.parent().unwrap()).map_err(|e| e.to_string())?;
            std::fs::write(to, PIXEL).map_err(|e| e.to_string())
        })
    }

    #[test]
    fn only_an_image_is_kept() {
        assert!(an_image(&PIXEL));
        assert!(an_image(b"\xff\xd8\xff\xe0rest"));
        assert!(an_image(b"RIFF\0\0\0\0WEBPVP8 "));
        assert!(an_image(b"\0\0\x01\0\x01\0"));
        assert!(an_image(b"\xef\xbb\xbf<?xml version=\"1.0\"?>\n<svg xmlns=\"\"></svg>"));
        assert!(!an_image(b"<!doctype html><html>Not found</html>"));
        assert!(!an_image(b"RIFF\0\0\0\0WAVEfmt "));
        assert!(!an_image(b""));
    }

    #[test]
    fn an_image_is_kept_by_its_address() {
        let state = Path::new("/state");
        let a = cached(state, "https://www.google.com/s2/favicons?sz=64&domain=goloveai.com");
        assert!(a.starts_with("/state/icons"));
        assert_eq!(a, cached(state, "https://www.google.com/s2/favicons?sz=64&domain=goloveai.com"));
        assert_ne!(a, cached(state, "https://www.google.com/s2/favicons?sz=64&domain=undress.app"));
    }

    /// The address is checked before anything runs: `curl` is never handed
    /// an option or another scheme.
    #[test]
    fn only_https_is_fetched() {
        let temp = tempfile::tempdir().unwrap();
        let to = temp.path().join("icons/x");
        assert!(fetch_with_curl("--output=/etc/passwd", &to).is_err());
        assert!(fetch_with_curl("http://example.com/a.png", &to).is_err());
        assert!(fetch_with_curl("file:///etc/passwd", &to).is_err());
        assert!(!to.exists());
    }
}
