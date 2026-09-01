//! Variant 3: redb, one record per window (key = window id,
//! value = JSON-serialized window tree), commit on every change.

use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
use state_model::{run_cli, AppState, Store, Window};
use std::path::Path;

const WINDOWS: TableDefinition<u64, &[u8]> = TableDefinition::new("windows");
const META: TableDefinition<&str, u64> = TableDefinition::new("meta");

struct RedbStore {
    db: Database,
}

fn estr<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

impl Store for RedbStore {
    fn open(dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(dir).map_err(estr)?;
        let db = Database::create(dir.join("state.redb")).map_err(estr)?;
        Ok(Self { db })
    }

    fn write(&mut self, state: &AppState) -> Result<(), String> {
        let txn = self.db.begin_write().map_err(estr)?;
        {
            let mut wt = txn.open_table(WINDOWS).map_err(estr)?;
            for w in &state.windows {
                let bytes = serde_json::to_vec(w).map_err(estr)?;
                wt.insert(w.id, bytes.as_slice()).map_err(estr)?;
            }
            let mut mt = txn.open_table(META).map_err(estr)?;
            mt.insert("generation", state.generation).map_err(estr)?;
        }
        txn.commit().map_err(estr)?;
        Ok(())
    }

    fn read_full(&mut self) -> Result<AppState, String> {
        let txn = self.db.begin_read().map_err(estr)?;
        let mt = txn.open_table(META).map_err(estr)?;
        let generation = mt
            .get("generation")
            .map_err(estr)?
            .ok_or("no generation in meta")?
            .value();
        let wt = txn.open_table(WINDOWS).map_err(estr)?;
        let mut windows: Vec<Window> = Vec::new();
        for item in wt.iter().map_err(estr)? {
            let (_, v) = item.map_err(estr)?;
            windows.push(serde_json::from_slice(v.value()).map_err(estr)?);
        }
        windows.sort_by_key(|w| w.id);
        Ok(AppState { generation, windows })
    }
}

fn main() {
    run_cli::<RedbStore>();
}
