use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::Path,
    process,
    sync::atomic::{AtomicU64, Ordering},
};

use anyhow::{Context, Result};

use super::Session;

static NEXT: AtomicU64 = AtomicU64::new(0);

pub(super) fn load(path: &Path) -> Option<Session> {
    let bytes = fs::read(path).ok()?;
    let session = serde_json::from_slice(&bytes).ok();
    if session.is_none() {
        log::warn!("stored session is unreadable");
    }
    session
}

pub(super) fn save(path: &Path, session: &Session) -> Result<()> {
    write(path, &serde_json::to_vec(session)?)
}

pub(super) fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    }
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("{}.{n}.tmp", process::id()));
    let mut file =
        OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp).with_context(|| format!("write {}", tmp.display()))?;
    let written = file.write_all(bytes).and_then(|()| file.flush()).and_then(|()| file.sync_all());
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("write {}", tmp.display()));
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("replace {}", path.display()));
    }
    Ok(())
}

pub(super) fn remove(path: &Path) {
    let _ = fs::remove_file(path);
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn round_trip_uses_a_private_file() {
        let dir = std::env::temp_dir().join(format!("impulse-vault-linux-test-{}", process::id()));
        let path = dir.join("session.bin");
        let _ = fs::remove_dir_all(&dir);
        let session = Session {
            access_token: "secret-access".into(),
            refresh_token: "secret-refresh".into(),
            expires_at: 1234,
            ..Session::default()
        };
        save(&path, &session).unwrap();
        let meta = fs::metadata(&path).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        let loaded = load(&path).unwrap();
        assert_eq!(loaded.access_token, "secret-access");
        assert_eq!(loaded.refresh_token, "secret-refresh");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unreadable_store_is_none() {
        let dir = std::env::temp_dir().join(format!("impulse-vault-linux-bad-test-{}", process::id()));
        let path = dir.join("session.bin");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(&path, b"not json").unwrap();
        assert!(load(&path).is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
