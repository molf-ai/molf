//! Variant 4: rusqlite (bundled), WAL + synchronous=NORMAL,
//! Zed-like schema (windows / pane_groups / panes / tabs),
//! a write = delete the window subtree and reinsert it, in one transaction.

use rusqlite::{params, Connection, Transaction};
use state_model::{run_cli, AppState, Pane, PaneNode, Store, Tab, Window};
use std::collections::HashMap;
use std::path::Path;

const SEP: char = '\u{1f}'; // unit separator for list columns
const KV: char = '\u{1e}'; // record separator for key=value pairs

struct SqliteStore {
    conn: Connection,
}

fn estr<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

impl Store for SqliteStore {
    fn open(dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(dir).map_err(estr)?;
        let conn = Connection::open(dir.join("state.sqlite")).map_err(estr)?;
        conn.pragma_update(None, "journal_mode", "WAL").map_err(estr)?;
        conn.pragma_update(None, "synchronous", "NORMAL").map_err(estr)?;
        conn.pragma_update(None, "foreign_keys", "ON").map_err(estr)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS windows(
                 id INTEGER PRIMARY KEY,
                 x REAL, y REAL, w REAL, h REAL);
             CREATE TABLE IF NOT EXISTS pane_groups(
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 window_id INTEGER NOT NULL REFERENCES windows(id) ON DELETE CASCADE,
                 parent_id INTEGER REFERENCES pane_groups(id) ON DELETE CASCADE,
                 position INTEGER NOT NULL,
                 axis INTEGER NOT NULL,
                 ratios TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS panes(
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 window_id INTEGER NOT NULL REFERENCES windows(id) ON DELETE CASCADE,
                 parent_id INTEGER REFERENCES pane_groups(id) ON DELETE CASCADE,
                 position INTEGER NOT NULL,
                 orig_id INTEGER NOT NULL,
                 active_tab INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS tabs(
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 pane_id INTEGER NOT NULL REFERENCES panes(id) ON DELETE CASCADE,
                 position INTEGER NOT NULL,
                 orig_id INTEGER NOT NULL,
                 title TEXT NOT NULL,
                 cwd TEXT NOT NULL,
                 shell TEXT NOT NULL,
                 scrollback INTEGER NOT NULL,
                 recent_dirs TEXT NOT NULL,
                 env TEXT NOT NULL);",
        )
        .map_err(estr)?;
        Ok(Self { conn })
    }

    fn write(&mut self, state: &AppState) -> Result<(), String> {
        let tx = self.conn.transaction().map_err(estr)?;
        for w in &state.windows {
            tx.execute("DELETE FROM windows WHERE id = ?1", params![w.id])
                .map_err(estr)?;
            tx.execute(
                "INSERT INTO windows(id, x, y, w, h) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![w.id, w.x, w.y, w.w, w.h],
            )
            .map_err(estr)?;
            insert_node(&tx, w.id, None, 0, &w.root)?;
        }
        tx.execute(
            "INSERT OR REPLACE INTO meta(key, value) VALUES ('generation', ?1)",
            params![state.generation],
        )
        .map_err(estr)?;
        tx.commit().map_err(estr)?;
        Ok(())
    }

    fn read_full(&mut self) -> Result<AppState, String> {
        let conn = &self.conn;
        let generation: u64 = conn
            .query_row("SELECT value FROM meta WHERE key = 'generation'", [], |r| {
                r.get(0)
            })
            .map_err(estr)?;

        // groups: window_id -> parent(-1 for root) -> [(rowid, position, axis, ratios)]
        let mut groups: HashMap<(u64, i64), Vec<(i64, i64, u8, String)>> = HashMap::new();
        {
            let mut st = conn
                .prepare_cached(
                    "SELECT id, window_id, COALESCE(parent_id, -1), position, axis, ratios \
                     FROM pane_groups",
                )
                .map_err(estr)?;
            let rows = st
                .query_map([], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, u64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, u8>(4)?,
                        r.get::<_, String>(5)?,
                    ))
                })
                .map_err(estr)?;
            for row in rows {
                let (id, win, parent, pos, axis, ratios) = row.map_err(estr)?;
                groups.entry((win, parent)).or_default().push((id, pos, axis, ratios));
            }
        }

        // panes: window_id -> parent -> [(rowid, position, orig_id, active_tab)]
        let mut panes: HashMap<(u64, i64), Vec<(i64, i64, u64, u32)>> = HashMap::new();
        {
            let mut st = conn
                .prepare_cached(
                    "SELECT id, window_id, COALESCE(parent_id, -1), position, orig_id, active_tab \
                     FROM panes",
                )
                .map_err(estr)?;
            let rows = st
                .query_map([], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, u64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, u64>(4)?,
                        r.get::<_, u32>(5)?,
                    ))
                })
                .map_err(estr)?;
            for row in rows {
                let (id, win, parent, pos, orig, active) = row.map_err(estr)?;
                panes.entry((win, parent)).or_default().push((id, pos, orig, active));
            }
        }

        // tabs: pane rowid -> [(position, Tab)]
        let mut tabs: HashMap<i64, Vec<(i64, Tab)>> = HashMap::new();
        {
            let mut st = conn
                .prepare_cached(
                    "SELECT pane_id, position, orig_id, title, cwd, shell, scrollback, \
                     recent_dirs, env FROM tabs",
                )
                .map_err(estr)?;
            let rows = st
                .query_map([], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, u64>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, u64>(6)?,
                        r.get::<_, String>(7)?,
                        r.get::<_, String>(8)?,
                    ))
                })
                .map_err(estr)?;
            for row in rows {
                let (pane_id, pos, orig, title, cwd, shell, sb, rd, env) = row.map_err(estr)?;
                let tab = Tab {
                    id: orig,
                    title,
                    cwd,
                    shell,
                    scrollback_pos: sb,
                    recent_dirs: if rd.is_empty() {
                        Vec::new()
                    } else {
                        rd.split(SEP).map(String::from).collect()
                    },
                    env: if env.is_empty() {
                        Vec::new()
                    } else {
                        env.split(SEP)
                            .filter_map(|p| {
                                p.split_once(KV).map(|(k, v)| (k.to_string(), v.to_string()))
                            })
                            .collect()
                    },
                };
                tabs.entry(pane_id).or_default().push((pos, tab));
            }
        }

        fn build_node(
            win: u64,
            parent: i64,
            groups: &HashMap<(u64, i64), Vec<(i64, i64, u8, String)>>,
            panes: &HashMap<(u64, i64), Vec<(i64, i64, u64, u32)>>,
            tabs: &mut HashMap<i64, Vec<(i64, Tab)>>,
        ) -> Result<Vec<(i64, PaneNode)>, String> {
            let mut out: Vec<(i64, PaneNode)> = Vec::new();
            if let Some(gs) = groups.get(&(win, parent)) {
                for (gid, pos, axis, ratios) in gs {
                    let ratios: Result<Vec<f32>, _> =
                        ratios.split(',').map(|s| s.parse::<f32>()).collect();
                    let mut children = build_node(win, *gid, groups, panes, tabs)?;
                    children.sort_by_key(|(p, _)| *p);
                    out.push((
                        *pos,
                        PaneNode::Split {
                            axis: *axis,
                            ratios: ratios.map_err(estr)?,
                            children: children.into_iter().map(|(_, n)| n).collect(),
                        },
                    ));
                }
            }
            if let Some(ps) = panes.get(&(win, parent)) {
                for (pid, pos, orig, active) in ps {
                    let mut ts = tabs.remove(pid).ok_or("pane without tabs")?;
                    ts.sort_by_key(|(p, _)| *p);
                    out.push((
                        *pos,
                        PaneNode::Leaf {
                            pane: Pane {
                                id: *orig,
                                active_tab: *active,
                                tabs: ts.into_iter().map(|(_, t)| t).collect(),
                            },
                        },
                    ));
                }
            }
            Ok(out)
        }

        let mut windows: Vec<Window> = Vec::new();
        let mut st = conn
            .prepare_cached("SELECT id, x, y, w, h FROM windows ORDER BY id")
            .map_err(estr)?;
        let wrows: Vec<(u64, f32, f32, f32, f32)> = st
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .map_err(estr)?
            .collect::<Result<_, _>>()
            .map_err(estr)?;
        for (id, x, y, w, h) in wrows {
            let mut roots = build_node(id, -1, &groups, &panes, &mut tabs)?;
            if roots.len() != 1 {
                return Err(format!("window {} has {} roots", id, roots.len()));
            }
            windows.push(Window { id, x, y, w, h, root: roots.pop().unwrap().1 });
        }
        Ok(AppState { generation, windows })
    }

    fn deep_check(&mut self) -> Result<(), String> {
        let res: String = self
            .conn
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .map_err(estr)?;
        if res == "ok" {
            Ok(())
        } else {
            Err(format!("integrity_check: {}", res))
        }
    }
}

fn insert_node(
    tx: &Transaction,
    window_id: u64,
    parent: Option<i64>,
    position: i64,
    node: &PaneNode,
) -> Result<(), String> {
    match node {
        PaneNode::Split { axis, ratios, children } => {
            let ratios_s = ratios
                .iter()
                .map(|r| r.to_string())
                .collect::<Vec<_>>()
                .join(",");
            tx.prepare_cached(
                "INSERT INTO pane_groups(window_id, parent_id, position, axis, ratios) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )
            .map_err(estr)?
            .execute(params![window_id, parent, position, axis, ratios_s])
            .map_err(estr)?;
            let gid = tx.last_insert_rowid();
            for (i, c) in children.iter().enumerate() {
                insert_node(tx, window_id, Some(gid), i as i64, c)?;
            }
        }
        PaneNode::Leaf { pane } => {
            tx.prepare_cached(
                "INSERT INTO panes(window_id, parent_id, position, orig_id, active_tab) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )
            .map_err(estr)?
            .execute(params![window_id, parent, position, pane.id, pane.active_tab])
            .map_err(estr)?;
            let pid = tx.last_insert_rowid();
            let mut st = tx
                .prepare_cached(
                    "INSERT INTO tabs(pane_id, position, orig_id, title, cwd, shell, \
                     scrollback, recent_dirs, env) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                )
                .map_err(estr)?;
            for (i, t) in pane.tabs.iter().enumerate() {
                let rd = t.recent_dirs.join(&SEP.to_string());
                let env = t
                    .env
                    .iter()
                    .map(|(k, v)| format!("{}{}{}", k, KV, v))
                    .collect::<Vec<_>>()
                    .join(&SEP.to_string());
                st.execute(params![
                    pid,
                    i as i64,
                    t.id,
                    t.title,
                    t.cwd,
                    t.shell,
                    t.scrollback_pos,
                    rd,
                    env
                ])
                .map_err(estr)?;
            }
        }
    }
    Ok(())
}

fn main() {
    run_cli::<SqliteStore>();
}
