//! The holder process on Windows (spec/windows.md WIN9a), the shell around
//! the core (`core.rs`, D314) that the Unix holder is around it too: it
//! owns the pseudoconsole and the program in it, the session's job and the
//! named pipe a daemon connects to, and moves bytes between them and the
//! core, which decides everything else.
//!
//! What differs from Unix is what Windows cannot pass. A console's pipes
//! could be duplicated into the daemon, but `ResizePseudoConsole` works only
//! for the process that made the pseudoconsole: so input and size come to
//! the holder as `INPUT` and `RESIZE` frames, and it writes and resizes
//! itself — one path for both, rather than input by a duplicated pipe and
//! size by a frame. And a hangup is the console's close, with a grace for
//! the programs to act on it ([`Config::hangup_grace`]).
//!
//! Threads, not one loop: an anonymous pipe has no wait that `poll` would
//! give, and a process handle, a named pipe and the console's output are
//! three kinds of waiting. Every thread turns what it saw into an `Event`
//! for the one that owns the core.
//!
//! Like the Unix holder it never parses the program's output and never
//! answers the terminal's queries: the screen is the daemon's.

use std::{
    collections::VecDeque,
    ffi::OsStr,
    fs::File,
    io::{self, Read, Write},
    os::windows::io::FromRawHandle,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    time::{Duration, Instant},
};

use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_INVALID_PARAMETER, ERROR_MORE_DATA, GetLastError, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation,
        },
        System::{
            Console::{
                COORD, GetStdHandle, HPCON, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
            },
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
                JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicProcessIdList,
                JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
            },
            LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW},
            Pipes::CreatePipe,
            Threading::{
                CREATE_SUSPENDED, CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
                GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
                OpenProcess, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, PROCESS_NAME_WIN32,
                PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, QueryFullProcessImageNameW, ResumeThread,
                STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
            },
        },
    },
    core::HRESULT,
};

use crate::{
    args::{self, Request},
    core::{Config, Core, Effect},
    log::{log, say},
    pipe::{self, Pipe},
    win::{Handle, quote, wide},
    wire,
};

/// How long a program has to act on `CTRL_CLOSE_EVENT` before the console
/// programs left in the session's job are ended: the five seconds Windows
/// gives a close handler (WIN9).
const CLOSE_GRACE: Duration = Duration::from_secs(5);
/// Input waiting for the console past this is dropped and logged: the
/// console server reads its input eagerly, so only a console that is gone
/// lets it pile up — and the daemon's own queue refuses long before.
const INPUT_CAP: usize = 64 << 20;
/// The most of the core's queue handed to a connection's writer at once:
/// one copy in flight, never the whole 64 MiB tail.
const WRITE_CHUNK: usize = 1 << 20;
/// How often, after a hangup, the session's job is looked at for whether
/// anything is left in it: Windows says when a process ends, not when a
/// job empties, without a completion port of its own.
const JOB_WATCH: Duration = Duration::from_millis(100);
/// How long a connection being replaced has for the bytes its daemon sent
/// last to be read and applied: a daemon checkpoints and lets go just
/// before the next one connects.
const LAST_WORD: Duration = Duration::from_secs(1);
/// `PSEUDOCONSOLE_GLYPH_WIDTH_GRAPHEMES` (conpty.h, 1.25): widths by
/// grapheme cluster, as the engine measures them.
const GLYPH_WIDTH_GRAPHEMES: u32 = 0x08;

/// The holder's whole life. Standard output is the daemon's pipe: one line,
/// `ready` or `failed CODE` (a Win32 error), and then it is closed — no
/// pid: the daemon knows the holder by the name it gave and by the
/// connection. Standard error is the log.
pub fn run(args: &[String]) -> ! {
    keep_standard_handles();
    let Some(request) = args::parse(args) else {
        say(&format!("failed {ERROR_INVALID_PARAMETER}"));
        log(0, args::USAGE);
        std::process::exit(2);
    };
    let id = request.id;
    match Holder::start(request) {
        Ok(mut holder) => {
            log(id, &format!("started program {}", holder.child));
            say("ready");
            close_stdout();
            holder.serve();
            log(id, "leaving");
            holder.leave();
            std::process::exit(0)
        }
        Err(error) => {
            log(id, &format!("not started: {error}"));
            say(&format!("failed {}", error.raw_os_error().unwrap_or(1)));
            std::process::exit(1)
        }
    }
}

/// The handles the daemon gave — its pipe for the line, the log — are not
/// passed on. ConPTY starts its console server with every inheritable handle
/// of this process; one holding the daemon's pipe would keep the daemon
/// reading for as long as the console lives.
fn keep_standard_handles() {
    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: the process's own standard handles, left open.
        unsafe {
            let handle = GetStdHandle(which);
            if !handle.is_null() {
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

/// The daemon reads standard output to its end.
fn close_stdout() {
    // SAFETY: the handle is ours; nothing writes to it after this.
    unsafe {
        let out = GetStdHandle(STD_OUTPUT_HANDLE);
        SetStdHandle(STD_OUTPUT_HANDLE, std::ptr::null_mut());
        if !out.is_null() {
            drop(Handle(out));
        }
    }
}

/// An `HRESULT` as the error it carries: a Win32 code for one of
/// `FACILITY_WIN32` — what `ready`'s `failed CODE` passes on — and the
/// number itself for anything else, which no Win32 code would name rightly.
fn hresult(code: HRESULT) -> io::Error {
    const FACILITY_WIN32: i32 = 7;
    if (code >> 16) & 0x1fff == FACILITY_WIN32 {
        io::Error::from_raw_os_error(code & 0xffff)
    } else {
        io::Error::other(format!("hresult {:#010x}", code as u32))
    }
}

type CreateFn = unsafe extern "system" fn(COORD, HANDLE, HANDLE, u32, *mut HPCON) -> HRESULT;
type ResizeFn = unsafe extern "system" fn(HPCON, COORD) -> HRESULT;
type CloseFn = unsafe extern "system" fn(HPCON);
type ReleaseFn = unsafe extern "system" fn(HPCON) -> HRESULT;

/// The ConPTY the daemon chose (spec/windows.md WIN8): molf's own from a
/// folder, or the system's.
#[derive(Clone, Copy)]
struct Api {
    create: CreateFn,
    resize: ResizeFn,
    close: CloseFn,
    release: Option<ReleaseFn>,
    flags: u32,
}

impl Api {
    fn system() -> Self {
        Api {
            create: windows_sys::Win32::System::Console::CreatePseudoConsole,
            resize: windows_sys::Win32::System::Console::ResizePseudoConsole,
            close: windows_sys::Win32::System::Console::ClosePseudoConsole,
            release: None,
            flags: 0,
        }
    }

    /// From `dir`, or the system's when it is not there: a session in the
    /// system's ConPTY is better than none.
    fn load(dir: Option<&Path>, id: u64) -> Self {
        let Some(dir) = dir else { return Self::system() };
        let dll = dir.join("conpty.dll");
        let name = wide(&dll);
        // SAFETY: a NUL-terminated path; the module stays loaded for the
        // process's life, which the function pointers need.
        let module = unsafe { LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
        if module.is_null() {
            log(id, &format!("{} not loaded: {}; the system's ConPTY", dll.display(), io::Error::last_os_error()));
            return Self::system();
        }
        let symbol = |names: &[&[u8]]| {
            // SAFETY: NUL-terminated names in a module we loaded.
            names.iter().find_map(|name| unsafe { GetProcAddress(module, name.as_ptr()) })
        };
        type Symbol = unsafe extern "system" fn() -> isize;
        let (Some(create), Some(resize), Some(close)) = (
            symbol(&[b"ConptyCreatePseudoConsole\0", b"CreatePseudoConsole\0"]),
            symbol(&[b"ConptyResizePseudoConsole\0", b"ResizePseudoConsole\0"]),
            symbol(&[b"ConptyClosePseudoConsole\0", b"ClosePseudoConsole\0"]),
        ) else {
            log(id, &format!("{} lacks the ConPTY calls; the system's ConPTY", dll.display()));
            return Self::system();
        };
        // SAFETY: the signatures conpty.h gives these exports.
        unsafe {
            Api {
                create: std::mem::transmute::<Symbol, CreateFn>(create),
                resize: std::mem::transmute::<Symbol, ResizeFn>(resize),
                close: std::mem::transmute::<Symbol, CloseFn>(close),
                release: symbol(&[b"ConptyReleasePseudoConsole\0"])
                    .map(|f| std::mem::transmute::<Symbol, ReleaseFn>(f)),
                flags: GLYPH_WIDTH_GRAPHEMES,
            }
        }
    }
}

fn coord(cols: u16, rows: u16) -> COORD {
    COORD { X: cols.clamp(1, i16::MAX as u16) as i16, Y: rows.clamp(1, i16::MAX as u16) as i16 }
}

/// The pseudoconsole, closed once by whoever comes first.
struct Console {
    api: Api,
    hpc: Mutex<Option<HPCON>>,
}

impl Console {
    fn resize(&self, cols: u16, rows: u16) {
        if let Some(hpc) = *self.hpc.lock().unwrap() {
            // SAFETY: a live HPCON, under the lock that closes it.
            unsafe { (self.api.resize)(hpc, coord(cols, rows)) };
        }
    }

    /// Closes it on a thread of its own: before Windows 11 24H2 the call
    /// waits until the output is drained, which only the reader does.
    /// Every process attached hears `CTRL_CLOSE_EVENT`.
    fn close(self: &Arc<Self>) {
        let Some(hpc) = self.hpc.lock().unwrap().take() else { return };
        let (close, hpc) = (self.api.close, hpc as usize);
        let spawned = std::thread::Builder::new().name("conpty-close".into()).spawn(move || {
            // SAFETY: taken out of the lock above, so closed exactly once.
            unsafe { close(hpc as HPCON) };
        });
        if spawned.is_err() {
            // SAFETY: as above.
            unsafe { close(hpc as HPCON) };
        }
    }
}

// SAFETY: an HPCON is a handle any thread may pass to the ConPTY calls.
unsafe impl Send for Console {}
unsafe impl Sync for Console {}

/// Whether the reader of the console's output may read: shut while the
/// queue it fills is full, so the program waits instead of output being lost.
struct Gate {
    open: Mutex<bool>,
    changed: Condvar,
}

impl Gate {
    fn set(&self, open: bool) {
        let mut now = self.open.lock().unwrap();
        if *now != open {
            *now = open;
            self.changed.notify_all();
        }
    }

    fn wait(&self) {
        let mut open = self.open.lock().unwrap();
        while !*open {
            open = self.changed.wait(open).unwrap();
        }
    }
}

/// What the threads tell the holder.
enum Event {
    /// The program's output.
    Out(Vec<u8>),
    /// The console server is gone: no more output.
    OutEnd,
    /// The program's exit code.
    Exited(i32),
    /// A daemon connected to this instance of the pipe.
    Connected(Pipe),
    /// Bytes from connection `n`.
    In(u64, Vec<u8>),
    /// Connection `n` has nothing more to say: its daemon closed it, or it
    /// was let go. Everything it sent came before this.
    Gone(u64),
    /// A write to connection `n` failed.
    Unwritable(u64),
    /// Connection `n`'s writer wrote this many bytes of the core's queue.
    Wrote(u64, usize),
}

struct Connection {
    number: u64,
    pipe: Arc<Pipe>,
    out: Sender<Vec<u8>>,
    /// Bytes of the core's queue with the writer, not yet written: one
    /// chunk at a time, so what is in flight is always the queue's front.
    in_flight: usize,
}

struct Holder {
    id: u64,
    core: Core,
    marker: PathBuf,
    console: Arc<Console>,
    /// Every process the session started, whoever its parent now is.
    job: Handle,
    /// Held so that `child` stays the program's pid for the holder's life.
    _process: Arc<Handle>,
    child: u32,
    events: Sender<Event>,
    received: Receiver<Event>,
    /// Events that came while a connection being replaced was read to its
    /// end, in their order.
    deferred: VecDeque<Event>,
    gate: Arc<Gate>,
    input: Sender<Vec<u8>>,
    input_queued: Arc<AtomicUsize>,
    connection: Option<Connection>,
    connections: u64,
    /// The console was closed at a hangup: from now on the job is watched
    /// for the moment nothing is left in it.
    hung_up: bool,
    nothing_left: bool,
}

impl Holder {
    fn start(request: Request) -> io::Result<Self> {
        let id = request.id;
        let api = Api::load(request.conpty.as_deref(), id);
        let job = session_job()?;
        let (input_read, input_write) = anonymous_pipe()?;
        let (output_read, output_write) = anonymous_pipe()?;
        let mut hpc: HPCON = 0;
        // SAFETY: two pipe ends we own; ConPTY duplicates them.
        let created = unsafe {
            (api.create)(coord(request.cols, request.rows), input_read.raw(), output_write.raw(), api.flags, &mut hpc)
        };
        if created < 0 {
            return Err(hresult(created));
        }
        // Ours to close now: the console server has its own copies, and ours
        // would keep the output pipe from ever breaking.
        drop((input_read, output_write));
        let console = Arc::new(Console { api, hpc: Mutex::new(Some(hpc)) });
        let (process, child) = match start_program(&request, hpc, &job) {
            Ok(started) => started,
            Err(error) => {
                console.close();
                return Err(error);
            }
        };
        let process = Arc::new(process);
        let kill = |error: io::Error| {
            // SAFETY: the program's handle, which we hold.
            unsafe { TerminateProcess(process.raw(), 1) };
            console.close();
            error
        };
        if let Some(release) = api.release {
            // SAFETY: a live HPCON; it stays valid for resize and close.
            unsafe { release(hpc) };
        }
        // The program started in its folder; the holder stays in its own,
        // so it keeps no folder of the person's busy for weeks — Windows
        // refuses to delete a folder a process stands in.
        if let Some(own) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)) {
            let _ = std::env::set_current_dir(own);
        }
        let name = pipe::name(&request.name).map_err(kill)?;
        let server = pipe::Server::new(&name).map_err(kill)?;
        let first = server.instance(true).map_err(kill)?;
        let marker = crate::holder_path(&request.dir, &request.name);
        write_marker(&request.dir, &marker).map_err(kill)?;

        let (events, received) = mpsc::channel();
        let gate = Arc::new(Gate { open: Mutex::new(true), changed: Condvar::new() });
        // SAFETY: the handles are ours and each goes into one File.
        let (writer, reader) = unsafe {
            (File::from_raw_handle(input_write.into_raw().cast()), File::from_raw_handle(output_read.into_raw().cast()))
        };
        let (input, inputs) = mpsc::channel::<Vec<u8>>();
        let input_queued = Arc::new(AtomicUsize::new(0));
        spawn("hold-in", {
            let queued = input_queued.clone();
            move || write_input(writer, &inputs, &queued)
        });
        spawn("hold-out", {
            let (events, gate) = (events.clone(), gate.clone());
            move || read_output(reader, &events, &gate)
        });
        spawn("hold-wait", {
            let (events, process) = (events.clone(), process.clone());
            move || {
                // SAFETY: a process handle we hold.
                unsafe { WaitForSingleObject(process.raw(), INFINITE) };
                let mut code = 1u32;
                // SAFETY: as above.
                unsafe { GetExitCodeProcess(process.raw(), &mut code) };
                let _ = events.send(Event::Exited(code as i32));
            }
        });
        spawn("hold-accept", {
            let events = events.clone();
            move || accept(&server, first, &events, id)
        });
        let mut config = Config { hangup_grace: Some(CLOSE_GRACE), ..Config::default() };
        if let Some(birth) = request.birth {
            config.birth_deadline = birth;
        }
        Ok(Holder {
            id,
            core: Core::new(config, id, child as i32, Instant::now()),
            marker,
            console,
            job,
            _process: process,
            child,
            events,
            received,
            deferred: VecDeque::new(),
            gate,
            input,
            input_queued,
            connection: None,
            connections: 0,
            hung_up: false,
            nothing_left: false,
        })
    }

    fn serve(&mut self) {
        loop {
            self.core.tick(Instant::now());
            self.apply_effects();
            self.watch_job();
            if self.core.done() {
                return;
            }
            // Once the program is over, what the console still says is read
            // and dropped: before 24H2 its close waits for that.
            self.gate.set(self.core.wants_read() || self.core.is_finished());
            self.feed_writer();
            let mut wake = self.core.next_deadline();
            if self.watching_job() {
                let soon = Instant::now() + JOB_WATCH;
                wake = Some(wake.map_or(soon, |at| at.min(soon)));
            }
            let Some(event) = self.next_event(wake) else { continue };
            self.handle(event);
        }
    }

    /// The next event, those put aside first; `None` when `wake` came
    /// first.
    fn next_event(&mut self, wake: Option<Instant>) -> Option<Event> {
        if let Some(event) = self.deferred.pop_front() {
            return Some(event);
        }
        // The holder keeps a sender itself: the channel never closes.
        match wake {
            Some(at) => self.received.recv_timeout(at.saturating_duration_since(Instant::now())).ok(),
            None => self.received.recv().ok(),
        }
    }

    fn handle(&mut self, event: Event) {
        let now = Instant::now();
        match event {
            Event::Out(bytes) => self.core.output(&bytes, now),
            Event::OutEnd => self.core.terminal_closed(now),
            Event::Exited(code) => {
                log(self.id, &format!("program ended, code {code}"));
                self.core.program_exited(code, now);
            }
            Event::Connected(pipe) => self.take_over(pipe),
            Event::In(number, bytes) => {
                if self.is_current(number)
                    && let Err(error) = self.core.received(&bytes, now)
                {
                    log(self.id, &format!("daemon dropped: {error}"));
                    self.drop_connection();
                }
            }
            Event::Gone(number) | Event::Unwritable(number) => {
                if self.is_current(number) {
                    self.drop_connection();
                }
            }
            Event::Wrote(number, count) => {
                if let Some(connection) = self.connection.as_mut().filter(|c| c.number == number) {
                    connection.in_flight = 0;
                    self.core.wrote(count, now);
                }
            }
        }
    }

    fn is_current(&self, number: u64) -> bool {
        self.connection.as_ref().is_some_and(|connection| connection.number == number)
    }

    fn apply_effects(&mut self) {
        for effect in self.core.take_effects() {
            match effect {
                // Windows's hangup: the console closes, and every process
                // attached hears `CTRL_CLOSE_EVENT`; the grace is the core's.
                Effect::HangUp => {
                    if !self.core.ever_connected() {
                        log(self.id, "nobody connected after the start: hanging up");
                    }
                    self.console.close();
                    self.hung_up = true;
                    // Nobody's to adopt any more (`Core::hung_up`): the grace
                    // is long enough for the next daemon to come.
                    let _ = std::fs::remove_file(&self.marker);
                }
                Effect::Input(bytes) => self.write(&bytes),
                Effect::Resize(cols, rows) => self.console.resize(cols, rows),
                Effect::EndStragglers => self.end_stragglers(),
                // The program is over and the console still up: something
                // it left holds it (`start /b`). Closed, the reader sees
                // the end.
                Effect::CloseTerminal => self.console.close(),
            }
        }
    }

    /// Hung up, the program over, and its grace still running: what else
    /// is in the job decides whether the holder may go before the grace
    /// ends. A `ping` beside the shell that ignored the console's close
    /// would outlive a holder that left with the shell (seen on the stand).
    fn watching_job(&self) -> bool {
        self.hung_up && self.core.is_finished() && !self.nothing_left
    }

    fn watch_job(&mut self) {
        if self.watching_job() && job_processes(&self.job).is_empty() {
            self.nothing_left = true;
            self.core.nothing_left(Instant::now());
        }
    }

    /// The grace is over: the console programs still in the session's job
    /// are ended. Window programs stay, as on Unix what detached from the
    /// terminal does.
    fn end_stragglers(&self) {
        for pid in job_processes(&self.job) {
            // One handle from here on: the pid is looked at once, and what
            // is checked and ended is the process that handle names.
            // SAFETY: a plain call; the handle is owned right after.
            let Ok(process) =
                Handle::checked(unsafe { OpenProcess(PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) })
            else {
                continue;
            };
            let mut inside = 0;
            // SAFETY: two handles we own.
            if unsafe { IsProcessInJob(process.raw(), self.job.raw(), &mut inside) } == 0 || inside == 0 {
                continue;
            }
            if image(&process).is_some_and(|image| is_console_program(&image)) {
                log(self.id, &format!("ended {pid}, still in the session after the hangup"));
                // SAFETY: a process handle we own.
                unsafe { TerminateProcess(process.raw(), 1) };
            }
        }
    }

    /// The core's queue, a chunk at a time, to the connection's writer.
    fn feed_writer(&mut self) {
        let Some(connection) = self.connection.as_mut().filter(|c| c.in_flight == 0) else { return };
        let pending = self.core.pending_out();
        if pending.is_empty() {
            return;
        }
        let chunk = pending[..pending.len().min(WRITE_CHUNK)].to_vec();
        connection.in_flight = chunk.len();
        let _ = connection.out.send(chunk);
    }

    /// A new daemon takes over from the one before: there is only ever one.
    /// What the one before had sent is applied first — its last checkpoint
    /// and note are what the new one is to get.
    fn take_over(&mut self, pipe: Pipe) {
        if self.core.hung_up() {
            log(self.id, "refused a daemon: the session is being ended");
            pipe.cancel();
            return;
        }
        if let Some(old) = &self.connection {
            let (number, old) = (old.number, old.pipe.clone());
            // Read off the pipe: its reader has it then, and what it read
            // reaches the channel before the end it sees once cancelled.
            let deadline = Instant::now() + LAST_WORD;
            while old.unread().is_ok_and(|unread| unread > 0) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            old.cancel();
            while self.is_current(number) {
                let left = deadline.saturating_duration_since(Instant::now());
                match self.received.recv_timeout(left) {
                    Ok(Event::Gone(gone)) if gone == number => break,
                    Ok(event @ (Event::In(..) | Event::Wrote(..) | Event::Unwritable(_))) => self.handle(event),
                    Ok(event) => self.deferred.push_back(event),
                    Err(_) => break,
                }
            }
            self.drop_connection();
        }
        self.greet(pipe);
    }

    /// The hello goes at once, on a pipe nothing else has written to yet;
    /// the rest is queued in the core and goes as the daemon reads.
    fn greet(&mut self, pipe: Pipe) {
        let hello = self.core.connected(Instant::now());
        if pipe.write_all(&wire::frame(wire::HELLO, &hello.encode())).is_err() {
            pipe.cancel();
            self.core.disconnected(Instant::now());
            return;
        }
        self.connections += 1;
        let number = self.connections;
        let pipe = Arc::new(pipe);
        let (out, outgoing) = mpsc::channel::<Vec<u8>>();
        spawn("hold-send", {
            let (pipe, events) = (pipe.clone(), self.events.clone());
            move || {
                for chunk in outgoing {
                    let event = match pipe.write_all(&chunk) {
                        Ok(()) => Event::Wrote(number, chunk.len()),
                        Err(_) => Event::Unwritable(number),
                    };
                    let failed = matches!(event, Event::Unwritable(_));
                    if events.send(event).is_err() || failed {
                        return;
                    }
                }
            }
        });
        spawn("hold-receive", {
            let (pipe, events) = (pipe.clone(), self.events.clone());
            move || {
                let mut buffer = vec![0u8; 64 * 1024];
                loop {
                    match pipe.read(&mut buffer, None) {
                        Ok(Some(count)) if count > 0 => {
                            if events.send(Event::In(number, buffer[..count].to_vec())).is_err() {
                                return;
                            }
                        }
                        _ => {
                            let _ = events.send(Event::Gone(number));
                            return;
                        }
                    }
                }
            }
        });
        self.connection = Some(Connection { number, pipe, out, in_flight: 0 });
        log(self.id, "daemon connected");
    }

    fn drop_connection(&mut self) {
        if let Some(connection) = self.connection.take() {
            connection.pipe.cancel();
            self.core.disconnected(Instant::now());
            log(self.id, "daemon gone");
        }
    }

    fn write(&self, bytes: &[u8]) {
        if self.input_queued.load(Ordering::SeqCst) + bytes.len() > INPUT_CAP {
            log(self.id, &format!("{} bytes of input dropped: the console reads none", bytes.len()));
            return;
        }
        self.input_queued.fetch_add(bytes.len(), Ordering::SeqCst);
        if self.input.send(bytes.to_vec()).is_err() {
            self.input_queued.fetch_sub(bytes.len(), Ordering::SeqCst);
        }
    }

    fn leave(&self) {
        let _ = std::fs::remove_file(&self.marker);
        if let Some(connection) = &self.connection {
            connection.pipe.cancel();
        }
    }
}

fn spawn(name: &str, body: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new().name(name.into()).spawn(body).expect("a holder's thread");
}

/// Instances of the pipe, one after another: a new one waits before the
/// connected one is handed over, so the name never goes missing for the
/// next daemon.
fn accept(server: &pipe::Server, first: Pipe, events: &Sender<Event>, id: u64) {
    let mut waiting = first;
    loop {
        let accepted = waiting.accept();
        let next = match server.instance(false) {
            Ok(next) => next,
            Err(error) => {
                log(id, &format!("no next instance of the pipe: {error}"));
                return;
            }
        };
        let connected = std::mem::replace(&mut waiting, next);
        // The DACL lets only this user in; checked again on the connection
        // itself, as the Unix holder does (D311).
        let accepted = accepted.and_then(|()| match crate::peer::is_own_user_client(&connected) {
            Ok(true) => Ok(()),
            Ok(false) => Err(io::Error::new(io::ErrorKind::PermissionDenied, "a client of another user")),
            Err(error) => Err(error),
        });
        match accepted {
            Ok(()) => {
                if events.send(Event::Connected(connected)).is_err() {
                    return;
                }
            }
            Err(error) => {
                log(id, &format!("no daemon taken: {error}"));
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

fn read_output(mut output: File, events: &Sender<Event>, gate: &Gate) {
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        gate.wait();
        match output.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                if events.send(Event::Out(buffer[..count].to_vec())).is_err() {
                    return;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            // ERROR_BROKEN_PIPE: the console server is gone.
            Err(_) => break,
        }
    }
    let _ = events.send(Event::OutEnd);
}

fn write_input(mut input: File, items: &Receiver<Vec<u8>>, queued: &AtomicUsize) {
    for bytes in items {
        let result = input.write_all(&bytes);
        queued.fetch_sub(bytes.len(), Ordering::SeqCst);
        if result.is_err() {
            return;
        }
    }
}

/// The marker the daemon finds the holder by (`crate::holder_path`): an
/// empty file whose name is the pipe's, made after the pipe so that a
/// daemon that sees it finds the pipe too. `create_new`: a name that is
/// there already is somebody else's.
fn write_marker(dir: &Path, marker: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::OpenOptions::new().write(true).create_new(true).open(marker).map(drop)
}

fn anonymous_pipe() -> io::Result<(Handle, Handle)> {
    let (mut read, mut write): (HANDLE, HANDLE) = (std::ptr::null_mut(), std::ptr::null_mut());
    // SAFETY: two out handles; no security attributes, so neither is
    // inherited by anything we start.
    if unsafe { CreatePipe(&mut read, &mut write, std::ptr::null(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((Handle(read), Handle(write)))
}

/// A job for a session's processes: nothing ends when it closes — neither
/// with the holder nor with the daemon — and a process that asks to leave
/// it may.
fn session_job() -> io::Result<Handle> {
    // SAFETY: a job of our own, its limits set from a zeroed structure.
    unsafe {
        let job = Handle::checked(CreateJobObjectW(std::ptr::null(), std::ptr::null()))?;
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        if SetInformationJobObject(
            job.raw(),
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }
}

/// Starts the program attached to `hpc`, in the holder's folder and with
/// its environment — which the daemon made the session's (WIN10) — and no
/// handle of the holder's: its standard ones are the console's.
fn start_program(request: &Request, hpc: HPCON, job: &Handle) -> io::Result<(Handle, u32)> {
    let mut command_line = quote(OsStr::new(&request.program));
    for arg in &request.args {
        command_line.push(' ' as u16);
        command_line.extend(quote(OsStr::new(arg)));
    }
    command_line.push(0);
    let program = wide(&request.program);

    let mut size = 0usize;
    // SAFETY: the first call only reports the size the list needs.
    unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size) };
    let mut list = vec![0u8; size];
    let attributes = list.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
    // SAFETY: a buffer of the size asked for; the HPCON outlives the call.
    unsafe {
        if InitializeProcThreadAttributeList(attributes, 1, 0, &mut size) == 0 {
            return Err(io::Error::last_os_error());
        }
        if UpdateProcThreadAttribute(
            attributes,
            0,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
            hpc as *const std::ffi::c_void,
            std::mem::size_of::<HPCON>(),
            std::ptr::null_mut(),
            std::ptr::null(),
        ) == 0
        {
            let error = io::Error::last_os_error();
            DeleteProcThreadAttributeList(attributes);
            return Err(error);
        }
    }
    // SAFETY: zeroed is a valid STARTUPINFOEXW to fill in.
    let mut info: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    info.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    // The flag with no handles: the program's standard handles are the
    // console's, never the holder's own (the log).
    info.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    info.lpAttributeList = attributes;
    // SAFETY: zeroed is the documented initial state.
    let mut started: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: every pointer is to a NUL-terminated buffer that outlives the
    // call; the attribute list is initialised above.
    let ok = unsafe {
        CreateProcessW(
            program.as_ptr(),
            command_line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            // Suspended until it is in the session's job: whatever it starts
            // from its first instruction is in the job too.
            EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED,
            std::ptr::null(),
            std::ptr::null(),
            &info.StartupInfo,
            &mut started,
        )
    };
    let error = io::Error::last_os_error();
    // SAFETY: initialised above, deleted once.
    unsafe { DeleteProcThreadAttributeList(attributes) };
    if ok == 0 {
        return Err(error);
    }
    let (process, thread) = (Handle(started.hProcess), Handle(started.hThread));
    // Into the job and then on, or not at all: a program running outside
    // the session's job would outlive its hangup, and one left suspended
    // would hold the console for good.
    // SAFETY: handles of the process just made, ours.
    let failed = unsafe {
        if AssignProcessToJobObject(job.raw(), process.raw()) == 0 || ResumeThread(thread.raw()) == u32::MAX {
            Some(io::Error::last_os_error())
        } else {
            None
        }
    };
    if let Some(error) = failed {
        // SAFETY: as above; by its handle, which no other process can be.
        unsafe { TerminateProcess(process.raw(), 1) };
        return Err(error);
    }
    Ok((process, started.dwProcessId))
}

/// The pids in `job` now. The list is as long as the buffer given: asked
/// again with room for every process the job counts, a job that grows
/// between the two asks once more.
fn job_processes(job: &Handle) -> Vec<u32> {
    // JOBOBJECT_BASIC_PROCESS_ID_LIST: two u32 counts, then the pids as
    // pointer-sized values from offset 8.
    const HEAD: usize = 8 / std::mem::size_of::<usize>();
    let mut room = 64usize;
    for attempt in 0..8 {
        let mut buffer = vec![0usize; HEAD + room];
        // SAFETY: a buffer of the size given; the job is ours.
        let ok = unsafe {
            QueryInformationJobObject(
                job.raw(),
                JobObjectBasicProcessIdList,
                buffer.as_mut_ptr().cast(),
                (buffer.len() * std::mem::size_of::<usize>()) as u32,
                std::ptr::null_mut(),
            )
        };
        // SAFETY: reads the calling thread's last error.
        if ok == 0 && unsafe { GetLastError() } != ERROR_MORE_DATA {
            return Vec::new();
        }
        // SAFETY: the buffer starts with the list's header, aligned for it.
        let head = unsafe { &*(buffer.as_ptr() as *const JOBOBJECT_BASIC_PROCESS_ID_LIST) };
        let (assigned, listed) = (head.NumberOfAssignedProcesses as usize, head.NumberOfProcessIdsInList as usize);
        let pids = || buffer[HEAD..HEAD + listed.min(room)].iter().map(|&pid| pid as u32).collect();
        // A job that keeps growing faster than it is asked: what was listed.
        if assigned <= listed || attempt == 7 {
            return pids();
        }
        room = assigned + 16;
    }
    Vec::new()
}

/// The full path of the program `process` runs.
fn image(process: &Handle) -> Option<PathBuf> {
    let mut buffer = vec![0u16; 32 * 1024];
    let mut len = buffer.len() as u32;
    // SAFETY: a handle we own and a buffer of the length given.
    let ok = unsafe { QueryFullProcessImageNameW(process.raw(), PROCESS_NAME_WIN32, buffer.as_mut_ptr(), &mut len) };
    (ok != 0).then(|| PathBuf::from(String::from_utf16_lossy(&buffer[..len as usize])))
}

/// Whether the program at `image` is a console program: its PE header's
/// subsystem is `IMAGE_SUBSYSTEM_WINDOWS_CUI`.
fn is_console_program(image: &Path) -> bool {
    use std::io::{Seek as _, SeekFrom};
    let read = || -> io::Result<u16> {
        let mut file = File::open(image)?;
        let mut header = [0u8; 64];
        file.read_exact(&mut header)?;
        let pe = u32::from_le_bytes([header[60], header[61], header[62], header[63]]) as u64;
        // The signature (4), the file header (20), then the optional header,
        // whose subsystem is at 68 in both PE32 and PE32+.
        file.seek(SeekFrom::Start(pe + 4 + 20 + 68))?;
        let mut subsystem = [0u8; 2];
        file.read_exact(&mut subsystem)?;
        Ok(u16::from_le_bytes(subsystem))
    };
    read().is_ok_and(|subsystem| subsystem == 3)
}
