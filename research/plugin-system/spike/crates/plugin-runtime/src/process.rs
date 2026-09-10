use super::*;
use std::{
    fs::File,
    io::{Read, Write},
    os::unix::process::CommandExt,
    process::{Command as Process, Stdio},
    time::{Duration, Instant},
};
const CAP: usize = 64 * 1024;

fn drain(
    mut reader: impl Read,
    id: u64,
    jobs: Jobs,
    log: Arc<Mutex<(File, usize)>>,
) -> (Vec<u8>, bool) {
    let mut captured = Vec::new();
    let mut truncated = false;
    let mut buffer = [0; 4096];
    loop {
        let n = match reader.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        let room = CAP.saturating_sub(captured.len());
        captured.extend_from_slice(&buffer[..n.min(room)]);
        truncated |= n > room;
        {
            let mut guard = log.lock().unwrap();
            let room = CAP.saturating_sub(guard.1);
            let _ = guard.0.write_all(&buffer[..n.min(room)]);
            guard.1 += n.min(room);
        }
        if let Some(job) = jobs.lock().unwrap().get_mut(&id) {
            job.tail.push_str(&String::from_utf8_lossy(&buffer[..n]));
            if job.tail.len() > 4096 {
                let mut start = job.tail.len() - 4096;
                while !job.tail.is_char_boundary(start) {
                    start += 1;
                }
                job.tail.drain(..start);
            }
        }
    }
    (captured, truncated)
}

pub(super) fn run(
    id: u64,
    command: super::Command,
    root: String,
    path: PathBuf,
    cancel: Arc<AtomicBool>,
    jobs: Jobs,
) {
    let result = (|| -> Result<Completion> {
        let file = File::create(path)?;
        let log = Arc::new(Mutex::new((file, 0)));
        let mut child = Process::new(command.program)
            .args(command.args)
            .current_dir(root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // Cancellation must reach a shell's descendants as well as the shell.
            .process_group(0)
            .spawn()?;
        let pid = child.id() as i32;
        let out = child.stdout.take().unwrap();
        let err = child.stderr.take().unwrap();
        let stdout = {
            let jobs = jobs.clone();
            let log = log.clone();
            std::thread::spawn(move || drain(out, id, jobs, log))
        };
        let stderr = {
            let jobs = jobs.clone();
            let log = log.clone();
            std::thread::spawn(move || drain(err, id, jobs, log))
        };
        let deadline =
            Instant::now() + Duration::from_millis(u64::from(command.timeout_ms.clamp(1, 300_000)));
        let mut cancelled = false;
        let code = loop {
            if cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
                cancelled = true;
                unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                }
                break child.wait()?.code().unwrap_or(-1);
            }
            if let Some(status) = child.try_wait()? {
                break status.code().unwrap_or(-1);
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        // A daemonised grandchild could otherwise keep both drain threads alive.
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
        let (stdout, a) = stdout
            .join()
            .map_err(|_| anyhow::anyhow!("stdout reader failed"))?;
        let (stderr, b) = stderr
            .join()
            .map_err(|_| anyhow::anyhow!("stderr reader failed"))?;
        if a || b {
            let _ = log
                .lock()
                .unwrap()
                .0
                .write_all(b"\n[Capture limit reached; remaining output drained]\n");
        }
        Ok(Completion {
            operation: id,
            code,
            stdout,
            stderr,
            cancelled,
            truncated: a || b,
        })
    })();
    let completion = result.unwrap_or_else(|e| Completion {
        operation: id,
        code: -1,
        stdout: vec![],
        stderr: e.to_string().into_bytes(),
        cancelled: false,
        truncated: false,
    });
    if let Some(job) = jobs.lock().unwrap().get_mut(&id) {
        job.state = if completion.cancelled {
            "cancelled"
        } else if completion.code != 0 {
            "failed"
        } else if completion.truncated {
            "output capped"
        } else {
            "succeeded"
        }
        .into();
        if job.tail.is_empty() && completion.code != 0 {
            job.tail = String::from_utf8_lossy(&completion.stderr).into_owned();
        }
        job.completion = Some(completion);
    }
}
