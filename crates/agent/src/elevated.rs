//! A game run as administrator denies our process: the host executable, started again elevated through UAC
//! (`runas`), does that one load.

use std::{
    env,
    ffi::OsStr,
    io::{self, Write},
    mem,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr,
    sync::OnceLock,
};

use anyhow::{Result, anyhow, bail, ensure};
use model::{Failure, FailureKind, Process};
use windows_sys::Win32::{
    Foundation::{ERROR_CANCELLED, WAIT_OBJECT_0},
    Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
    System::Threading::{GetCurrentProcess, GetExitCodeProcess, OpenProcessToken, WaitForSingleObject},
    UI::{
        Shell::{SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
        WindowsAndMessaging::SW_HIDE,
    },
};

use crate::{handle::Handle, image::Image, inject, process, request::Request};

const FLAG: &str = "--agent-load";
const LIST: &str = "--agent-list";
const ALLOC: &str = "--agent-alloc";
const START: &str = "--agent-start";
// UAC's prompt is answered before the copy starts: this covers its load alone.
const WITHIN_MS: u32 = 60_000;

// The elevated copy's exit codes.
const LOADED: u32 = 0;
/// Something may have run in the game: the image stays locked.
const FAILED: u32 = 1;
const DENIED: u32 = 2;
const ARCHITECTURE: u32 = 3;
/// Nothing ran: a bad request, an image or a process that does not check out.
const REFUSED: u32 = 4;

/// The executable a denied load starts elevated: set only by `serve_elevated`.
static HOST: OnceLock<PathBuf> = OnceLock::new();

/// First thing in the executable's `main`. When the command line asks for an elevated load, does it and returns its
/// exit code; otherwise makes this executable the one a denied `load` starts elevated, and returns `None`.
/// `publishers`: the signers a DLL may carry in that load; the request never chooses them.
pub fn serve_elevated(publishers: &[&str]) -> Option<i32> {
    let mut args = env::args_os().skip(1);
    let first = args.next();
    if first.as_deref() == Some(OsStr::new(LIST)) {
        return Some(list_processes());
    }
    if first.as_deref() == Some(OsStr::new(ALLOC)) {
        return Some(allocate_process_memory(args.next().as_deref().and_then(Request::decode)));
    }
    if first.as_deref() == Some(OsStr::new(START)) {
        return Some(start_at(args.next().as_deref().and_then(Request::decode), publishers));
    }
    if first.as_deref() != Some(OsStr::new(FLAG)) {
        if let Ok(exe) = env::current_exe() {
            let _ = HOST.set(exe);
        }
        return None;
    }
    let code = match args.next().as_deref().and_then(Request::decode) {
        Some(request) => request.load(publishers),
        _ => REFUSED,
    };
    Some(code as i32)
}

fn list_processes() -> i32 {
    let processes = match process::list() {
        Ok(processes) => processes,
        Err(_) => return 1,
    };
    let mut out = io::stdout().lock();
    for process in processes {
        let path = process.path.as_os_str().encode_wide().flat_map(u16::to_le_bytes).map(|byte| format!("{byte:02x}")).collect::<String>();
        if writeln!(out, "{}.{}.{}", process.pid, process.created, path).is_err() {
            return 1;
        }
    }
    0
}

fn allocate_process_memory(request: Option<Request>) -> i32 {
    let Some(request) = request else {
        debug(&anyhow!("the allocation request was refused"));
        return REFUSED as i32;
    };
    let Ok(len) = request.export.as_deref().unwrap_or_default().parse() else {
        debug(&anyhow!("the allocation request has no length"));
        return REFUSED as i32;
    };
    match inject::allocate(&request.target, len) {
        Ok(ptr) => {
            let mut out = io::stdout().lock();
            if writeln!(out, "{ptr}").is_err() {
                return 1;
            }
            0
        }
        Err(error) => {
            debug(&error);
            helper_status(&error, None)
        }
    }
}

fn start_at(request: Option<Request>, publishers: &[&str]) -> i32 {
    let Some(request) = request else {
        debug(&anyhow!("the start request was refused"));
        return REFUSED as i32;
    };
    let text = String::from_utf8_lossy(&request.arg);
    let Some((path, arg)) = text.split_once('.') else {
        debug(&anyhow!("the start request has no pointers"));
        return REFUSED as i32;
    };
    let (Ok(path), Ok(arg)) = (path.parse(), arg.parse()) else {
        debug(&anyhow!("the start request has invalid pointers"));
        return REFUSED as i32;
    };
    let Some(export) = request.export.as_deref() else {
        debug(&anyhow!("the start request has no export"));
        return REFUSED as i32;
    };
    let Ok(image) = Image::open(&request.image, publishers) else {
        debug(&anyhow!("the start request has an untrusted image"));
        return REFUSED as i32;
    };
    if let Err(error) = inject::prepare_trust(&request.target) {
        debug(&error);
        return helper_status(&error, Some(image.x64()));
    }
    match inject::load_at(&request.target, &image, export, path, arg) {
        Ok(()) => 0,
        Err(error) => {
            debug(&error);
            helper_status(&error, Some(image.x64()))
        }
    }
}

fn helper_status(error: &anyhow::Error, needs_x64: Option<bool>) -> i32 {
    if inject::marked(error, FailureKind::Protected) {
        DENIED as i32
    } else if needs_x64.is_some_and(|needs_x64| inject::marked(error, FailureKind::Architecture { needs_x64 })) {
        ARCHITECTURE as i32
    } else {
        FAILED as i32
    }
}

fn debug(error: &anyhow::Error) {
    if env::var_os("IMPULSE_AGENT_DEBUG").is_some() {
        let _ = io::stderr().write_all(format!("{error:?}\n").as_bytes());
    }
}

/// A host executable serves elevated loads and this process is not elevated yet.
pub(crate) fn can_elevate() -> bool {
    HOST.get().is_some() && !elevated()
}

/// Loads through an elevated copy of the host executable, after the user accepts UAC's prompt: `export` started with
/// its argument, or none (a map).
pub(crate) fn load(target: &Process, image: &Image, export: Option<(&str, &[u8])>) -> Result<()> {
    let Some(exe) = HOST.get() else { bail!("no executable serves elevated loads") };
    let (export, arg) = export.map_or((None, Vec::new()), |(export, arg)| (Some(export.to_owned()), arg.to_vec()));
    let request = Request { target: target.clone(), image: image.path().to_owned(), export, arg };
    let pid = target.pid;
    match run(exe, &format!("{FLAG} {}", request.encode()), image)? {
        LOADED => Ok(()),
        DENIED => Err(anyhow!("process {pid} denies the load even as administrator").context(Failure::new(FailureKind::Protected))),
        ARCHITECTURE => Err(anyhow!("process {pid} and {} differ in architecture", image.path().display())
            .context(Failure::new(FailureKind::Architecture { needs_x64: image.x64() }))),
        REFUSED => bail!("the elevated load refused its request"),
        code => {
            // Its loader may still open the file after the copy exits.
            image.keep_locked();
            bail!("the elevated load failed with exit code {code}")
        }
    }
}

/// Starts `exe` elevated and waits for its exit code. Declining UAC's prompt is `Elevation`.
fn run(exe: &Path, parameters: &str, image: &Image) -> Result<u32> {
    let (verb, file, parameters) = (wide(OsStr::new("runas")), wide(exe.as_os_str()), wide(OsStr::new(parameters)));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        lpParameters: parameters.as_ptr(),
        nShow: SW_HIDE,
        ..Default::default()
    };
    // SAFETY: the strings are NUL-terminated and outlive the call; `info` carries its own size.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let error = io::Error::last_os_error();
        let declined = error.raw_os_error() == Some(ERROR_CANCELLED as i32);
        let error = anyhow!("cannot start the elevated load: {error}");
        return Err(if declined { error.context(Failure::new(FailureKind::Elevation)) } else { error });
    }
    ensure!(!info.hProcess.is_null(), "the elevated load has no process");
    let process = Handle(info.hProcess);
    // SAFETY: a live process handle.
    if unsafe { WaitForSingleObject(process.0, WITHIN_MS) } != WAIT_OBJECT_0 {
        image.keep_locked();
        bail!("the elevated load did not finish in time");
    }
    let mut code = 0;
    // SAFETY: a live process handle; `code` outlives the call.
    ensure!(unsafe { GetExitCodeProcess(process.0, &mut code) } != 0, "no exit code: {}", io::Error::last_os_error());
    Ok(code)
}

/// This process runs as administrator: it loads into a game run as administrator itself.
pub fn elevated() -> bool {
    let mut token = ptr::null_mut();
    // SAFETY: the pseudo handle of this process needs no closing; the token is closed by its guard.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return false;
    }
    let token = Handle(token);
    let (mut elevation, mut size) = (TOKEN_ELEVATION::default(), 0);
    let wanted = mem::size_of::<TOKEN_ELEVATION>() as u32;
    // SAFETY: `elevation` is `wanted` bytes; both outputs outlive the call.
    let read = unsafe { GetTokenInformation(token.0, TokenElevation, (&raw mut elevation).cast(), wanted, &mut size) } != 0;
    read && elevation.TokenIsElevated != 0
}

impl Request {
    fn load(self, publishers: &[&str]) -> u32 {
        let Ok(image) = Image::open(&self.image, publishers) else { return REFUSED };
        let loaded = match &self.export {
            Some(export) => inject::load(&self.target, &image, export, &self.arg),
            None => inject::map(&self.target, &image),
        };
        if let Err(error) = &loaded {
            debug(error);
        }
        match loaded {
            Ok(()) => LOADED,
            Err(e) if inject::marked(&e, FailureKind::Protected) => DENIED,
            Err(e) if inject::marked(&e, FailureKind::Architecture { needs_x64: image.x64() }) => ARCHITECTURE,
            Err(_) => FAILED,
        }
    }
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use model::Process;

    use super::*;

    fn request() -> Request {
        Request {
            target: Process { pid: 19860, path: r"D:\Games\Resident Evil Requiem\re9.exe".into(), created: 134_000_000_000_000_000 },
            image: r"C:\Users\Игрок\AppData\Local\Some App 1.2\service.dll".into(),
            export: Some("StartService".into()),
            arg: br#"{"port":5000}"#.iter().copied().chain([0]).collect(),
        }
    }

    #[test]
    fn a_request_crosses_the_command_line_whole() {
        let encoded = request().encode();
        assert!(encoded.bytes().all(|byte| byte.is_ascii_hexdigit() || byte == b'.'), "{encoded}");
        assert_eq!(Request::decode(OsStr::new(&encoded)), Some(request()));
        let map = Request { export: None, arg: Vec::new(), ..request() };
        assert_eq!(Request::decode(OsStr::new(&map.encode())), Some(map), "a map starts no export");
    }
}
