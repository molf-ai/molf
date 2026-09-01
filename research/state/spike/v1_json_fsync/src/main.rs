//! Variant 1: JSON, atomic replace with the full ritual:
//! temp file in the same dir -> sync_all -> rename -> fsync of the directory.

use state_model::{run_cli, AppState, Store};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

struct JsonFsync {
    dir: PathBuf,
}

fn estr<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

impl Store for JsonFsync {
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
        f.sync_all().map_err(estr)?;
        drop(f);
        fs::rename(&tmp, &dst).map_err(estr)?;
        // fsync the directory so the rename itself is durable
        File::open(&self.dir).map_err(estr)?.sync_all().map_err(estr)?;
        Ok(())
    }

    fn read_full(&mut self) -> Result<AppState, String> {
        let bytes = fs::read(self.dir.join("state.json")).map_err(estr)?;
        serde_json::from_slice(&bytes).map_err(estr)
    }
}

/// Price of a single fsync on this machine, three flavours:
/// sync_all after append (file grows, metadata dirty),
/// sync_all after in-place overwrite, sync_data after in-place overwrite.
fn fsync_bench(dir: &Path, n: usize) {
    use std::io::Seek;
    fs::create_dir_all(dir).unwrap();

    let mut f = File::create(dir.join("fsync_append")).unwrap();
    let mut durs = Vec::with_capacity(n);
    for i in 0..n {
        f.write_all(format!("probe {:08}\n", i).as_bytes()).unwrap();
        let t = Instant::now();
        f.sync_all().unwrap();
        durs.push(t.elapsed());
    }
    state_model::print_percentiles("sync_all_after_append", &mut durs);

    let mut f = File::create(dir.join("fsync_inplace")).unwrap();
    f.write_all(&[0u8; 64]).unwrap();
    f.sync_all().unwrap();
    let mut durs = Vec::with_capacity(n);
    for i in 0..n {
        f.seek(std::io::SeekFrom::Start(0)).unwrap();
        f.write_all(format!("probe {:08} xxxxxxxx\n", i).as_bytes()).unwrap();
        let t = Instant::now();
        f.sync_all().unwrap();
        durs.push(t.elapsed());
    }
    state_model::print_percentiles("sync_all_inplace", &mut durs);

    let mut durs = Vec::with_capacity(n);
    for i in 0..n {
        f.seek(std::io::SeekFrom::Start(0)).unwrap();
        f.write_all(format!("probe {:08} yyyyyyyy\n", i).as_bytes()).unwrap();
        let t = Instant::now();
        f.sync_data().unwrap();
        durs.push(t.elapsed());
    }
    state_model::print_percentiles("sync_data_inplace", &mut durs);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() >= 3 && args[1] == "fsync-bench" {
        fsync_bench(Path::new(&args[2]), 1000);
        return;
    }
    run_cli::<JsonFsync>();
}
