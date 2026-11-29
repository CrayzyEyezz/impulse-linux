use std::{
    collections::HashMap,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use blocking::unblock;
use model::{Failure, FailureKind};
use sha2::{Digest, Sha256};
use url::Url;
use uuid::Uuid;

use super::{Session, Token, Transport, api, vault};

const AUTHORIZE: &str = "https://wand.com/oauth/authorize";
const REDIRECT: &str = "wemod://oauth";
const CALLBACK: &str = "oauth-callback";
const INSTALLATION: &str = "installation-id";
const WAIT: Duration = Duration::from_secs(300);

static PENDING: Mutex<Option<Pending>> = Mutex::new(None);
static GENERATION: AtomicU64 = AtomicU64::new(0);

struct Pending {
    state: String,
    verifier: String,
    callback: PathBuf,
}

pub(super) fn callback_path(data_dir: &Path) -> PathBuf {
    data_dir.join(CALLBACK)
}

pub(crate) fn take_callback(data_dir: &Path, mut args: impl Iterator<Item = String>) -> bool {
    let Some(url) = args.find(|arg| arg.to_ascii_lowercase().starts_with(REDIRECT)) else {
        return false;
    };
    if let Err(e) = vault::write(&callback_path(data_dir), url.as_bytes()) {
        log::warn!("Wand callback not saved: {e}");
    }
    true
}

pub(crate) fn register(data_dir: &Path) {
    let Some(exe) = env::current_exe().ok() else {
        log::warn!("Wand login handler not registered: no executable path");
        return;
    };
    let apps = data_dir.parent().unwrap_or(data_dir).join("applications");
    let file = apps.join("impulse-wemod.desktop");
    if let Err(e) = fs::create_dir_all(&apps).and_then(|()| {
        fs::write(
            &file,
            format!(
                "[Desktop Entry]\nType=Application\nName=Impulse Wand Login\nNoDisplay=true\nExec={} %u\nMimeType=x-scheme-handler/wemod;\n",
                desktop_exec(&exe)
            ),
        )
    }) {
        log::warn!("Wand login handler not written: {e}");
        return;
    }
    match Command::new("update-desktop-database").arg(&apps).status() {
        Ok(status) if status.success() => {}
        Ok(status) => log::warn!("Wand login handler database not updated: {status}"),
        Err(e) => log::warn!("Wand login handler database not updated: {e}"),
    }
    for program in ["xdg-mime", "gio"] {
        let args: &[&str] = if program == "xdg-mime" {
            &["default", "impulse-wemod.desktop", "x-scheme-handler/wemod"]
        } else {
            &["mime", "x-scheme-handler/wemod", "impulse-wemod.desktop"]
        };
        match Command::new(program).args(args).status() {
            Ok(status) if status.success() => {}
            Ok(status) => log::warn!("Wand login handler not set as default with {program}: {status}"),
            Err(e) => log::warn!("Wand login handler not set as default with {program}: {e}"),
        }
    }
}

pub(crate) fn restart(data_dir: &Path) {
    GENERATION.fetch_add(1, Ordering::SeqCst);
    *PENDING.lock().unwrap() = None;
    vault::remove(&callback_path(data_dir));
}

pub(super) async fn sign_in(t: &Transport, data_dir: &Path) -> Result<Session> {
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let dir = data_dir.to_owned();
    let installation = unblock(move || installation_id(&dir)).await.context("Wand installation")?;
    let mut verifier_bytes = [0u8; 32];
    verifier_bytes[..16].copy_from_slice(Uuid::new_v4().as_bytes());
    verifier_bytes[16..].copy_from_slice(Uuid::new_v4().as_bytes());
    let verifier = URL_SAFE_NO_PAD.encode(verifier_bytes);
    let state = URL_SAFE_NO_PAD.encode(Uuid::new_v4().as_bytes());
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let url = oauth_url(&challenge, &state, &installation)?;
    let callback = callback_path(data_dir);
    vault::remove(&callback);
    *PENDING.lock().unwrap() = Some(Pending { state, verifier, callback: callback.clone() });
    if let Err(e) = Command::new("xdg-open").arg(url.as_str()).spawn() {
        if GENERATION.load(Ordering::SeqCst) == generation {
            *PENDING.lock().unwrap() = None;
        }
        return Err(anyhow!("cannot open Wand sign-in: {e}")).context(Failure::new(FailureKind::Offline));
    }
    let raw = match unblock(move || wait(&callback, generation)).await {
        Some(raw) => raw,
        None => {
            if GENERATION.load(Ordering::SeqCst) == generation {
                *PENDING.lock().unwrap() = None;
            }
            return Err(anyhow!("Wand sign-in timed out")).context(Failure::new(FailureKind::SignedOut));
        }
    };
    let pending = PENDING.lock().unwrap().take().context("Wand sign-in expired")?;
    let code = callback_code(&raw, &pending.state)?;
    let form = [
        ("grant_type", "authorization_code"),
        ("code", code.as_str()),
        ("client_id", "infinity"),
        ("redirect_uri", REDIRECT),
        ("code_verifier", pending.verifier.as_str()),
    ];
    let token: Token = api::call(t, "POST", "/auth/token", None, Some(&form), 200).await?;
    vault::remove(&pending.callback);
    Ok(token.into())
}

fn desktop_exec(exe: &Path) -> String {
    let raw = exe.to_string_lossy();
    if raw.chars().any(|c| matches!(c, ' ' | '\t' | '\n' | '"')) {
        format!("\"{}\"", raw.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        raw.into_owned()
    }
}

fn installation_id(data_dir: &Path) -> Result<String> {
    let path = data_dir.join(INSTALLATION);
    if let Ok(raw) = fs::read_to_string(&path) {
        let id = raw.trim();
        if Uuid::parse_str(id).is_ok() {
            return Ok(id.to_owned());
        }
    }
    let id = Uuid::new_v4().to_string();
    vault::write(&path, id.as_bytes()).context("save Wand installation id")?;
    Ok(id)
}

fn oauth_url(challenge: &str, state: &str, installation: &str) -> Result<Url> {
    let mut url = Url::parse(AUTHORIZE).context("build Wand login URL")?;
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", "infinity")
        .append_pair("redirect_uri", REDIRECT)
        .append_pair("code_challenge", challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", state)
        .append_pair("provider", "google")
        .append_pair("installation_id", installation);
    Ok(url)
}

fn wait(path: &Path, generation: u64) -> Option<String> {
    let started = Instant::now();
    while started.elapsed() < WAIT && GENERATION.load(Ordering::SeqCst) == generation {
        if let Ok(raw) = fs::read_to_string(path) {
            return Some(raw);
        }
        thread::sleep(Duration::from_millis(250));
    }
    None
}

fn callback_code(raw: &str, state: &str) -> Result<String> {
    let url = Url::parse(raw).context("invalid Wand callback")?;
    if !url.as_str().to_ascii_lowercase().starts_with(REDIRECT) {
        bail!("unexpected Wand callback");
    }
    let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
    if let Some(error) = query.get("error") {
        return Err(anyhow!("Wand login failed: {error}")).context(Failure::new(FailureKind::SignedOut));
    }
    let code = query.get("code").filter(|code| !code.is_empty()).context("Wand login did not return a code")?;
    if query.get("state").is_none_or(|got| got != state) {
        return Err(anyhow!("Wand login state did not match")).context(Failure::new(FailureKind::SignedOut));
    }
    Ok(code.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oauth_url_uses_the_official_callback() {
        let url = oauth_url("challenge", "state", "installation").unwrap();
        let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(url.as_str().split('?').next(), Some(AUTHORIZE));
        assert_eq!(query.get("response_type").map(String::as_str), Some("code"));
        assert_eq!(query.get("client_id").map(String::as_str), Some("infinity"));
        assert_eq!(query.get("redirect_uri").map(String::as_str), Some(REDIRECT));
        assert_eq!(query.get("code_challenge_method").map(String::as_str), Some("S256"));
        assert_eq!(query.get("code_challenge").map(String::as_str), Some("challenge"));
        assert_eq!(query.get("state").map(String::as_str), Some("state"));
        assert_eq!(query.get("installation_id").map(String::as_str), Some("installation"));
        assert_eq!(query.get("provider").map(String::as_str), Some("google"));
    }

    #[test]
    fn callback_code_checks_the_state() {
        let callback = format!("{REDIRECT}?code=abc&state=state");
        assert_eq!(callback_code(&callback, "state").unwrap(), "abc");
        assert!(callback_code(&callback, "other").is_err());
        assert!(callback_code("https://example.com/?code=abc&state=state", "state").is_err());
        let failed = format!("{REDIRECT}?error=access_denied&state=state");
        assert!(callback_code(&failed, "state").is_err());
    }

    #[test]
    fn launch_callback_is_saved() {
        let dir = std::env::temp_dir().join(format!("impulse-oauth-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let callback = format!("{REDIRECT}?code=abc&state=state");
        let args = [callback.clone()].into_iter();
        assert!(take_callback(&dir, args));
        assert_eq!(fs::read_to_string(callback_path(&dir)).unwrap(), callback);
        assert!(!take_callback(&dir, std::iter::empty()));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn restart_discards_a_pending_callback() {
        let dir = std::env::temp_dir().join(format!("impulse-oauth-restart-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let callback = format!("{REDIRECT}?code=abc&state=state");
        assert!(take_callback(&dir, [callback].into_iter()));
        restart(&dir);
        assert!(!callback_path(&dir).exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
