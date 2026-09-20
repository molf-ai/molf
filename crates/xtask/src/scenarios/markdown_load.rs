//! A reproducible X11 load probe, not the live-GPU latency acceptance gate.
use super::{PLAIN_SHELL, Scenario};
use crate::scenario::Stage;
use serde_json::json;
use std::{fs, time::{Duration, Instant}};

pub const SCENARIO: Scenario = Scenario {
    name: "markdown-load", source: "spec TS7/V9", checks: "Markdown load, scroll CPU and memory",
    spec: "testing.md TS7", plan: &["load increasing Markdown fixtures", "measure GUI RSS and CPU while scrolling", "close each document and quit"],
    run: Some(run), needs_app: true,
};

fn sample(pid: u32) -> serde_json::Value {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    let fields: Vec<_> = stat.rsplit_once(')').map(|(_, rest)| rest.split_whitespace().collect()).unwrap_or_default();
    let ticks = [11, 12].into_iter().filter_map(|ix| fields.get(ix)?.parse::<u64>().ok()).sum::<u64>();
    let kb = |key: &str| status.lines().find_map(|line| line.strip_prefix(key)?.split_whitespace().next()?.parse::<u64>().ok());
    json!({"rss_kib":kb("VmRSS:"), "peak_rss_kib":kb("VmHWM:"), "cpu_ticks":ticks})
}

fn run(stage: &mut Stage) {
    let root = stage.out().join("fixture");
    stage.expect("create fixture directory", fs::create_dir_all(&root).is_ok());
    stage.write_config("daemon.json", PLAIN_SHELL);
    let mode = std::env::var("MOLF_LOAD_MODE").unwrap_or_else(|_| "preview".into());
    assert!(matches!(mode.as_str(), "source" | "preview"), "MOLF_LOAD_MODE must be source or preview");
    let mut results = Vec::new();
    let sizes = std::env::var("MOLF_LOAD_BLOCKS").ok().map(|value| vec![value.parse::<usize>().expect("MOLF_LOAD_BLOCKS must be an integer")]).unwrap_or_else(|| vec![150, 1500, 15000]);
    for blocks in sizes {
        let text = (0..blocks).map(|line| format!("Paragraph {line}: **bold text** and a [link](next.md) with a fixed amount of content for the load probe.\n\n")).collect::<String>();
        stage.expect("write Markdown fixture", fs::write(root.join("load.md"), &text).is_ok());
        let saved = json!({"version":1,"windows":[{"id":1,"active":1,"tabs":[{"id":1,"kind":"file","root":root,"path":"load.md","mode":mode}]}],"last_active":1,"next_tab":2,"next_window":2});
        stage.expect("seed preview tab", fs::write(stage.dirs().state.join("windows.json"), saved.to_string()).is_ok());
        let start = Instant::now();
        let app = stage.launch(&format!("blocks-{blocks}"), &[]);
        let window = stage.window_of(app, Duration::from_secs(60));
        stage.focus(&window);
        stage.settle(1500);
        let last = format!("Paragraph {}:", blocks - 1);
        stage.wait_until("entire document can be copied", Duration::from_secs(45), |stage| {
            stage.key("ctrl-a"); stage.key("ctrl-c");
            stage.clipboard().is_some_and(|text| text.contains(&last) && text.contains("**bold text**") == (mode == "source"))
        });
        let ready_ms = start.elapsed().as_millis();
        let pid = stage.pid(app).unwrap_or(0);
        let before = sample(pid);
        let scroll_start = Instant::now();
        if let Some(frame) = stage.geometry(&window) {
            stage.click((frame.x + 700, frame.y + 400), 1);
            stage.wheel((frame.x + 700, frame.y + 400), 10);
        }
        stage.settle(500);
        let after = sample(pid);
        let scroll_ms = scroll_start.elapsed().as_millis();
        stage.shot(&format!("blocks-{blocks}"));
        stage.key("ctrl-shift-w");
        stage.settle(1000);
        let closed = sample(pid);
        let result = json!({"mode":mode,"blocks":blocks,"bytes":text.len(),"ready_probe_ms":ready_ms,"scroll_probe_ms":scroll_ms,"before":before,"after":after,"closed":closed});
        stage.note(&result.to_string());
        results.push(result);
        stage.key("ctrl-shift-q");
        stage.wait_exit(app, Duration::from_secs(45));
    }
    stage.expect("write measurements", fs::write(stage.out().join("measurements.json"), serde_json::to_vec_pretty(&results).unwrap()).is_ok());
}
