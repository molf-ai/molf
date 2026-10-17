//! The pseudoconsole under a session on Windows (plan/windows.md, slice 2).
//!
//! **Which ConPTY.** molf's own `conpty.dll` and `OpenConsole.exe` from the
//! `Microsoft.Windows.Console.ConPTY` package, beside the program (or in
//! `MOLF_CONPTY`), as WezTerm, VS Code and herdr ship theirs: since 1.22 it
//! passes a program's VT through — OSC 7/133/9;9, the kitty keyboard, mouse,
//! synchronized output — where the system's re-renders the screen. The
//! system's is the fallback, and `MOLF_CONPTY=system` asks for it.
//!
//! **How a session ends.** Right after the start the HPCON's own reference to
//! the console server is released (`ConptyReleasePseudoConsole`), so the
//! server exits with its last client and the output pipe breaks:
//! `ERROR_BROKEN_PIPE` is Unix's EIO. Whatever outlives the program attached
//! to the console — `start /b`, a detached job — would keep the pipe open,
//! so the waiter closes the pseudoconsole a moment after the program's exit,
//! as the Unix reader stops after `AFTER_EXIT` (DM10). The system ConPTY has
//! no release, and ends the same way through that close.
//!
//! **Hanging up** is `ClosePseudoConsole`: every process attached gets
//! `CTRL_CLOSE_EVENT`, Windows' SIGHUP. Called off the reader's thread —
//! before 24H2 it waits until the output is drained, and only the reader
//! drains it. The event does not always arrive: with sessions starting and
//! ending beside it, a `ping` the session ran outlived the close (measured
//! on the stand, with molf's ConPTY and the system's alike). So the session
//! keeps its processes in a job — one that kills nothing when it closes and
//! lets go of whoever asks to leave it — and after the grace Windows itself
//! gives a close handler, the console programs still in it are ended: what
//! the console's hang-up meant to end. Window programs started from the
//! shell — `code .`, `notepad` — are not console programs and are left
//! alone, as a hang-up on Unix leaves what detached from the terminal.
//! (`KILL_ON_JOB_CLOSE` was the alternative, and fell: it would end those
//! too, harder than Unix is.)

use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::FromRawHandle,
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::Ordering,
        mpsc::{self, Receiver, Sender},
    },
    time::Duration,
};

use molf_platform::windows::{Handle, inspect, quote, wide};
use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, S_OK},
        Security::{TOKEN_DUPLICATE, TOKEN_IMPERSONATE, TOKEN_QUERY},
        System::{
            Console::{COORD, HPCON},
            Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock},
            LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW},
            Pipes::CreatePipe,
            Threading::{
                CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
                EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, GetExitCodeProcess, INFINITE,
                InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcessToken,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES,
                STARTUPINFOEXW, UpdateProcThreadAttribute, WaitForSingleObject,
            },
        },
    },
    core::HRESULT,
};

use super::default_env;
use crate::{Event, Exit, Foreground, Launch, PtyId, Shared, Size, input::write_queued};

/// How long the reader goes on after the program's exit: see the Unix
/// reader's `AFTER_EXIT`. Here it is how long the console may stay up for
/// what the program left attached to it.
const AFTER_EXIT: Duration = Duration::from_millis(200);

/// `PSEUDOCONSOLE_GLYPH_WIDTH_GRAPHEMES`: widths by grapheme cluster, as the
/// engine measures them. Not `INHERIT_CURSOR`, which makes the console wait
/// for a cursor report nobody sends. `portable-pty`'s 0x8 meant passthrough
/// in an older ConPTY; the bit has changed meaning since (conpty.h, 1.25).
const GLYPH_WIDTH_GRAPHEMES: u32 = 0x08;

type CreateFn = unsafe extern "system" fn(COORD, HANDLE, HANDLE, u32, *mut HPCON) -> HRESULT;
type ResizeFn = unsafe extern "system" fn(HPCON, COORD) -> HRESULT;
type CloseFn = unsafe extern "system" fn(HPCON);
type ReleaseFn = unsafe extern "system" fn(HPCON) -> HRESULT;

struct Api {
    create: CreateFn,
    resize: ResizeFn,
    close: CloseFn,
    /// Only molf's own ConPTY has it.
    release: Option<ReleaseFn>,
    flags: u32,
}

/// Finds the ConPTY now rather than at the first session (`choose_conpty`).
pub(crate) fn choose() {
    let _ = api();
}

/// The ConPTY in use, found once per process.
fn api() -> &'static Api {
    static API: OnceLock<Api> = OnceLock::new();
    API.get_or_init(|| {
        let forced_system = std::env::var_os("MOLF_CONPTY").is_some_and(|v| v == "system");
        let own = if forced_system { None } else { conpty_dirs().into_iter().find_map(|dir| load(&dir)) };
        match own {
            Some((api, dir)) => {
                tracing::info!(dir = %dir.display(), "ConPTY: molf's own");
                api
            }
            None => {
                tracing::info!("ConPTY: the system's");
                Api {
                    create: windows_sys::Win32::System::Console::CreatePseudoConsole,
                    resize: windows_sys::Win32::System::Console::ResizePseudoConsole,
                    close: windows_sys::Win32::System::Console::ClosePseudoConsole,
                    release: None,
                    flags: 0,
                }
            }
        }
    })
}

/// Where molf's `conpty.dll` may lie: `MOLF_CONPTY`, beside the program,
/// and one up — a test binary runs from `target\debug\deps`.
fn conpty_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("MOLF_CONPTY").map(PathBuf::from).into_iter().collect();
    if let Some(exe_dir) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)) {
        dirs.push(exe_dir.clone());
        if let Some(up) = exe_dir.parent() {
            dirs.push(up.to_path_buf());
        }
    }
    dirs
}

fn load(dir: &Path) -> Option<(Api, PathBuf)> {
    let dll = dir.join("conpty.dll");
    if !dll.is_file() {
        return None;
    }
    let name = wide(&dll);
    // SAFETY: a NUL-terminated path; the module stays loaded for the
    // process's life, which the function pointers need.
    let module = unsafe { LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
    if module.is_null() {
        tracing::warn!(dll = %dll.display(), "ConPTY: {} not loaded", io::Error::last_os_error());
        return None;
    }
    // The package exports both spellings; older ones only the plain names.
    let symbol = |names: &[&[u8]]| {
        // SAFETY: NUL-terminated names in a module we loaded.
        names.iter().find_map(|name| unsafe { GetProcAddress(module, name.as_ptr()) })
    };
    type Symbol = unsafe extern "system" fn() -> isize;
    // SAFETY: the signatures conpty.h gives these exports.
    unsafe {
        let api = Api {
            create: std::mem::transmute::<Symbol, CreateFn>(symbol(&[
                b"ConptyCreatePseudoConsole\0",
                b"CreatePseudoConsole\0",
            ])?),
            resize: std::mem::transmute::<Symbol, ResizeFn>(symbol(&[
                b"ConptyResizePseudoConsole\0",
                b"ResizePseudoConsole\0",
            ])?),
            close: std::mem::transmute::<Symbol, CloseFn>(symbol(&[
                b"ConptyClosePseudoConsole\0",
                b"ClosePseudoConsole\0",
            ])?),
            release: symbol(&[b"ConptyReleasePseudoConsole\0"]).map(|f| std::mem::transmute::<Symbol, ReleaseFn>(f)),
            flags: GLYPH_WIDTH_GRAPHEMES,
        };
        Some((api, dir.to_path_buf()))
    }
}

fn coord(size: Size) -> COORD {
    COORD { X: size.cols.min(i16::MAX as u16) as i16, Y: size.rows.min(i16::MAX as u16) as i16 }
}

/// The pseudoconsole, closed once by whoever comes first: the waiter after
/// the program's exit, or a hang-up.
struct Console(Mutex<Option<HPCON>>);

// SAFETY: an HPCON is a handle any thread may pass to the ConPTY calls.
unsafe impl Send for Console {}
unsafe impl Sync for Console {}

impl Console {
    fn resize(&self, size: Size) {
        if let Some(hpc) = *self.0.lock().unwrap() {
            // SAFETY: a live HPCON, under the lock that closes it.
            unsafe { (api().resize)(hpc, coord(size)) };
        }
    }

    /// Closes it on a thread of its own: the call may wait until the
    /// output is drained.
    fn close(self: &Arc<Self>) {
        let Some(hpc) = self.0.lock().unwrap().take() else { return };
        let hpc = hpc as usize;
        let spawned = std::thread::Builder::new().name("conpty-close".into()).spawn(move || {
            // SAFETY: taken out of the lock above, so closed exactly once.
            unsafe { (api().close)(hpc as HPCON) };
        });
        if spawned.is_err() {
            // SAFETY: as above.
            unsafe { (api().close)(hpc as HPCON) };
        }
    }
}

/// The pseudoconsole and the program in it, as the session keeps them.
pub(crate) struct Terminal {
    console: Arc<Console>,
    /// Held so that `pid` stays the program's for the session's life.
    _process: Arc<Handle>,
    pid: u32,
    /// Every process the session started, whoever its parent now is.
    job: Arc<Handle>,
}

/// How long a program has to act on `CTRL_CLOSE_EVENT` before it is ended:
/// the five seconds Windows gives a close handler.
const CLOSE_GRACE: Duration = Duration::from_secs(5);

/// What the threads take.
pub(crate) struct Ends {
    writer: File,
    reader: File,
    console: Arc<Console>,
    process: Arc<Handle>,
}

impl Terminal {
    /// A pseudoconsole of `size` with the program in it. An error means there
    /// is no program: it could not be found or started, or its folder is not
    /// there — as on Unix, not an exit.
    pub(crate) fn spawn(id: PtyId, launch: &Launch, size: Size) -> io::Result<(Self, Ends)> {
        // One at a time. ConPTY hands its pipes to the console server it
        // starts by making them inheritable for a moment; a second
        // pseudoconsole made in that moment gives its server copies of the
        // first one's, and the first one's console then never sees its end
        // (measured: in parallel tests a hang-up left `ping` running).
        let _one_at_a_time = spawn_guard();
        let (input_read, input_write) = pipe()?;
        let (output_read, output_write) = pipe()?;
        let api = api();
        let mut hpc: HPCON = 0;
        // SAFETY: two pipe ends we own; ConPTY duplicates them.
        let created = unsafe { (api.create)(coord(size), input_read.raw(), output_write.raw(), api.flags, &mut hpc) };
        if created != S_OK {
            return Err(io::Error::from_raw_os_error(created));
        }
        // Ours to close now: the console server has its own copies, and ours
        // would keep the output pipe from ever breaking.
        drop((input_read, output_write));
        let console = Arc::new(Console(Mutex::new(Some(hpc))));

        let job = Arc::new(session_job()?);
        let started = start(id, launch, hpc, &job);
        let (process, pid) = match started {
            Ok(started) => started,
            Err(error) => {
                console.close();
                return Err(error);
            }
        };
        if let Some(release) = api.release {
            // SAFETY: a live HPCON; it stays valid for resize and close.
            unsafe { release(hpc) };
        }
        let process = Arc::new(process);
        // SAFETY: the handles are ours and each goes into one File.
        let (writer, reader) = unsafe {
            (File::from_raw_handle(input_write.into_raw().cast()), File::from_raw_handle(output_read.into_raw().cast()))
        };
        Ok((
            Self { console: console.clone(), _process: process.clone(), pid, job },
            Ends { writer, reader, console, process },
        ))
    }

    pub(crate) fn resize(&self, size: Size) {
        self.console.resize(size);
    }

    /// The program the person runs in the shell, if any: the newest child
    /// of the session's program, console hosts aside. Without one, the
    /// session's own program, its leader. Windows has no foreground group;
    /// the tree is what there is (plan/windows.md).
    pub(crate) fn foreground(&self) -> Option<Foreground> {
        let all = inspect::snapshot();
        let kids = |pid: u32| {
            inspect::children(&all, pid)
                .into_iter()
                .filter(|entry| !inspect::is_console_host(&entry.name))
                .collect::<Vec<_>>()
        };
        // The shell itself: through a launcher of Git for Windows to the
        // `bash.exe` it starts, which is the session's program in all but
        // name.
        let mut shell = self.pid;
        while inspect::image(shell).is_some_and(|image| inspect::is_launcher(&image)) {
            match kids(shell).as_slice() {
                [only] => shell = only.pid,
                _ => break,
            }
        }
        let (pid, name, leader) = match kids(shell).pop().or_else(|| self.escaped(&all, shell)) {
            Some(entry) => (entry.pid, entry.name, false),
            None => (shell, all.iter().find(|entry| entry.pid == shell)?.name.clone(), true),
        };
        let comm = Path::new(&name).file_stem().map_or(name.clone(), |stem| stem.to_string_lossy().into_owned());
        Some(Foreground { pid: pid as i32, comm, cwd: inspect::cwd(pid), leader })
    }

    /// What an MSYS shell runs, which Windows does not count as its child:
    /// Git Bash's `exec` starts the program from a forked process that then
    /// ends, and an MSYS program does not even carry the session's
    /// variables in its Windows environment (measured: `sleep` had none).
    /// What it shares with the shell is the console: of the processes
    /// attached to this session's pseudoconsole — its process list, as a
    /// terminal's on Unix — the oldest one started after the shell is the
    /// command typed. Only for a shell of MSYS (its `msys-2.0.dll` beside
    /// it): other shells' programs are their children.
    fn escaped(&self, all: &[inspect::Entry], shell: u32) -> Option<inspect::Entry> {
        let image = inspect::image(shell)?;
        if !image.parent().is_some_and(|dir| dir.join("msys-2.0.dll").is_file()) {
            return None;
        }
        let born = inspect::created(shell)?;
        let attached = {
            let _no_starts = spawn_guard();
            inspect::console_processes(shell)?
        };
        let mut found: Vec<(u64, inspect::Entry)> = attached
            .into_iter()
            .filter(|&pid| pid != shell && pid != self.pid)
            .filter_map(|pid| all.iter().find(|entry| entry.pid == pid))
            .filter(|entry| !inspect::is_console_host(&entry.name))
            .filter_map(|entry| Some((inspect::created(entry.pid)?, entry.clone())))
            .filter(|(at, _)| *at > born)
            .collect();
        found.sort_by_key(|(at, _)| *at);
        found.into_iter().next().map(|(_, entry)| entry)
    }

    /// Windows' hang-up: the console closes and every process attached to
    /// it hears `CTRL_CLOSE_EVENT`.
    pub(crate) fn hang_up(&self) {
        self.console.close();
        let job = self.job.clone();
        let _ = std::thread::Builder::new().name("hang-up".into()).spawn(move || {
            std::thread::sleep(CLOSE_GRACE);
            for pid in job_processes(&job) {
                if inspect::image(pid).is_some_and(|image| is_console_program(&image)) {
                    let _ = molf_platform::process::kill(pid);
                }
            }
        });
    }
}

/// A job for a session's processes: nothing ends when it closes, and a
/// process that asks to leave it may — the daemon molf starts from a molf
/// terminal does.
fn session_job() -> io::Result<Handle> {
    use windows_sys::Win32::System::JobObjects::{
        CreateJobObjectW, JOB_OBJECT_LIMIT_BREAKAWAY_OK, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };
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

/// The pids in `job` now.
fn job_processes(job: &Handle) -> Vec<u32> {
    use windows_sys::Win32::System::JobObjects::{JobObjectBasicProcessIdList, QueryInformationJobObject};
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

/// Whether the program at `image` is a console program: its PE header's
/// subsystem is `IMAGE_SUBSYSTEM_WINDOWS_CUI`.
fn is_console_program(image: &Path) -> bool {
    use std::io::{Read as _, Seek as _, SeekFrom};
    let read = || -> io::Result<u16> {
        let mut file = File::open(image)?;
        let mut header = [0u8; 64];
        file.read_exact(&mut header)?;
        let pe = u32::from_le_bytes(header[60..64].try_into().unwrap()) as u64;
        // The signature (4), the file header (20), then the optional header,
        // whose subsystem is at 68 in both PE32 and PE32+.
        file.seek(SeekFrom::Start(pe + 4 + 20 + 68))?;
        let mut subsystem = [0u8; 2];
        file.read_exact(&mut subsystem)?;
        Ok(u16::from_le_bytes(subsystem))
    };
    read().is_ok_and(|subsystem| subsystem == 3)
}

/// Held while a pseudoconsole is made, and by whoever in the daemon starts
/// a process with `std::process::Command`: std passes every inheritable
/// handle to its child, and ConPTY's own handles are inheritable for a
/// moment while its console server starts. A child started in that moment
/// keeps the console's pipe open for as long as it lives, and a hang-up of
/// that session then ends nothing (measured: `setx` beside a test's
/// session kept its `ping` alive).
fn spawn_guard() -> std::sync::MutexGuard<'static, ()> {
    static SPAWN: Mutex<()> = Mutex::new(());
    SPAWN.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) fn start_guard() -> Option<std::sync::MutexGuard<'static, ()>> {
    Some(spawn_guard())
}

/// Two keys in the form ConPTY can read (`keys`).
pub(crate) use super::keys::for_conpty as key_bytes;

fn pipe() -> io::Result<(Handle, Handle)> {
    let (mut read, mut write): (HANDLE, HANDLE) = (std::ptr::null_mut(), std::ptr::null_mut());
    // SAFETY: two out handles; no security attributes, so neither is
    // inherited by anything we start.
    if unsafe { CreatePipe(&mut read, &mut write, std::ptr::null(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((Handle(read), Handle(write)))
}

/// Starts the program attached to `hpc`: its own environment (D266), no
/// handle of the daemon's — not even its standard ones, which are the
/// daemon's log.
fn start(id: PtyId, launch: &Launch, hpc: HPCON, job: &Handle) -> io::Result<(Handle, u32)> {
    let env = environment(id, launch);
    let program = resolve(&launch.program, &env)?;
    let mut command_line = quote(OsStr::new(&launch.program));
    for arg in &launch.args {
        command_line.push(' ' as u16);
        command_line.extend(quote(OsStr::new(arg)));
    }
    command_line.push(0);
    let mut block: Vec<u16> = Vec::new();
    for (name, value) in &env {
        block.extend(name.encode_wide());
        block.push('=' as u16);
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    let program = wide(&program);
    let cwd = wide(&launch.cwd);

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
    let mut info: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    info.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    // The flag with no handles: the program's standard handles are the
    // console's, never the daemon's own (its log).
    info.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    info.lpAttributeList = attributes;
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
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED,
            block.as_ptr().cast(),
            cwd.as_ptr(),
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
        windows_sys::Win32::System::JobObjects::AssignProcessToJobObject(job.raw(), started.hProcess);
        ResumeThread(started.hThread);
        CloseHandle(started.hThread);
    }
    Ok((Handle(started.hProcess), started.dwProcessId))
}

/// The session's environment: the person's as the registry has it now
/// (D266) — what `CreateEnvironmentBlock` makes for a new logon, as Explorer
/// does — then what identifies the session, then the launch's own. Sorted
/// without regard to case, one entry per name, as CreateProcess wants it.
fn environment(id: PtyId, launch: &Launch) -> Vec<(OsString, OsString)> {
    let mut env = crate::base_environment();
    let mut set = |name: &str, value: &str| {
        env.retain(|(existing, _)| !existing.eq_ignore_ascii_case(name));
        env.push((name.into(), value.into()));
    };
    for (name, value) in default_env(id).iter().chain(&launch.env) {
        set(name, value);
    }
    env.retain(|(name, _)| !launch.unset.iter().any(|unset| name.eq_ignore_ascii_case(unset.as_str())));
    env.sort_by_key(|(name, _)| name.to_string_lossy().to_uppercase());
    env
}

/// The person's environment as a new logon would have it, read from the
/// registry now (D266). The process's own when Windows will not make one.
pub(crate) fn base_environment() -> Vec<(OsString, OsString)> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: our own process's token, opened to query and closed below.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_IMPERSONATE, &mut token) }
        == 0
    {
        return std::env::vars_os().collect();
    }
    let token = Handle(token);
    let mut block: *mut std::ffi::c_void = std::ptr::null_mut();
    // SAFETY: an out pointer for a block userenv allocates and we destroy.
    if unsafe { CreateEnvironmentBlock(&mut block, token.raw(), 0) } == 0 || block.is_null() {
        return std::env::vars_os().collect();
    }
    let mut env = Vec::new();
    let mut at = block as *const u16;
    // SAFETY: a block of NUL-terminated strings ending with an empty one.
    unsafe {
        loop {
            let len = (0..).take_while(|&i| *at.add(i) != 0).count();
            if len == 0 {
                break;
            }
            let entry = OsString::from_wide(std::slice::from_raw_parts(at, len));
            // A name may begin with `=` (`=C:`); the first `=` after the
            // first character ends it.
            let text = entry.to_string_lossy().into_owned();
            if let Some(split) = text[1..].find('=').map(|i| i + 1) {
                env.push((OsString::from(&text[..split]), OsString::from(&text[split + 1..])));
            }
            at = at.add(len + 1);
        }
        DestroyEnvironmentBlock(block);
    }
    env
}

/// The program's full path. A bare name is looked for on the session's
/// `PATH` — the fresh one, not the daemon's — with `PATHEXT`, as the shell
/// would; CreateProcess would only search the daemon's.
fn resolve(program: &str, env: &[(OsString, OsString)]) -> io::Result<PathBuf> {
    let path = Path::new(program);
    if path.components().count() > 1 || path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    let var = |name: &str| env.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.clone());
    let extensions = var("PATHEXT").map_or_else(|| ".COM;.EXE".to_string(), |v| v.to_string_lossy().into_owned());
    let has_extension = path.extension().is_some();
    for dir in std::env::split_paths(&var("PATH").unwrap_or_default()) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        if has_extension && dir.join(path).is_file() {
            return Ok(dir.join(path));
        }
        for ext in
            extensions.split(';').filter(|ext| ext.eq_ignore_ascii_case(".exe") || ext.eq_ignore_ascii_case(".com"))
        {
            let candidate = dir.join(format!("{program}{}", ext.to_ascii_lowercase()));
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    Err(io::Error::new(io::ErrorKind::NotFound, format!("{program}: not found on PATH")))
}

/// The reader, the writer and the waiter. All hold the session's shared
/// part; none holds the `Session`, whose drop hangs up.
pub(crate) fn spawn_threads(shared: &Arc<Shared>, ends: Ends) {
    let Ends { writer, reader, console, process } = ends;
    let id = shared.id;
    let writing = shared.clone();
    std::thread::Builder::new()
        .name(format!("pty-in-{}", id.0))
        .spawn(move || write_queued(&writing.input, writer))
        .expect("pty writer thread");

    let (read_done, reader_ended): (Sender<()>, Receiver<()>) = mpsc::channel();
    let waiting = process.clone();
    std::thread::Builder::new()
        .name(format!("pty-wait-{}", id.0))
        .spawn(move || {
            // SAFETY: a process handle the session keeps open.
            unsafe { WaitForSingleObject(waiting.raw(), INFINITE) };
            // The output the program wrote just before its end, then the
            // console, whatever still holds it (DM10).
            let _ = reader_ended.recv_timeout(AFTER_EXIT);
            console.close();
        })
        .expect("pty wait thread");

    let reading = shared.clone();
    std::thread::Builder::new()
        .name(format!("pty-{}", id.0))
        .spawn(move || {
            read_until_end(&reading, reader);
            let _ = read_done.send(());
            reading.input.close();
            let exit = reap(&reading, &process);
            reading.emit(Event::Output);
            reading.emit(Event::Exited(exit));
        })
        .expect("pty reader thread");
}

fn read_until_end(shared: &Shared, mut output: File) {
    let mut buf = vec![0u8; 65536];
    loop {
        let n = match output.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            // ERROR_BROKEN_PIPE: the console server is gone.
            Err(_) => break,
        };
        tracing::trace!(target: "molf_session::pty", session = shared.id.0, bytes = n, head = ?String::from_utf8_lossy(&buf[..n.min(80)]), "read");
        shared.term.lock().unwrap().feed(&buf[..n]);
        shared.bytes.fetch_add(n as u64, Ordering::Relaxed);
        shared.deliver_reported();
        shared.emit(Event::Output);
    }
}

/// The program's exit code, noted under the lock a hang-up checks. The
/// handle keeps the pid the program's for as long as the session lives.
fn reap(shared: &Shared, process: &Handle) -> Exit {
    // SAFETY: a process handle we keep open.
    unsafe { WaitForSingleObject(process.raw(), INFINITE) };
    let mut exit = shared.exit.lock().unwrap();
    let mut code = 0u32;
    // SAFETY: as above.
    let known = unsafe { GetExitCodeProcess(process.raw(), &mut code) } != 0;
    let ended = if known { Exit::Code(code as i32) } else { Exit::Unknown };
    *exit = Some(ended);
    ended
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    fn quoted(arg: &str) -> String {
        String::from_utf16(&molf_platform::windows::quote(OsStr::new(arg))).unwrap()
    }

    #[test]
    fn arguments_are_quoted_as_the_c_runtime_reads_them() {
        assert_eq!(quoted("plain"), "plain");
        assert_eq!(quoted(""), "\"\"");
        assert_eq!(quoted("two words"), "\"two words\"");
        assert_eq!(quoted(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(quoted(r"C:\dir with space\"), r#""C:\dir with space\\""#);
        assert_eq!(quoted(r"C:\no\space"), r"C:\no\space");
    }
}
