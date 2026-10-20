//! Folder overrides survive daemon restarts; the shell mirror is disposable.

use molf_platform::{
    Dirs,
    persist::{self, Clearance, Loaded, Versioned},
};
use molf_proto::{ProjectAccount, Provider};
use serde::{Deserialize, Serialize};
use std::{io, path::PathBuf};

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
struct Document {
    version: u32,
    projects: Vec<ProjectAccount>,
}

impl Versioned for Document {
    const VERSION: u32 = 1;
}

pub struct Projects {
    kept: PathBuf,
    runtime: PathBuf,
    provider: Provider,
    // Retain the loader's permission: unreadable evidence is never replaced.
    clearance: Option<Clearance>,
    pub list: Vec<ProjectAccount>,
}

impl Projects {
    pub fn open(dirs: &Dirs, provider: Provider) -> Self {
        let kept = dirs.state.join(format!("{}-account-projects.json", super::agent(provider).name()));
        let (list, clearance) = match persist::load::<Document>(&kept) {
            Loaded::Ok(doc, clearance) => (doc.projects, Some(clearance)),
            Loaded::Absent(clearance) => (Vec::new(), Some(clearance)),
            Loaded::SetAside { clearance, reason, .. } => {
                tracing::warn!(?provider, "project accounts set aside: {reason}");
                (Vec::new(), Some(clearance))
            }
            Loaded::Kept { reason } => {
                tracing::warn!(?provider, "project accounts cannot be read: {reason}");
                (Vec::new(), None)
            }
        };
        Self { kept, runtime: dirs.runtime.clone(), provider, clearance, list }
    }

    pub fn write(&mut self, projects: Vec<ProjectAccount>) -> io::Result<()> {
        if self.clearance.is_none() {
            return Err(io::Error::other("project accounts file cannot be replaced"));
        }
        let document = Document { version: Document::VERSION, projects };
        molf_platform::atomic::write(&self.kept, &serde_json::to_vec_pretty(&document)?)?;
        self.list = document.projects;
        Ok(())
    }

    pub fn mirror(&self, home: Option<&std::path::Path>) -> io::Result<()> {
        let default = home.map(|home| home.join(self.provider.folder()));
        let projects: Vec<_> = self
            .list
            .iter()
            .map(|p| {
                let account = p.account.as_path();
                let is_default = default.as_ref().is_some_and(|d| super::same_dir(d, account));
                (p.folder.as_path(), (!is_default).then_some(account))
            })
            .collect();
        molf_agents::write_project_accounts(&self.runtime, super::agent(self.provider), &projects)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use molf_proto::{Accounts, WirePath};

    fn project(folder: &str, account: &str) -> ProjectAccount {
        ProjectAccount { folder: folder.into(), account: account.into() }
    }

    #[test]
    fn the_closest_folder_wins_on_component_boundaries() {
        let mut state = Accounts { active: "/default".into(), ..Default::default() };
        state.folders.projects = vec![project("/work/app", "/one"), project("/work/app/nested", "/two")];
        for (cwd, expected) in [
            ("/work/app", "/one"),
            ("/work/app/src", "/one"),
            ("/work/app/nested/src", "/two"),
            ("/work/apple", "/default"),
            ("/elsewhere", "/default"),
        ] {
            assert_eq!(state.account_for(cwd.as_ref()), &WirePath::from(expected));
        }
    }

    #[test]
    fn folder_choices_survive_and_removal_is_persisted() {
        let temp = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(temp.path().join("c"), temp.path().join("s"), temp.path().join("r"));
        let mut choices = Projects::open(&dirs, Provider::Claude);
        let list = vec![project("/work/app", "/h/.claude-work")];
        choices.write(list.clone()).unwrap();
        assert_eq!(Projects::open(&dirs, Provider::Claude).list, list);
        assert!(Projects::open(&dirs, Provider::Codex).list.is_empty());
        choices.write(Vec::new()).unwrap();
        assert!(Projects::open(&dirs, Provider::Claude).list.is_empty());
        choices.mirror(None).unwrap();
        assert!(molf_agents::project_accounts_file(&dirs.runtime, molf_agents::Agent::Claude).is_file());
    }

    #[test]
    fn unreadable_state_is_kept_and_corrupt_state_is_set_aside() {
        let temp = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(temp.path().join("c"), temp.path().join("s"), temp.path().join("r"));
        let path = dirs.state.join("claude-account-projects.json");
        std::fs::create_dir_all(&path).unwrap();
        let mut choices = Projects::open(&dirs, Provider::Claude);
        assert!(choices.write(vec![project("/work", "/account")]).is_err());
        assert!(path.is_dir());
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, b"not json").unwrap();
        let mut choices = Projects::open(&dirs, Provider::Claude);
        assert!(choices.list.is_empty());
        let evidence = std::fs::read_dir(&dirs.state)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.file_name().unwrap().to_string_lossy().contains(".unusable-"))
            .unwrap();
        assert_eq!(std::fs::read(&evidence).unwrap(), b"not json");
        choices.write(vec![project("/work", "/account")]).unwrap();
        assert_eq!(Projects::open(&dirs, Provider::Claude).list, choices.list);
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_folder_paths_survive_json() {
        use std::os::unix::ffi::OsStringExt;
        let temp = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(temp.path().join("c"), temp.path().join("s"), temp.path().join("r"));
        let folder = PathBuf::from(std::ffi::OsString::from_vec(b"/work/\xff".to_vec()));
        let list = vec![ProjectAccount { folder: folder.into(), account: "/h/.claude".into() }];
        Projects::open(&dirs, Provider::Claude).write(list.clone()).unwrap();
        assert_eq!(Projects::open(&dirs, Provider::Claude).list, list);
    }
}
