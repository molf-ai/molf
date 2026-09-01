//! Variant 2: JSON, temp file + rename, no fsync anywhere
//! (the way paneflow and herdr do it).

use state_model::{run_cli, AppState, Store};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

struct JsonPlain {
    dir: PathBuf,
}

fn estr<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

impl Store for JsonPlain {
    fn open(dir: &Path) -> Result<Self, String> {
        fs::create_dir_all(dir).map_err(estr)?;
        Ok(Self { dir: dir.to_path_buf() })
    }

    fn write(&mut self, state: &AppState) -> Result<(), String> {
        let bytes = serde_json::to_vec(state).map_err(estr)?;
        let tmp = self.dir.join("state.json.tmp");
        let dst = self.dir.join("state.json");
        let mut f = File::create(&tmp).map_err(estr)?;
        f.write_all(&bytes).map_err(estr)?;
        drop(f);
        fs::rename(&tmp, &dst).map_err(estr)?;
        Ok(())
    }

    fn read_full(&mut self) -> Result<AppState, String> {
        let bytes = fs::read(self.dir.join("state.json")).map_err(estr)?;
        serde_json::from_slice(&bytes).map_err(estr)
    }
}

fn main() {
    run_cli::<JsonPlain>();
}
