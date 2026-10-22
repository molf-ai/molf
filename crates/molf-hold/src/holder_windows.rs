//! The holder process on Windows (spec/windows.md WIN9a): it owns the
//! pseudoconsole and the program in it, keeps what the program printed since
//! the daemon's last snapshot, and hands all of it to whichever daemon
//! connects — the Linux holder's life (`holder.rs`), on ConPTY.
//!
//! What differs is what Windows cannot pass. A console's pipes could be
//! duplicated into the daemon, but `ResizePseudoConsole` works only for the
//! process that made the pseudoconsole: so input and size come to the holder
//! as `INPUT` and `RESIZE` frames, and it writes and resizes itself — one
//! path for both, rather than input by a duplicated pipe and size by a frame.
//!
//! Threads, not one loop: an anonymous pipe has no wait that `poll` would
//! give, and a process handle, a named pipe and the console's output are
//! three kinds of waiting. Every thread turns what it saw into an `Event`
//! for the one that owns the state.
//!
//! Like the Linux holder it never parses the program's output and never
//! answers the terminal's queries: the screen is the daemon's.

use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read, Write},
    os::windows::io::FromRawHandle,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    time::{Duration, Instant},
};

use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_INVALID_PARAMETER, HANDLE, HANDLE_FLAG_INHERIT, S_OK, SetHandleInformation,
        },
        System::{
            Console::{
                COORD, GetStdHandle, HPCON, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
            },
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation,
                QueryInformationJobObject, SetInformationJobObject,
            },
            LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW},
            Pipes::CreatePipe,
            Threading::{
                CREATE_SUSPENDED, CreateEventW, CreateProcessW, DeleteProcThreadAttributeList,
                EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList,
                LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcess, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION,
                PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, QueryFullProcessImageNameW,
                ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute,
                WaitForSingleObject,
            },
        },
    },
    core::HRESULT,
};

use crate::{
    pipe::{self, Pipe},
    win::{Handle, leave_event_name, quote, wide},
    wire::{self, Hello},
};

/// Output kept while no daemon listens; past it the program waits for one,
/// and nothing is lost.
const TAIL_CAP: usize = 64 << 20;
/// Output queued to a connected daemon; past it the program waits for the
/// daemon to catch up.
const OUTBOX_CAP: usize = 4 << 20;
/// How long output is still read after the program's exit: the console
/// server flushes what the program wrote last, and anything the program left
/// attached to the console (`start /b`) would keep it up for good — after
/// this the pseudoconsole is closed (DM10).
const DRAIN_AFTER_EXIT: Duration = Duration::from_millis(200);
/// How long a program has to act on `CTRL_CLOSE_EVENT` before the console
/// programs left in the session's job are ended: the five seconds Windows
/// gives a close handler (WIN9).
const CLOSE_GRACE: Duration = Duration::from_secs(5);
/// Input waiting for the console past this is dropped and logged: the
/// console server reads its input eagerly, so only a console that is gone
/// lets it pile up — and the daemon's own queue refuses long before.
const INPUT_CAP: usize = 64 << 20;
/// `PSEUDOCONSOLE_GLYPH_WIDTH_GRAPHEMES` (conpty.h, 1.25): widths by
/// grapheme cluster, as the engine measures them.
const GLYPH_WIDTH_GRAPHEMES: u32 = 0x08;

struct Request {
    dir: PathBuf,
    id: u64,
    cols: u16,
    rows: u16,
    /// The folder of molf's own `conpty.dll`; `None` is the system's ConPTY.
    conpty: Option<PathBuf>,
    program: String,
    args: Vec<String>,
}

/// `DIR ID COLS ROWS [--conpty DIR|system] -- PROGRAM [ARGS…]`. `--login`
/// means nothing on Windows and is passed over.
fn parse(args: &[String]) -> Option<Request> {
    let split = args.iter().position(|arg| arg == "--")?;
    let (head, tail) = (&args[..split], &args[split + 1..]);
    let (program, rest) = tail.split_first()?;
    let mut fixed = Vec::new();
    let mut conpty = None;
    let mut head = head.iter();
    while let Some(arg) = head.next() {
        match arg.as_str() {
            "--login" => {}
            "--conpty" => conpty = Some(head.next()?.clone()),
            _ => fixed.push(arg),
        }
    }
    let [dir, id, cols, rows] = fixed.as_slice() else { return None };
    Some(Request {
        dir: PathBuf::from(dir),
        id: id.parse().ok()?,
        cols: cols.parse().ok()?,
        rows: rows.parse().ok()?,
        conpty: conpty.filter(|dir| dir != "system").map(PathBuf::from),
        program: program.clone(),
        args: rest.to_vec(),
    })
}

/// The holder's whole life. Standard output is the daemon's pipe: one line,
/// `ready PID` or `failed CODE` (a Win32 error), and then it is closed.
/// Standard error is the log.
pub fn run(args: &[String]) -> ! {
    keep_standard_handles();
    let Some(request) = parse(args) else {
        say(&format!("failed {ERROR_INVALID_PARAMETER}"));
        log(0, "usage: molf-hold DIR ID COLS ROWS [--conpty DIR|system] -- PROGRAM [ARGS…]");
        std::process::exit(2);
    };
    let id = request.id;
    match Holder::start(request) {
        Ok((mut holder, events)) => {
            log(id, &format!("started program {}", holder.child));
            say(&format!("ready {}", std::process::id()));
            close_stdout();
            holder.serve(&events);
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

fn say(line: &str) {
    let _ = writeln!(io::stdout(), "{line}");
    let _ = io::stdout().flush();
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

/// One line on standard error, which the daemon pointed at `hold.log`.
fn log(id: u64, message: &str) {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let _ = writeln!(io::stderr(), "{secs} hold {id} [{}] {message}", std::process::id());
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

    fn is_open(&self) -> bool {
        self.hpc.lock().unwrap().is_some()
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
    /// Connection `n` is gone.
    Gone(u64),
    /// A write to connection `n` finished: its queue is shorter.
    Drained,
    /// The leave event: the Windows SIGTERM.
    Leave,
}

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

struct Connection {
    number: u64,
    pipe: Arc<Pipe>,
    out: Sender<Vec<u8>>,
    /// Bytes handed to the writer and not yet written.
    queued: Arc<AtomicUsize>,
    inbox: Vec<u8>,
}

impl Connection {
    fn send(&self, frame: Vec<u8>) {
        self.queued.fetch_add(frame.len(), Ordering::SeqCst);
        let _ = self.out.send(frame);
    }

    fn flushed(&self) -> bool {
        self.queued.load(Ordering::SeqCst) == 0
    }
}

struct Holder {
    id: u64,
    marker: PathBuf,
    console: Arc<Console>,
    /// Every process the session started, whoever its parent now is.
    job: Handle,
    /// Held so that `child` stays the program's pid for the holder's life.
    _process: Arc<Handle>,
    child: u32,
    events: Sender<Event>,
    gate: Arc<Gate>,
    input: Sender<Vec<u8>>,
    input_queued: Arc<AtomicUsize>,
    snapshot: Vec<u8>,
    note: Vec<u8>,
    /// Output from `base` on: what the snapshot does not cover.
    tail: Vec<u8>,
    base: u64,
    status: Option<i32>,
    drain_until: Option<Instant>,
    output_closed: bool,
    exit_sent: bool,
    hung_up: bool,
    released: bool,
    /// After a hang-up: when the console programs left are ended.
    grace_until: Option<Instant>,
    grace_done: bool,
    /// …and when the holder stops waiting for the program's end after that:
    /// what is left then is a window program.
    give_up_at: Option<Instant>,
    connection: Option<Connection>,
    connections: u64,
}

impl Holder {
    fn start(request: Request) -> io::Result<(Self, Receiver<Event>)> {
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
        if created != S_OK {
            return Err(io::Error::from_raw_os_error(created));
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
        let name = pipe::name(id, std::process::id()).map_err(kill)?;
        let server = pipe::Server::new(&name).map_err(kill)?;
        let first = server.instance(true).map_err(kill)?;
        let marker = crate::socket_path(&request.dir, id, std::process::id());
        write_marker(&request.dir, &marker, &name).map_err(kill)?;
        let leave = leave_event().map_err(kill)?;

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
        spawn("hold-leave", {
            let events = events.clone();
            move || {
                // SAFETY: an event handle we own.
                unsafe { WaitForSingleObject(leave.raw(), INFINITE) };
                let _ = events.send(Event::Leave);
            }
        });
        Ok((
            Holder {
                id,
                marker,
                console,
                job,
                _process: process,
                child,
                events,
                gate,
                input,
                input_queued,
                snapshot: Vec::new(),
                note: Vec::new(),
                tail: Vec::new(),
                base: 0,
                status: None,
                drain_until: None,
                output_closed: false,
                exit_sent: false,
                hung_up: false,
                released: false,
                grace_until: None,
                grace_done: false,
                give_up_at: None,
                connection: None,
                connections: 0,
            },
            received,
        ))
    }

    fn end(&self) -> u64 {
        self.base + self.tail.len() as u64
    }

    fn finished(&self) -> bool {
        self.status.is_some() && (self.output_closed || self.drain_until.is_some_and(|at| Instant::now() >= at))
    }

    fn serve(&mut self, events: &Receiver<Event>) {
        loop {
            self.deadlines();
            self.report_exit();
            if self.done() {
                return;
            }
            // With a daemon the tail is trimmed by its checkpoints, and what
            // bounds reading is the daemon keeping up; without one, the
            // tail. Once the program is over, what the console still says is
            // read and dropped: before 24H2 its close waits for that.
            let room = match &self.connection {
                Some(connection) => connection.queued.load(Ordering::SeqCst) < OUTBOX_CAP,
                None => self.tail.len() < TAIL_CAP,
            };
            self.gate.set(room || self.finished());
            let wake = [
                self.drain_until.filter(|_| !self.finished()),
                self.grace_until.filter(|_| !self.grace_done),
                self.give_up_at,
            ]
            .into_iter()
            .flatten()
            .min();
            let event = match wake {
                Some(at) => match events.recv_timeout(at.saturating_duration_since(Instant::now())) {
                    Ok(event) => event,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => return,
                },
                None => match events.recv() {
                    Ok(event) => event,
                    Err(_) => return,
                },
            };
            self.handle(event);
        }
    }

    /// When the holder is done: the program over and the daemon told, or
    /// hung up with nobody left to tell. A hang-up a second past its grace
    /// is done too: what is left is a window program, which a hang-up
    /// leaves alone, as Unix leaves what detached from the terminal.
    fn done(&self) -> bool {
        // A hang-up's grace runs out before the holder goes, unless nothing
        // is left in the session's job: what ignored the console's close —
        // a `ping` beside the shell — is ended only when it is over. The
        // holder that left with the shell would leave it running (seen on
        // the stand: the session test's `ping` outlived the hang-up).
        let grace_pending = self.grace_until.is_some() && !self.grace_done;
        if grace_pending && !(self.finished() && job_processes(&self.job).is_empty()) {
            return false;
        }
        let flushed = self.connection.as_ref().is_none_or(Connection::flushed);
        if self.finished() && (self.released || self.hung_up) && flushed {
            return true;
        }
        if self.hung_up && self.connection.is_none() && self.finished() {
            log(self.id, "hung up with nobody to report to");
            return true;
        }
        self.hung_up && self.give_up_at.is_some_and(|at| Instant::now() >= at)
    }

    fn deadlines(&mut self) {
        let now = Instant::now();
        // The program is over and the console still up: something it left
        // holds it (`start /b`). Closed, the reader sees the end.
        if self.drain_until.is_some_and(|at| now >= at) && self.console.is_open() {
            self.console.close();
        }
        if !self.grace_done && self.grace_until.is_some_and(|at| now >= at) {
            self.grace_done = true;
            self.give_up_at = Some(now + Duration::from_secs(1));
            for pid in job_processes(&self.job) {
                if image(pid).is_some_and(|image| is_console_program(&image)) {
                    log(self.id, &format!("ended {pid}, still in the session after the hang-up"));
                    terminate(pid);
                }
            }
        }
    }

    fn handle(&mut self, event: Event) {
        match event {
            Event::Out(bytes) => {
                if self.finished() {
                    return;
                }
                self.tail.extend_from_slice(&bytes);
                if let Some(connection) = &self.connection {
                    connection.send(wire::frame(wire::OUT, &bytes));
                }
            }
            Event::OutEnd => self.output_closed = true,
            Event::Exited(code) => {
                log(self.id, &format!("program ended, code {code}"));
                self.status = Some(code);
                self.drain_until = Some(Instant::now() + DRAIN_AFTER_EXIT);
            }
            Event::Connected(pipe) => self.greet(pipe),
            Event::In(number, bytes) => self.receive(number, &bytes),
            Event::Gone(number) => {
                if self.connection.as_ref().is_some_and(|c| c.number == number) {
                    self.drop_connection();
                }
            }
            Event::Drained => {}
            Event::Leave => {
                log(self.id, "asked to leave");
                self.hang_up();
            }
        }
    }

    fn report_exit(&mut self) {
        if self.exit_sent || !self.finished() {
            return;
        }
        if let (Some(connection), Some(status)) = (&self.connection, self.status) {
            connection.send(wire::frame(wire::EXIT, &status.to_le_bytes()));
            self.exit_sent = true;
        }
    }

    /// A new daemon takes over from the one before: there is only ever one.
    fn greet(&mut self, pipe: Pipe) {
        self.drop_connection();
        self.connections += 1;
        let number = self.connections;
        let pipe = Arc::new(pipe);
        let (out, outgoing) = mpsc::channel::<Vec<u8>>();
        let queued = Arc::new(AtomicUsize::new(0));
        spawn("hold-send", {
            let (pipe, queued, events) = (pipe.clone(), queued.clone(), self.events.clone());
            move || {
                for frame in outgoing {
                    if pipe.write_all(&frame).is_err() {
                        let _ = events.send(Event::Gone(number));
                        return;
                    }
                    queued.fetch_sub(frame.len(), Ordering::SeqCst);
                    let _ = events.send(Event::Drained);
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
        let finished = self.finished();
        let hello = Hello {
            version: crate::VERSION,
            id: self.id,
            child: self.child as i32,
            base: self.base,
            end: self.end(),
            exit: self.status.filter(|_| finished),
        };
        let connection = Connection { number, pipe, out, queued, inbox: Vec::new() };
        connection.send(wire::frame(wire::HELLO, &hello.encode()));
        connection.send(wire::kept(&self.snapshot, &self.note));
        connection.send(wire::frame(wire::OUT, &self.tail));
        self.exit_sent = finished;
        self.connection = Some(connection);
        log(self.id, "daemon connected");
    }

    fn drop_connection(&mut self) {
        if let Some(connection) = self.connection.take() {
            connection.pipe.cancel();
            log(self.id, "daemon gone");
        }
    }

    fn receive(&mut self, number: u64, bytes: &[u8]) {
        let Some(connection) = self.connection.as_mut().filter(|c| c.number == number) else { return };
        connection.inbox.extend_from_slice(bytes);
        let inbox = std::mem::take(&mut connection.inbox);
        let mut at = 0;
        while let Some((tag, payload, used)) = wire::parse(&inbox[at..]) {
            match tag {
                wire::CHECKPOINT => {
                    if let Some((offset, blob)) = wire::split_checkpoint(payload) {
                        self.checkpoint(offset, blob);
                    }
                }
                wire::NOTE => self.note = payload.to_vec(),
                wire::HANGUP => self.hang_up(),
                wire::RELEASE => self.released = true,
                wire::INPUT => self.write(payload),
                wire::RESIZE => {
                    if let Some((cols, rows)) = wire::split_resize(payload) {
                        self.console.resize(cols, rows);
                    }
                }
                // A later daemon's, and means nothing here.
                _ => {}
            }
            at += used;
        }
        if let Some(connection) = self.connection.as_mut().filter(|c| c.number == number) {
            connection.inbox = inbox[at..].to_vec();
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

    fn checkpoint(&mut self, offset: u64, blob: &[u8]) {
        if offset < self.base || offset > self.end() {
            return;
        }
        self.tail.drain(..(offset - self.base) as usize);
        self.base = offset;
        self.snapshot = blob.to_vec();
    }

    /// Windows' hang-up: the console closes and every process attached
    /// hears `CTRL_CLOSE_EVENT`; the console programs still in the job
    /// after the grace are ended (WIN9).
    fn hang_up(&mut self) {
        self.hung_up = true;
        if self.status.is_some() || self.grace_until.is_some() {
            return;
        }
        self.console.close();
        self.grace_until = Some(Instant::now() + CLOSE_GRACE);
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

/// The marker the daemon finds the holder by (`crate::socket_path`), written
/// whole: a daemon looking at the directory reads a name or no file.
fn write_marker(dir: &Path, marker: &Path, name: &str) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let temp = marker.with_extension("tmp");
    std::fs::write(&temp, name)?;
    std::fs::rename(&temp, marker)
}

fn leave_event() -> io::Result<Handle> {
    let name = leave_event_name(std::process::id());
    // SAFETY: a NUL-terminated name; manual reset, not set.
    Handle::checked(unsafe { CreateEventW(std::ptr::null(), 1, 0, name.as_ptr()) })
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
    // SAFETY: handles of the process just made, ours to use and close.
    unsafe {
        AssignProcessToJobObject(job.raw(), started.hProcess);
        ResumeThread(started.hThread);
        drop(Handle(started.hThread));
    }
    Ok((Handle(started.hProcess), started.dwProcessId))
}

/// The pids in `job` now.
fn job_processes(job: &Handle) -> Vec<u32> {
    // JOBOBJECT_BASIC_PROCESS_ID_LIST: two u32 counts, then the pids as
    // pointer-sized values.
    let mut buffer = vec![0usize; 1 + 1024];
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
    if ok == 0 {
        return Vec::new();
    }
    let listed = (buffer[0] >> 32) as usize;
    buffer[1..1 + listed.min(1024)].iter().map(|&pid| pid as u32).collect()
}

/// The full path of the program `pid` runs.
fn image(pid: u32) -> Option<PathBuf> {
    // SAFETY: a plain call; the handle is owned right after.
    let process = Handle::checked(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) }).ok()?;
    let mut buffer = vec![0u16; 32 * 1024];
    let mut len = buffer.len() as u32;
    // SAFETY: a handle we own and a buffer of the length given.
    let ok = unsafe { QueryFullProcessImageNameW(process.raw(), PROCESS_NAME_WIN32, buffer.as_mut_ptr(), &mut len) };
    (ok != 0).then(|| PathBuf::from(String::from_utf16_lossy(&buffer[..len as usize])))
}

fn terminate(pid: u32) {
    // SAFETY: a plain call; the handle is owned right after.
    if let Ok(process) = Handle::checked(unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) }) {
        // SAFETY: a process handle we own.
        unsafe { TerminateProcess(process.raw(), 1) };
    }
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
