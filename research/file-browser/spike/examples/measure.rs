use molf_files_spike::fs::Root;
use std::{path::Path, time::Instant};
fn main() {
    let temp = tempfile::tempdir().unwrap();
    let mut results = Vec::new();
    for count in [100, 10_000, 100_000] {
        let dir = temp.path().join(count.to_string());
        std::fs::create_dir(&dir).unwrap();
        for i in 0..count {
            std::fs::write(dir.join(format!("f{i:06}.txt")), b"sample\n").unwrap();
        }
        let root = Root::new(&dir).unwrap();
        for page_size in [64, 256, 1024] {
            let mut samples = Vec::new();
            let mut wire_bytes = 0;
            for _ in 0..5 {
                let start = Instant::now();
                let page = root.list(Path::new(""), 0, None, page_size).unwrap();
                samples.push(start.elapsed().as_secs_f64() * 1000.);
                wire_bytes = serde_json::to_vec(&page).unwrap().len();
            }
            results.push(serde_json::json!({"entries":count,"page_size":page_size,"milliseconds":samples,"wire_bytes":wire_bytes}));
        }
    }
    let root = Root::new(temp.path()).unwrap();
    let mut reads = Vec::new();
    for bytes in [1024, 1024 * 1024, 8 * 1024 * 1024] {
        std::fs::write(temp.path().join("text"), vec![b'x'; bytes]).unwrap();
        let start = Instant::now();
        let doc = root.read(Path::new("text")).unwrap();
        reads.push(serde_json::json!({"bytes":bytes,"milliseconds":start.elapsed().as_secs_f64()*1000.,"wire_bytes":serde_json::to_vec(&doc).unwrap().len()}));
    }
    println!("{}",serde_json::to_string_pretty(&serde_json::json!({"directories":results,"reads":reads,"memory":std::fs::read_to_string("/proc/self/status").unwrap().lines().filter(|s|s.starts_with("VmRSS:")||s.starts_with("VmHWM:")).collect::<Vec<_>>()})).unwrap());
}
