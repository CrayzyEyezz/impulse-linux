//! The game's process on Linux: discovery from `/proc`, with injection left to a helper in the Proton prefix.

use std::{
    fs,
    future::Future,
    io::Read,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Waker},
    time::{Duration, Instant, UNIX_EPOCH},
};

use anyhow::{Context as _, Result, anyhow, ensure};
use model::{Failure, FailureKind, Pick, Process, Rule};

use crate::proton;

const TICKS_PER_SECOND: u64 = 100;
const POLL: Duration = Duration::from_secs(1);

fn unsupported<T>(what: &str) -> Result<T> {
    Err(anyhow!("{what} needs the Proton prefix helper and is unavailable on Linux")).context(Failure::new(FailureKind::Unsupported))
}

pub fn elevated() -> bool {
    let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
    let uid = status.lines().find_map(|line| line.strip_prefix("Uid:")).and_then(|line| line.split_whitespace().next());
    uid == Some("0")
}

pub fn serve_elevated(_publishers: &[&str]) -> Option<i32> {
    None
}

pub fn signaled(_name: &str, _within: Duration) -> Result<bool> {
    unsupported("named events")
}

struct Shared {
    done: Option<Process>,
    waker: Option<Waker>,
}

/// Resolves with the first of its processes to exit; dropping it stops the watcher.
pub struct Exit {
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
}

pub fn exit(targets: &[Process]) -> Result<Exit> {
    if targets.is_empty() {
        return Err(anyhow!("no process to watch")).context(Failure::new(FailureKind::Internal));
    }
    let watched = targets.to_vec();
    let shared = Arc::new(Mutex::new(Shared { done: None, waker: None }));
    let stop = Arc::new(AtomicBool::new(false));
    let (watched, watcher, watching) = (watched, shared.clone(), stop.clone());
    std::thread::spawn(move || {
        while !watching.load(Ordering::Relaxed) {
            if let Some(gone) = watched.iter().find(|target| gone(target)) {
                let mut state = watcher.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                state.done = Some(gone.clone());
                if let Some(waker) = state.waker.take() {
                    waker.wake();
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    Ok(Exit { shared, stop })
}

impl Future for Exit {
    type Output = Process;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Process> {
        let mut state = self.shared.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(gone) = state.done.clone() {
            return Poll::Ready(gone);
        }
        state.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

impl Drop for Exit {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn gone(target: &Process) -> bool {
    of(target.pid).is_none_or(|now| now.created != target.created)
}

/// A DLL that may enter a game. Signing is checked on Windows; Linux loads go through a prefix helper.
pub struct Image {
    path: PathBuf,
    x64: bool,
}

/// A program that runs on its own, never in a game.
pub struct Program {
    path: PathBuf,
}

impl Image {
    pub fn open(path: &Path, _publishers: &[&str]) -> Result<Self> {
        let header = pe::header(path).with_context(|| format!("cannot read the PE image {}", path.display()))?;
        Ok(Self { path: path.to_owned(), x64: header.machine == pe::X64 })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn x64(&self) -> bool {
        self.x64
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn unchecked(path: &str) -> Self {
        Self { path: path.into(), x64: true }
    }
}

impl Program {
    pub fn open(path: &Path, _publishers: &[&str]) -> Result<Self> {
        ensure!(pe::header(path).is_some(), "not a PE program: {}", path.display());
        Ok(Self { path: path.to_owned() })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

pub fn signed(path: &Path, _publishers: &[&str]) -> Result<()> {
    ensure!(path.is_file(), "{} is not a file", path.display());
    Ok(())
}

pub fn guest(target: &Process) -> Result<Process> {
    proton::guest(target)
}

pub fn load(target: &Process, image: &Image, export: &str, arg: &[u8]) -> Result<()> {
    proton::load(target, image.path(), Some(export), arg)
}

pub fn map(target: &Process, image: &Image) -> Result<()> {
    proton::load(target, image.path(), None, &[])
}

pub fn idle(_target: &Process, _within: Duration) -> Result<bool> {
    Ok(false)
}

pub fn suspend(_target: &Process) -> Result<()> {
    unsupported("process suspension")
}

pub fn resume(_target: &Process) -> Result<()> {
    unsupported("process resumption")
}

/// The matching process, waited for while it is younger than the rule's minimum age.
pub async fn settled(rule: &Rule) -> Result<Option<Process>> {
    let deadline = Instant::now() + rule.target.minimum_age;
    loop {
        if let Some(found) = poll(rule)? {
            if old_enough(rule, &found) || Instant::now() >= deadline {
                return Ok(Some(found));
            }
        } else if Instant::now() >= deadline {
            return Ok(None);
        }
        blocking::unblock(|| std::thread::sleep(POLL)).await;
    }
}

/// Polls once a second until the matching process is old enough, or `within` passes.
pub async fn wait(rule: &Rule, within: Duration) -> Result<Option<Process>> {
    let deadline = Instant::now() + within;
    loop {
        if let Some(found) = poll(rule)?.filter(|found| old_enough(rule, found)) {
            return Ok(Some(found));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        blocking::unblock(|| std::thread::sleep(POLL)).await;
    }
}

pub fn of(pid: u32) -> Option<Process> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let fields = stat.rsplit_once(')')?.1.split_whitespace().collect::<Vec<_>>();
    let started = fields.get(19)?.parse::<u64>().ok()?;
    let created = btime().saturating_mul(10_000_000).saturating_add(started.saturating_mul(10_000_000) / TICKS_PER_SECOND);
    let args = command_args(pid).unwrap_or_default();
    let loader = fs::read_link(format!("/proc/{pid}/exe")).ok();
    let under_wine = loader.as_deref().and_then(Path::file_name).is_some_and(|name| name.to_string_lossy().contains("wine"));
    let path = game_path(pid, &args, under_wine).or(loader)?;
    Some(Process { pid, path, created })
}

pub fn x64(target: &Process) -> Result<bool> {
    if target.path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe") || ext.eq_ignore_ascii_case("dll"))
        && let Some(header) = pe::header(&target.path)
    {
        return Ok(header.machine == pe::X64);
    }
    let mut elf = [0u8; 5];
    let bits = fs::File::open(&target.path)
        .ok()
        .and_then(|mut file| file.read_exact(&mut elf).ok().map(|()| elf[4]))
        .context("cannot read the process image")
        .context(Failure::new(FailureKind::Internal))?;
    Ok(bits == 2)
}

fn poll(rule: &Rule) -> Result<Option<Process>> {
    let mut found = Vec::new();
    for entry in fs::read_dir("/proc").context("cannot read /proc")? {
        let entry = entry?;
        let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse::<u32>().ok()) else {
            continue;
        };
        let Some(process) = of(pid) else {
            continue;
        };
        if !rule.matches(&process.path) {
            continue;
        }
        if rule.target.arguments.is_some() && !rule.target.takes(&command_line(pid).unwrap_or_default()) {
            continue;
        }
        found.push((process, resident(pid).unwrap_or(0)));
    }
    Ok(rank(found, rule.target.pick))
}

fn rank(found: Vec<(Process, u64)>, pick: Pick) -> Option<Process> {
    match pick {
        Pick::Biggest => found.into_iter().max_by_key(|(_, resident)| *resident).map(|(process, _)| process),
        Pick::Oldest => found.into_iter().min_by_key(|(process, _)| process.created).map(|(process, _)| process),
        Pick::Newest => found.into_iter().max_by_key(|(process, _)| process.created).map(|(process, _)| process),
    }
}

fn old_enough(rule: &Rule, process: &Process) -> bool {
    let elapsed = std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let ticks = elapsed.as_secs().saturating_mul(10_000_000).saturating_add(u64::from(elapsed.subsec_nanos()) / 100);
    ticks.saturating_sub(process.created) >= ticks_of(rule.target.minimum_age)
}

fn ticks_of(duration: Duration) -> u64 {
    duration.as_secs().saturating_mul(10_000_000).saturating_add(u64::from(duration.subsec_nanos()) / 100)
}

fn btime() -> u64 {
    static BTIME: OnceLock<u64> = OnceLock::new();
    *BTIME.get_or_init(|| {
        fs::read_to_string("/proc/stat")
            .ok()
            .and_then(|stat| stat.lines().find_map(|line| line.strip_prefix("btime ")).and_then(|value| value.parse().ok()))
            .unwrap_or(0)
    })
}

fn command_args(pid: u32) -> Option<Vec<String>> {
    let bytes = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    Some(bytes.split(|byte| *byte == 0).filter(|arg| !arg.is_empty()).map(|arg| String::from_utf8_lossy(arg).into_owned()).collect())
}

fn command_line(pid: u32) -> Option<String> {
    command_args(pid).map(|args| args.join(" "))
}

/// Wine is the Linux executable; the Windows game is the `.exe` argument, often a drive path.
fn game_path(pid: u32, args: &[String], under_wine: bool) -> Option<PathBuf> {
    let cwd = fs::read_link(format!("/proc/{pid}/cwd")).ok();
    game_from(args, under_wine, proton::prefix(pid).as_deref(), cwd.as_deref())
}

fn game_from(args: &[String], under_wine: bool, prefix: Option<&Path>, cwd: Option<&Path>) -> Option<PathBuf> {
    if !under_wine {
        return None;
    }
    let exes = args.iter().filter(|arg| arg.to_ascii_lowercase().ends_with(".exe"));
    let mut exes = exes.peekable();
    if exes.peek().is_some_and(|arg| proton::system_shim(arg)) {
        return None;
    }
    for arg in exes {
        if proton::windows_system(arg) {
            continue;
        }
        let Some(path) = proton::linux_file(arg, prefix, cwd) else { continue };
        if path.exists() {
            return Some(fs::canonicalize(&path).unwrap_or(path));
        }
    }
    None
}

fn resident(pid: u32) -> Option<u64> {
    let statm = fs::read_to_string(format!("/proc/{pid}/statm")).ok()?;
    statm.split_whitespace().nth(1)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn ticks_are_hundreds_of_nanoseconds() {
        assert_eq!(ticks_of(Duration::from_secs(1)), 10_000_000);
        assert_eq!(ticks_of(Duration::from_millis(1)), 10_000);
    }

    #[test]
    fn ranks_prefer_the_chosen_process() {
        let process = |pid, created| (Process { pid, path: PathBuf::from("/game.exe"), created }, 0);
        let found = vec![process(1, 20), process(2, 10)];
        assert_eq!(rank(found.clone(), Pick::Oldest).unwrap().pid, 2);
        assert_eq!(rank(found.clone(), Pick::Newest).unwrap().pid, 1);
        let biggest = vec![(Process { pid: 3, ..found[0].0.clone() }, 100), found[1].clone()];
        assert_eq!(rank(biggest, Pick::Biggest).unwrap().pid, 3);
    }

    #[test]
    fn a_z_drive_argument_names_the_linux_game() {
        let dir = std::env::temp_dir().join(format!("impulse-agent-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let game = dir.join("game.exe");
        fs::write(&game, b"MZ").unwrap();
        let z_drive = format!("Z:{}{}", "\\", game.to_string_lossy().replace('/', "\\"));
        let args = ["/usr/bin/wine64".to_owned(), z_drive, "-windowed".to_owned()];
        assert_eq!(game_path(std::process::id(), &args, true).as_deref(), fs::canonicalize(&game).ok().as_deref());
        assert_eq!(game_path(std::process::id(), &args, false), None);
        let missing = ["/usr/bin/wine64".to_owned(), r"Z:\missing\game.exe".to_owned()];
        assert_eq!(game_path(std::process::id(), &missing, true), None);
        let shim = [r"c:\windows\system32\steam.exe".to_owned(), game.to_string_lossy().into_owned()];
        assert_eq!(game_from(&shim, true, None, None), None);
        fs::remove_dir_all(dir).unwrap();
    }
}
