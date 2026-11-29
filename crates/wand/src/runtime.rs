use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use flate2::read::DeflateDecoder;
use model::{Failure, FailureKind};

use crate::install::Install;

const RELEASES: &str = "https://api.wemod.com/client/channels/stable/RELEASES";
const PACKAGE_PREFIX: &str = "lib/net45/resources/app.asar.unpacked/static/unpacked/";
const TAIL: u64 = 64 << 10;
const REQUIRED: &[&str] = &[
    "trainerlib/tophat_service_x64.dll",
    "trainerlib/tophat_service_x86.dll",
    "trainerlib/TrainerLibPlugin_x64.dll",
    "trainerlib/TrainerLibPlugin_x86.dll",
    "trainerlib/TrainerLib_x64.dll",
    "trainerlib/TrainerLib_x86.dll",
    "auxiliary/GameLauncher.exe",
];

struct Release {
    url: String,
    size: u64,
    version: String,
}

#[derive(Clone)]
struct Entry {
    name: String,
    method: u16,
    crc: u32,
    compressed: u32,
    uncompressed: u32,
    offset: u32,
}

pub fn cached(data_dir: &Path) -> Option<Install> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(data_dir.join("wand-runtime"))
        .ok()?
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.path())
        .collect();
    dirs.sort();
    dirs.into_iter().rev().find_map(|root| {
        let version = root.file_name()?.to_str()?.split('.').map(str::parse::<u32>).collect::<Result<Vec<_>, _>>().ok()?;
        complete(&root).ok().map(|()| Install::runtime(root, version))
    })
}

pub fn ensure(data_dir: &Path) -> Result<Install> {
    if let Some(install) = cached(data_dir) {
        return Ok(install);
    }
    let release = fetch_release()?;
    let root = data_dir.join("wand-runtime").join(&release.version);
    if complete(&root).is_ok() {
        return Ok(Install::runtime(root, version_of(&release.version)?));
    }
    extract(&release, &root)?;
    complete(&root).map_err(|e| e.context(Failure::new(FailureKind::SetupNeeded)))?;
    Ok(Install::runtime(root, version_of(&release.version)?))
}

fn fetch_release() -> Result<Release> {
    let response = fetch::get(RELEASES, None).context("cannot read WeMod's releases")?;
    ensure!(response.status == 200, "GET {RELEASES}: status {}", response.status);
    let text = std::str::from_utf8(&response.body).context("the release list is not text")?;
    let line = text.trim_start_matches('\u{feff}').lines().find(|line| !line.trim().is_empty()).context("the release list is empty")?;
    let mut fields = line.split_whitespace();
    let hash = fields.next().context("a release has no hash")?;
    let url = fields.next().context("a release has no URL")?;
    let size = fields.next().context("a release has no size")?.parse::<u64>().context("a release has a bad size")?;
    ensure!(hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit()), "the release hash is malformed");
    ensure!(url.starts_with("https://"), "the release is not served over https");
    let name = url.rsplit('/').next().context("the release URL has no file")?;
    let version = name.strip_prefix("Wand-").and_then(|name| name.strip_suffix("-full.nupkg")).context("the release has no version")?;
    version_of(version)?;
    Ok(Release { url: url.to_owned(), size, version: version.to_owned() })
}

fn version_of(version: &str) -> Result<Vec<u32>> {
    let numbers = version.split('.').map(str::parse::<u32>).collect::<Result<Vec<_>, _>>();
    ensure!(numbers.as_ref().is_ok_and(|numbers| !numbers.is_empty()), "the release version is malformed");
    Ok(numbers?)
}

fn complete(root: &Path) -> Result<()> {
    for name in REQUIRED {
        let path = root.join(PACKAGE_PREFIX).join(name);
        ensure!(path.is_file(), "{} is missing", path.display());
    }
    Ok(())
}

fn extract(release: &Release, root: &Path) -> Result<()> {
    ensure!(release.size > TAIL, "the release is too small to be a package");
    let tail = fetch::range(&release.url, release.size - TAIL, TAIL).context("cannot read the package's end")?;
    let end = tail.body.iter().rposition(|bytes| *bytes == b'P').filter(|at| tail.body.get(*at..*at + 4) == Some(&b"PK\x05\x06"[..]));
    let end = end.context("the package has no central directory")?;
    ensure!(end + 22 <= tail.body.len(), "the package's central directory is cut short");
    let entries = u16_at(&tail.body, end + 10)? as u64;
    let length = u32_at(&tail.body, end + 12)? as u64;
    let offset = u32_at(&tail.body, end + 16)? as u64;
    ensure!(
        entries > 0 && length > 0 && offset.checked_add(length).is_some_and(|last| last <= release.size),
        "the package's central directory is invalid"
    );
    let directory = fetch::range(&release.url, offset, length).context("cannot read the package's files")?;
    for entry in parse(&directory.body)? {
        let Some(relative) = entry.name.strip_prefix(PACKAGE_PREFIX) else { continue };
        if relative.is_empty() || relative.ends_with('/') {
            continue;
        }
        if !relative.starts_with("trainerlib/") && relative != "auxiliary/GameLauncher.exe" {
            continue;
        }
        let bytes = read(&release.url, &entry)?;
        disk::replace(&root.join(PACKAGE_PREFIX).join(relative), &bytes).with_context(|| format!("cannot write {}", relative))?;
    }
    Ok(())
}

fn parse(directory: &[u8]) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    let mut at = 0;
    while at + 46 <= directory.len() && directory.get(at..at + 4) == Some(&b"PK\x01\x02"[..]) {
        let name_len = u16_at(directory, at + 28)? as usize;
        let extra_len = u16_at(directory, at + 30)? as usize;
        let comment_len = u16_at(directory, at + 32)? as usize;
        let next = at + 46 + name_len + extra_len + comment_len;
        ensure!(next <= directory.len(), "a package entry is cut short");
        let name = std::str::from_utf8(&directory[at + 46..at + 46 + name_len]).context("a package entry has a bad name")?;
        entries.push(Entry {
            name: name.to_owned(),
            method: u16_at(directory, at + 10)?,
            crc: u32_at(directory, at + 16)?,
            compressed: u32_at(directory, at + 20)?,
            uncompressed: u32_at(directory, at + 24)?,
            offset: u32_at(directory, at + 42)?,
        });
        at = next;
    }
    ensure!(at == directory.len(), "a package entry is damaged");
    Ok(entries)
}

fn read(url: &str, entry: &Entry) -> Result<Vec<u8>> {
    let head = fetch::range(url, entry.offset as u64, 30).context("cannot read a package entry")?;
    ensure!(head.body.get(..4) == Some(&b"PK\x03\x04"[..]), "a package entry has no local header");
    ensure!(u16_at(&head.body, 8)? == entry.method, "a package entry changed compression");
    let name_len = u16_at(&head.body, 26)? as u64;
    let extra_len = u16_at(&head.body, 28)? as u64;
    let header = 30 + name_len + extra_len;
    if header > 30 {
        let rest = fetch::range(url, entry.offset as u64 + 30, header - 30)?;
        ensure!(head.body.len() + rest.body.len() == header as usize, "a package entry's name is cut short");
        ensure!(rest.body.starts_with(entry.name.as_bytes()), "a package entry's name changed");
    }
    let body = fetch::range(url, entry.offset as u64 + header, entry.compressed as u64).context("cannot read a package entry's data")?;
    ensure!(body.body.len() == entry.compressed as usize, "a package entry's data is short");
    let bytes = match entry.method {
        0 => body.body,
        8 => {
            let mut decoder = DeflateDecoder::new(&body.body[..]);
            let mut out = Vec::with_capacity(entry.uncompressed as usize);
            decoder.read_to_end(&mut out).context("cannot unpack a package entry")?;
            out
        }
        method => bail!("unsupported package compression {method}"),
    };
    ensure!(bytes.len() == entry.uncompressed as usize, "a package entry unpacked to the wrong size");
    ensure!(crc32fast::hash(&bytes) == entry.crc, "a package entry has a bad checksum");
    Ok(bytes)
}

fn u16_at(bytes: &[u8], at: usize) -> Result<u16> {
    let slice = bytes.get(at..at + 2).context("a package field is cut short")?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32> {
    let slice = bytes.get(at..at + 4).context("a package field is cut short")?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_name_gives_its_version() {
        assert_eq!(version_of("12.75.0").unwrap(), vec![12, 75, 0]);
        assert!(version_of("").is_err());
        assert!(version_of("12.x.0").is_err());
    }

    #[test]
    #[ignore = "downloads the public WeMod runtime package"]
    fn a_release_supplies_the_runtime() {
        let dir = std::env::temp_dir().join(format!("impulse-runtime-live-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let install = ensure(&dir).unwrap();
        assert!(complete(&install.root).is_ok());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_runtime_files_are_needed() {
        let dir = std::env::temp_dir().join(format!("impulse-runtime-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let files = dir.join(PACKAGE_PREFIX);
        fs::create_dir_all(files.join("trainerlib")).unwrap();
        fs::create_dir_all(files.join("auxiliary")).unwrap();
        for name in REQUIRED {
            fs::write(files.join(name), b"stub").unwrap();
        }
        assert!(complete(&dir).is_ok());
        fs::remove_file(files.join(REQUIRED[0])).unwrap();
        assert!(complete(&dir).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
