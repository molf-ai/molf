use crate::registry::Registry;
use molf_plugin_runtime::{Lab, Sessions};
use molf_proto::{CallResult, ErrorCode, SessionInfo, plugin::PluginRequest};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

pub type Shared = Option<Arc<Mutex<Lab>>>;
struct SessionFacade(Arc<Registry>);
impl Sessions for SessionFacade {
    fn exists(&self, id: u64) -> bool {
        self.0
            .get(molf_proto::SessionId(id))
            .is_some_and(|e| e.session.is_alive())
    }
    fn open_log(&self, root: &str, path: &Path) -> anyhow::Result<SessionInfo> {
        // A log viewer is an ordinary PTY session: the window only receives its id.
        let entry = self.0.spawn(
            root.into(),
            Some("tail".into()),
            vec![
                "-n".into(),
                "+1".into(),
                "-F".into(),
                "--".into(),
                path.to_string_lossy().into_owned(),
            ],
            100,
            30,
            Some("Plugin job log".into()),
            Some(2000),
            None,
        )?;
        Ok(entry.info())
    }
}
pub fn start(registry: Arc<Registry>) -> Shared {
    let directory = std::env::var_os("MOLF_LAB_PLUGINS")?;
    let logs = crate::paths::runtime_dir().join("logs");
    match Lab::load(
        Path::new(&directory),
        &logs,
        Arc::new(SessionFacade(registry)),
    ) {
        Ok(lab) => {
            let lab = Arc::new(Mutex::new(lab));
            let weak = Arc::downgrade(&lab);
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_millis(16));
                    let Some(lab) = weak.upgrade() else { break };
                    lab.lock().unwrap().pump();
                }
            });
            Some(lab)
        }
        Err(error) => {
            eprintln!("Plugin lab failed to load: {error:#}");
            None
        }
    }
}
pub fn call(shared: &Shared, owner: u64, request: PluginRequest) -> CallResult {
    let Some(lab) = shared else {
        return CallResult::Error {
            code: ErrorCode::Failed,
            message: "Plugin lab is unavailable; set MOLF_LAB_PLUGINS and restart this daemon"
                .into(),
        };
    };
    match lab.lock().unwrap().request(owner, request) {
        Ok(snapshot) => CallResult::Plugin { snapshot },
        Err(e) => CallResult::Error {
            code: ErrorCode::Refused,
            message: e.to_string(),
        },
    }
}
