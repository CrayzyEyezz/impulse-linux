//! The headless Chrome shell shipped beside a Linux package. It is a zip so the packager leaves its
//! libraries alone, and it is extracted once into the cache.

use std::{
    env, fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use anyhow::{Context, Result, anyhow};
use zip::ZipArchive;

const ARCHIVE: &str = "chrome-headless-shell.zip";
const SHELL: &str = "chrome-headless-shell";
const READY: &str = "READY";
const MOST_ENTRY: u64 = 256 << 20;
const MOST_TREE: u64 = 512 << 20;

pub(super) fn bundled() -> Result<Option<PathBuf>> {
    let Some(archive) = archive() else {
        return Ok(None);
    };
    let root = cache()?.join(SHELL);
    let stamp = stamp(&archive)?;
    let binary = root.join("chrome-headless-shell-linux64").join(SHELL);
    if fs::read_to_string(root.join(READY)).ok().as_deref() == Some(stamp.as_str()) && binary.is_file() {
        return Ok(Some(binary));
    }
    log::info!("preparing the browser check");
    extract(&archive, &root)?;
    fs::write(root.join(READY), &stamp)?;
    if binary.is_file() {
        return Ok(Some(binary));
    }
    Err(anyhow!("the browser check shell is not in its archive"))
}

fn archive() -> Option<PathBuf> {
    let parent = env::current_exe().ok()?.parent()?.to_path_buf();
    [parent.join("../lib/impulse").join(ARCHIVE), parent.join(ARCHIVE)].into_iter().find(|path| path.is_file())
}

fn cache() -> Result<PathBuf> {
    let root = env::var_os("XDG_CACHE_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
        .context("no cache directory for the browser check")?;
    Ok(root.join("impulse"))
}

fn stamp(archive: &Path) -> Result<String> {
    let meta = fs::metadata(archive).context("read the browser check archive")?;
    let modified = meta.modified().unwrap_or(UNIX_EPOCH).duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    Ok(format!("{} {modified}", meta.len()))
}

fn extract(archive: &Path, root: &Path) -> Result<()> {
    let file = fs::File::open(archive).context("open the browser check archive")?;
    let mut zip = ZipArchive::new(file).context("read the browser check archive")?;
    let staging = root.with_extension("part");
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging)?;
    let mut total = 0u64;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).context("read a browser check file")?;
        let Some(rel) = entry.enclosed_name() else {
            continue;
        };
        let dest = staging.join(&rel);
        if entry.is_dir() {
            fs::create_dir_all(&dest)?;
            continue;
        }
        if entry.size() > MOST_ENTRY {
            return Err(anyhow!("a browser check file is too large"));
        }
        total += entry.size();
        if total > MOST_TREE {
            return Err(anyhow!("the browser check archive is too large"));
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = fs::File::create(&dest)?;
        io::copy(&mut entry, &mut out)?;
        let mode = entry.unix_mode().unwrap_or(0o644);
        let mode = if dest.file_name().and_then(|name| name.to_str()) == Some(SHELL) { mode | 0o755 } else { mode };
        fs::set_permissions(&dest, fs::Permissions::from_mode(mode))?;
    }
    let _ = fs::remove_dir_all(root);
    fs::rename(&staging, root).context("install the browser check")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use zip::write::SimpleFileOptions;

    use super::*;

    #[test]
    fn the_shell_archive_sits_beside_the_package_libraries() {
        let root = std::env::temp_dir().join(format!("impulse-browser-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let exe = root.join("usr/bin/impulse");
        let archive = root.join("usr/lib/impulse").join(ARCHIVE);
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::create_dir_all(archive.parent().unwrap()).unwrap();
        fs::write(&archive, b"zip").unwrap();
        let found = [exe.parent().unwrap().join("../lib/impulse").join(ARCHIVE), exe.parent().unwrap().join(ARCHIVE)]
            .into_iter()
            .find(|path| path.is_file());
        assert_eq!(found.unwrap().canonicalize().unwrap(), archive.canonicalize().unwrap());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn an_archive_extracts_the_shell() {
        let root = std::env::temp_dir().join(format!("impulse-browser-zip-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let archive = root.join(ARCHIVE);
        let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        let name = format!("chrome-headless-shell-linux64/{SHELL}");
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(b"shell").unwrap();
        zip.finish().unwrap();
        let dest = root.join("out");
        extract(&archive, &dest).unwrap();
        let binary = dest.join("chrome-headless-shell-linux64").join(SHELL);
        assert_eq!(fs::read(&binary).unwrap(), b"shell");
        assert_ne!(fs::metadata(&binary).unwrap().permissions().mode() & 0o111, 0);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_path_that_escapes_the_archive_is_skipped() {
        let root = std::env::temp_dir().join(format!("impulse-browser-slip-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let archive = root.join(ARCHIVE);
        let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        zip.start_file("../escaped", SimpleFileOptions::default()).unwrap();
        zip.write_all(b"no").unwrap();
        zip.finish().unwrap();
        let dest = root.join("out");
        extract(&archive, &dest).unwrap();
        assert!(!root.join("escaped").exists());
        let _ = fs::remove_dir_all(root);
    }
}
