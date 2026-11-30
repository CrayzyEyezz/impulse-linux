use std::{
    env,
    ffi::{OsStr, OsString},
    fs, io,
    os::{
        raw::{c_int, c_ulong, c_void},
        unix::{ffi::OsStrExt, fs::PermissionsExt},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[repr(C)]
struct IoVec {
    base: *const c_void,
    len: usize,
}

unsafe extern "C" {
    fn process_vm_writev(
        pid: c_int,
        local: *const IoVec,
        local_count: usize,
        remote: *const IoVec,
        remote_count: usize,
        flags: c_ulong,
    ) -> isize;
}

use anyhow::{Context, Result, anyhow, ensure};
use model::{Failure, FailureKind, Process};

use crate::request::Request;

const EPOCH_OFFSET: u64 = 11_644_473_600 * 10_000_000;
const LIST: &str = "--agent-list";
const ALLOC: &str = "--agent-alloc";
const START: &str = "--agent-start";
const DEBUG: &str = "IMPULSE_AGENT_WINE_DEBUG";
const WINE_ENV: &[&str] = &[
    "WINEPREFIX",
    "WINEDEBUG",
    "WINELOADER",
    "WINEDLLPATH",
    "WINEESYNC",
    "WINEFSYNC",
    "WINE_LARGE_ADDRESS_AWARE",
    "WINE_GST_REGISTRY_DIR",
    "WINEDLLOVERRIDES",
    "LD_LIBRARY_PATH",
];

pub fn prefix(pid: u32) -> Option<PathBuf> {
    let bytes = fs::read(format!("/proc/{pid}/environ")).ok()?;
    bytes.split(|byte| *byte == 0).find_map(|entry| {
        let at = entry.iter().position(|byte| *byte == b'=')?;
        let (name, value) = entry.split_at(at);
        (name == b"WINEPREFIX").then(|| PathBuf::from(OsStr::from_bytes(&value[1..])))
    })
}

pub fn environment(pid: u32) -> Vec<(OsString, OsString)> {
    from_environ(&fs::read(format!("/proc/{pid}/environ")).unwrap_or_default())
}

fn from_environ(bytes: &[u8]) -> Vec<(OsString, OsString)> {
    bytes
        .split(|byte| *byte == 0)
        .filter_map(|entry| {
            let at = entry.iter().position(|byte| *byte == b'=')?;
            let (name, value) = entry.split_at(at);
            WINE_ENV
                .iter()
                .any(|wanted| name == wanted.as_bytes())
                .then(|| (OsStr::from_bytes(name).to_os_string(), OsStr::from_bytes(&value[1..]).to_os_string()))
        })
        .collect()
}

pub fn wine(pid: u32) -> Result<PathBuf> {
    let loader = fs::read_link(format!("/proc/{pid}/exe")).context("cannot read the game's Wine loader")?;
    let folder = loader.parent().context("the Wine loader has no folder")?;
    let wine64 = folder.join("wine64");
    if wine64.is_file() {
        return Ok(wine64);
    }
    let wine = folder.join("wine");
    ensure!(wine.is_file(), "no Wine helper next to {}", loader.display());
    Ok(wine)
}

pub fn windows_path(path: &Path, prefix: Option<&Path>) -> PathBuf {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if let Some(prefix) = prefix
        && let Some((letter, rest)) = mounted(&canonical, prefix)
    {
        let text = rest.to_string_lossy().replace('/', "\\");
        return PathBuf::from(format!("{letter}:\\{text}"));
    }
    let text = canonical.to_string_lossy().trim_start_matches('/').replace('/', "\\");
    PathBuf::from(format!(r"Z:\{text}"))
}

fn mounted(path: &Path, prefix: &Path) -> Option<(char, PathBuf)> {
    let mut best: Option<(usize, char, PathBuf)> = None;
    if let Ok(entries) = fs::read_dir(prefix.join("dosdevices")) {
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().into_string().ok() else { continue };
            let mut letters = name.chars();
            let Some(letter) = letters.next() else { continue };
            if letters.as_str() != ":" {
                continue;
            }
            let letter = letter.to_ascii_lowercase();
            if !letter.is_ascii_lowercase() {
                continue;
            }
            let Some(root) = fs::canonicalize(entry.path()).ok() else { continue };
            let Ok(rest) = path.strip_prefix(&root) else { continue };
            let len = root.components().count();
            if best.as_ref().is_none_or(|(best_len, _, _)| len > *best_len) {
                best = Some((len, letter, rest.to_path_buf()));
            }
        }
    }
    if best.is_none()
        && let Some(root) = fs::canonicalize(prefix.join("drive_c")).ok()
        && let Ok(rest) = path.strip_prefix(&root)
    {
        return Some(('c', rest.to_path_buf()));
    }
    best.map(|(_, letter, rest)| (letter, rest))
}

pub(crate) fn system_shim(arg: &str) -> bool {
    plain_windows(arg).eq_ignore_ascii_case(r"c:\windows\system32\steam.exe")
}

pub(crate) fn windows_system(arg: &str) -> bool {
    plain_windows(arg).to_ascii_lowercase().starts_with(r"c:\windows\")
}

pub(crate) fn same_windows_path(left: &str, right: &str) -> bool {
    plain_windows(left).eq_ignore_ascii_case(&plain_windows(right))
}

pub(crate) fn linux_file(arg: &str, prefix: Option<&Path>, cwd: Option<&Path>) -> Option<PathBuf> {
    let plain = plain_windows(arg);
    if let Some((drive, rest)) = split_drive(&plain) {
        let rest = rest.replace('\\', "/");
        let path = if drive == 'z' { PathBuf::from("/").join(rest) } else { drive_root(prefix?, drive)?.join(rest) };
        return Some(path);
    }
    let slash = arg.replace('\\', "/");
    if slash.starts_with('/') && !slash.starts_with("//") {
        return Some(PathBuf::from(slash));
    }
    cwd.map(|dir| dir.join(plain.replace('\\', "/")))
}

fn drive_root(prefix: &Path, letter: char) -> Option<PathBuf> {
    let link = prefix.join("dosdevices").join(format!("{letter}:"));
    fs::canonicalize(&link).ok().or_else(|| (letter == 'c').then(|| prefix.join("drive_c")).and_then(|path| fs::canonicalize(path).ok()))
}

fn split_drive(text: &str) -> Option<(char, &str)> {
    let bytes = text.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/') {
        Some((bytes[0].to_ascii_lowercase() as char, &text[3..]))
    } else {
        None
    }
}

fn plain_windows(text: &str) -> String {
    let slash = text.replace('/', "\\");
    let lower = slash.to_ascii_lowercase();
    for prefix in [r"\\?\", r"\\.\"] {
        if lower.starts_with(prefix) {
            return slash[prefix.len()..].to_string();
        }
    }
    slash
}

pub fn guest(target: &Process) -> Result<Process> {
    let prefix = prefix(target.pid).context("the game has no Wine prefix")?;
    windows_process(target, &prefix)
}

pub fn windows_process(target: &Process, prefix: &Path) -> Result<Process> {
    let path = windows_path(&target.path, Some(prefix));
    let created = target.created.saturating_add(EPOCH_OFFSET);
    let mut command = helper_command(target.pid, prefix)?;
    command.arg(LIST);
    let output = command.output().context("cannot list the Wine processes")?;
    ensure!(output.status.success(), "the Windows helper exited with {}", output.status.code().unwrap_or(1));
    let listed = from_list(&output.stdout);
    let found = listed
        .iter()
        .filter(|process| same_windows_path(&process.path.to_string_lossy(), &path.to_string_lossy()))
        .min_by_key(|process| process.created.abs_diff(created))
        .cloned();
    found.with_context(|| {
        let paths = listed.iter().map(|process| process.path.display().to_string()).collect::<Vec<_>>().join(", ");
        format!("no Windows process id for {} (expected {}, Wine lists {paths})", target.path.display(), path.display())
    })
}

fn unix_process(target: &Process) -> Result<u32> {
    let mut found = None;
    for entry in fs::read_dir("/proc").context("cannot read /proc")? {
        let entry = entry?;
        let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse::<u32>().ok()) else { continue };
        let args = fs::read(entry.path().join("cmdline")).unwrap_or_default();
        match command_match(&args, &target.path) {
            2 => return Ok(pid),
            1 if found.is_none() => found = Some(pid),
            _ => {}
        }
    }
    found.with_context(|| format!("no Linux process for {}", target.path.display()))
}

fn command_match(args: &[u8], want: &Path) -> u8 {
    let mut found = 0;
    for (index, arg) in String::from_utf8_lossy(args).split('\0').filter(|arg| !arg.is_empty()).enumerate() {
        if same_windows_path(arg, &want.to_string_lossy()) {
            if index == 0 {
                return 2;
            }
            found = 1;
        }
    }
    found
}

fn helper_command(pid: u32, prefix: &Path) -> Result<Command> {
    let mut command = Command::new(wine(pid)?);
    for name in WINE_ENV {
        command.env_remove(name);
    }
    let debug = env::var_os(DEBUG).unwrap_or_else(|| OsString::from("-all"));
    command.envs(environment(pid)).env("WINEPREFIX", prefix).env("WINEDEBUG", debug).arg(helper()?).stdin(Stdio::null());
    Ok(command)
}

fn from_list(bytes: &[u8]) -> Vec<Process> {
    String::from_utf8_lossy(bytes)
        .lines()
        .filter_map(|line| {
            let (pid, rest) = line.split_once('.')?;
            let (created, hex) = rest.split_once('.')?;
            let path = PathBuf::from(decode_utf16(hex));
            let (pid, created) = (pid.parse().ok()?, created.parse().ok()?);
            (!path.as_os_str().is_empty()).then_some(Process { pid, path, created })
        })
        .collect()
}

fn decode_utf16(hex: &str) -> String {
    let (chunks, _) = hex.as_bytes().as_chunks::<4>();
    let units = chunks.iter().filter_map(|chunk| {
        let low = u8::from_str_radix(std::str::from_utf8(&chunk[..2]).ok()?, 16).ok()?;
        let high = u8::from_str_radix(std::str::from_utf8(&chunk[2..]).ok()?, 16).ok()?;
        Some(u16::from_le_bytes([low, high]))
    });
    char::decode_utf16(units).map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
}

pub fn helper() -> Result<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path) = env::var_os("IMPULSE_AGENT_HELPER") {
        candidates.push(PathBuf::from(path));
    }
    if let Ok(exe) = env::current_exe() {
        candidates.push(exe.with_file_name("agent-helper.exe"));
        candidates.push(exe.with_file_name("Impulse.exe"));
        if let Some(root) = exe.ancestors().find(|dir| dir.join("x86_64-pc-windows-gnu").is_dir()) {
            candidates.push(root.join("x86_64-pc-windows-gnu/debug/agent-helper.exe"));
            candidates.push(root.join("x86_64-pc-windows-gnu/release/agent-helper.exe"));
            candidates.push(root.join("x86_64-pc-windows-gnu/debug/Impulse.exe"));
            candidates.push(root.join("x86_64-pc-windows-gnu/release/Impulse.exe"));
        }
    }
    let path =
        candidates.into_iter().find(|path| path.is_file()).context("no Windows helper found; set IMPULSE_AGENT_HELPER to Impulse.exe")?;
    // Wine cannot execute a file that lives inside the AppImage mount.
    outside_app_image(path)
}

fn outside_app_image(path: PathBuf) -> Result<PathBuf> {
    let Some(appdir) = env::var_os("APPDIR").filter(|value| !value.is_empty()) else {
        return Ok(path);
    };
    if !path.starts_with(Path::new(&appdir)) {
        return Ok(path);
    }
    let name = path.file_name().context("the Windows helper has no name")?;
    let root = env::var_os("XDG_CACHE_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
        .context("no cache directory for the Windows helper")?;
    let dest = root.join("impulse").join(name);
    if same_helper(&path, &dest) {
        return Ok(dest);
    }
    let folder = dest.parent().context("the Windows helper cache has no folder")?;
    fs::create_dir_all(folder)?;
    let temporary = dest.with_extension("part");
    fs::copy(&path, &temporary).with_context(|| format!("cannot copy the Windows helper to {}", dest.display()))?;
    fs::set_permissions(&temporary, fs::Permissions::from_mode(0o755))?;
    fs::rename(&temporary, &dest)?;
    Ok(dest)
}

fn same_helper(source: &Path, cached: &Path) -> bool {
    let Ok(source) = fs::metadata(source) else { return false };
    let Ok(cached) = fs::metadata(cached) else { return false };
    let (Ok(source_time), Ok(cached_time)) = (source.modified(), cached.modified()) else { return false };
    cached.len() == source.len() && cached_time >= source_time
}

pub fn load(target: &Process, image: &Path, export: Option<&str>, arg: &[u8]) -> Result<()> {
    let prefix = prefix(target.pid).context("the game has no Wine prefix").context(Failure::new(FailureKind::SetupNeeded))?;
    let windows = windows_process(target, &prefix)?;
    let image = windows_path(image, Some(&prefix));
    let wide: Vec<u8> = image.to_string_lossy().encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    let mut layout = wide;
    let argument = layout.len();
    layout.extend_from_slice(arg);
    let base = allocate(target.pid, &windows, &prefix, layout.len())?;
    write_memory(unix_process(&windows)?, base, &layout)?;
    start(target.pid, &windows, &prefix, &image, export, base, base + argument)
}

fn allocate(host: u32, target: &Process, prefix: &Path, len: usize) -> Result<usize> {
    let request = Request { target: target.clone(), image: PathBuf::new(), export: Some(len.to_string()), arg: Vec::new() };
    let mut command = helper_command(host, prefix)?;
    command.arg(ALLOC).arg(request.encode()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let output = command.output().context("cannot allocate in the Wine process")?;
    if !output.status.success() {
        return Err(helper_failure(&output));
    }
    String::from_utf8_lossy(&output.stdout).trim().parse().context("no address from the Windows helper")
}

fn start(host: u32, target: &Process, prefix: &Path, image: &Path, export: Option<&str>, path: usize, arg: usize) -> Result<()> {
    let request = Request {
        target: target.clone(),
        image: image.to_path_buf(),
        export: export.map(str::to_owned),
        arg: format!("{path}.{arg}").into_bytes(),
    };
    let mut command = helper_command(host, prefix)?;
    command.arg(START).arg(request.encode()).stdout(Stdio::null()).stderr(Stdio::piped());
    let output = command.output().context("cannot start the Windows helper")?;
    if output.status.success() {
        return Ok(());
    }
    Err(helper_failure(&output))
}

fn helper_failure(output: &std::process::Output) -> anyhow::Error {
    let error = helper_error(output);
    error.context(Failure::new(failure_kind(output.status.code().unwrap_or(1))))
}

fn failure_kind(code: i32) -> FailureKind {
    match code {
        2 => FailureKind::Protected,
        3 => FailureKind::Architecture { needs_x64: true },
        4 => FailureKind::Refused,
        _ => FailureKind::LoadFailed,
    }
}

fn helper_error(output: &std::process::Output) -> anyhow::Error {
    let code = output.status.code().unwrap_or(1);
    let stderr = String::from_utf8_lossy(&output.stderr);
    anyhow!("the Windows helper exited with {code}: {}", stderr.trim())
}

fn write_memory(pid: u32, address: usize, data: &[u8]) -> Result<()> {
    let mut done = 0;
    while done < data.len() {
        let chunk = &data[done..];
        let local = IoVec { base: chunk.as_ptr().cast(), len: chunk.len() };
        let remote = IoVec { base: (address + done) as *const c_void, len: chunk.len() };
        // SAFETY: `local` describes `chunk` and `remote` a span of the same length in `pid`.
        let written = unsafe { process_vm_writev(pid as c_int, &local, 1, &remote, 1, 0) };
        ensure!(written > 0, "cannot write to process {pid}: {}", io::Error::last_os_error());
        done += written as usize;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wine_environment_keeps_only_runtime_variables() {
        let bytes = b"WINEPREFIX=/p\0WINESERVERSOCKET=37\0LD_LIBRARY_PATH=/l\0PATH=/bin\0WINEDEBUG=+all\0";
        let found = from_environ(bytes);
        let found = found.iter().map(|(name, value)| (name.to_str().unwrap(), value.to_str().unwrap())).collect::<Vec<_>>();
        assert_eq!(found, [("WINEPREFIX", "/p"), ("LD_LIBRARY_PATH", "/l"), ("WINEDEBUG", "+all")]);
    }

    #[test]
    fn wine_process_list_keeps_windows_ids_and_paths() {
        let path = r"C:\g\game.exe";
        let hex: String = path.encode_utf16().flat_map(u16::to_le_bytes).map(|byte| format!("{byte:02x}")).collect();
        let bytes = format!("7.134403291800000000.{hex}\n8.1.zzzz\n").into_bytes();
        let found = from_list(&bytes);
        assert_eq!(found, [Process { pid: 7, path: path.into(), created: 134403291800000000 }]);
    }

    #[test]
    fn a_library_drive_is_the_windows_path() {
        let root = std::env::temp_dir().join(format!("impulse-proton-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let steam = root.join("steamapps");
        let game = steam.join("common/Game/game.exe");
        fs::create_dir_all(game.parent().unwrap()).unwrap();
        fs::write(&game, b"MZ").unwrap();
        let prefix = root.join("pfx");
        fs::create_dir_all(prefix.join("dosdevices")).unwrap();
        std::os::unix::fs::symlink(&steam, prefix.join("dosdevices/s:")).unwrap();
        std::os::unix::fs::symlink("/", prefix.join("dosdevices/z:")).unwrap();
        let windows = windows_path(&game, Some(&prefix));
        assert!(same_windows_path(&windows.to_string_lossy(), r"s:\common\Game\game.exe"));
        let back = linux_file(r"S:\common\Game\game.exe", Some(&prefix), None).unwrap();
        assert_eq!(fs::canonicalize(&back).unwrap(), fs::canonicalize(&game).unwrap());
        let device = linux_file(r"\\?\S:\common\Game\game.exe", Some(&prefix), None).unwrap();
        assert_eq!(fs::canonicalize(&device).unwrap(), fs::canonicalize(&game).unwrap());
        assert!(same_windows_path(r"S:/common/Game/game.exe", r"\\?\s:\common\Game\game.exe"));
        assert!(system_shim(r"\\?\C:\Windows\System32\steam.exe"));
        assert!(windows_system(r"C:/Windows/system32/notepad.exe"));
        assert_eq!(command_match(b"S:\\common\\Game\\game.exe\0-windowed\0", &windows), 2);
        assert_eq!(command_match(b"c:\\windows\\system32\\steam.exe\0/var/mnt/game.exe\0", &windows), 0);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn helper_exits_keep_their_failure() {
        assert_eq!(failure_kind(2), FailureKind::Protected);
        assert_eq!(failure_kind(3), FailureKind::Architecture { needs_x64: true });
        assert_eq!(failure_kind(4), FailureKind::Refused);
        assert_eq!(failure_kind(1), FailureKind::LoadFailed);
    }

    #[test]
    fn a_cached_helper_is_reused_when_it_matches() {
        let root = std::env::temp_dir().join(format!("impulse-helper-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let source = root.join("agent-helper.exe");
        let cached = root.join("cached.exe");
        fs::write(&source, b"helper").unwrap();
        assert!(!same_helper(&source, &cached));
        fs::copy(&source, &cached).unwrap();
        assert!(same_helper(&source, &cached));
        fs::write(&source, b"helper!").unwrap();
        assert!(!same_helper(&source, &cached));
        let _ = fs::remove_dir_all(root);
    }
}
