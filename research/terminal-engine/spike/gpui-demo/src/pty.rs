//! A shell under a real pty, read on its own thread.
//!
//! The terminal is behind a mutex because libghostty-vt is explicitly not
//! thread-safe: the reader thread takes it to feed bytes, the UI thread takes
//! it to update the render state. Everything the UI does with the grid happens
//! off the render state, so that lock is held for microseconds.

use ghostty_vt::Term;
use std::ffi::CString;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::sync::{Arc, Mutex};

pub struct Session {
    pub term: Arc<Mutex<Term>>,
    master: std::fs::File,
    pub child: libc::pid_t,
}

impl Session {
    /// Starts `command` under a pty of the given size and begins feeding its
    /// output into `term`. `on_output` is called after every read so the UI
    /// can repaint — a signal, not the data: no polling, no timer.
    pub fn spawn(
        command: &str,
        cols: u16,
        rows: u16,
        term: Arc<Mutex<Term>>,
        on_output: impl Fn() + Send + 'static,
    ) -> Self {
        let mut master_fd: libc::c_int = -1;
        let size = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: cols * 8,
            ws_ypixel: rows * 16,
        };
        let pid = unsafe {
            libc::forkpty(
                &mut master_fd,
                std::ptr::null_mut(),
                std::ptr::null(),
                &size as *const libc::winsize as *mut libc::winsize,
            )
        };
        assert!(pid >= 0, "forkpty failed");

        if pid == 0 {
            let shell = CString::new("/bin/sh").unwrap();
            let flag = CString::new("-c").unwrap();
            let cmd = CString::new(command).unwrap();
            let term_env = CString::new("TERM=xterm-256color").unwrap();
            unsafe {
                libc::putenv(term_env.into_raw());
                libc::execv(
                    shell.as_ptr(),
                    [shell.as_ptr(), flag.as_ptr(), cmd.as_ptr(), std::ptr::null()].as_ptr(),
                );
                libc::_exit(127);
            }
        }

        let master = unsafe { std::fs::File::from_raw_fd(master_fd) };
        let reader = master.try_clone().expect("clone pty master");
        let term_for_thread = term.clone();
        std::thread::spawn(move || {
            let mut reader = reader;
            let mut buf = vec![0u8; 65536];
            loop {
                match reader.read(&mut buf) {
                    // EIO on the master means the child closed the slave.
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        term_for_thread.lock().unwrap().feed(&buf[..n]);
                        on_output();
                    }
                }
            }
            on_output();
        });

        Self { term, master, child: pid }
    }

    pub fn write(&mut self, bytes: &[u8]) {
        let _ = self.master.write_all(bytes);
    }

    /// A second handle on the pty, for whoever types into it from elsewhere.
    pub fn writer(&self) -> Writer {
        Writer { master: self.master.try_clone().expect("clone pty master") }
    }

    /// Both halves of a resize: the grid reflows, and the program is told
    /// through the pty so it can redraw at the new size (W2).
    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.term.lock().unwrap().resize(cols, rows);
        let size = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: cols * 8,
            ws_ypixel: rows * 16,
        };
        unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &size) };
    }

    pub fn kill_child(&self) {
        unsafe { libc::kill(self.child, libc::SIGHUP) };
    }
}

pub struct Writer {
    master: std::fs::File,
}

impl Writer {
    pub fn write(&mut self, bytes: &[u8]) {
        let _ = self.master.write_all(bytes);
    }
}
