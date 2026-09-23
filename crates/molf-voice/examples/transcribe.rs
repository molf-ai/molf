//! `cargo run -p molf-voice --example transcribe -- FILE.wav`: one file
//! through the real service with the key from `GEMINI_API_KEY`. A manual
//! check, not a test: it spends the key's quota.

use molf_settings::daemon::VoiceMode;
use molf_voice::gemini::Request;

fn main() {
    let path = std::env::args().nth(1).expect("a WAV file");
    let wav = std::fs::read(&path).expect("readable");
    let request = Request {
        api_key: std::env::var("GEMINI_API_KEY").expect("GEMINI_API_KEY"),
        model: "gemini-3.5-transcribe".into(),
        mode: VoiceMode::Smart,
        languages: vec![],
        vocabulary: vec![],
    };
    let started = std::time::Instant::now();
    match request.transcribe(&wav) {
        Ok(text) => println!("[{:.2}s] {text:?}", started.elapsed().as_secs_f32()),
        Err(error) => println!("[{:.2}s] {error:?}", started.elapsed().as_secs_f32()),
    }
}
