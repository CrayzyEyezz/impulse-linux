#[cfg(any(windows, test))]
use std::ffi::OsString;
use std::{ffi::OsStr, path::PathBuf};

#[cfg(windows)]
use std::os::windows::ffi::{OsStrExt, OsStringExt};

use model::Process;

#[derive(Debug, PartialEq)]
pub struct Request {
    pub target: Process,
    pub image: PathBuf,
    pub export: Option<String>,
    pub arg: Vec<u8>,
}

impl Request {
    /// The command line carries hex fields joined by dots: no quoting or control characters reach it.
    pub fn encode(&self) -> String {
        let fields = [
            self.target.pid.to_string(),
            self.target.created.to_string(),
            hex(&utf16(self.target.path.as_os_str())),
            hex(&utf16(self.image.as_os_str())),
            hex(self.export.as_deref().unwrap_or_default().as_bytes()),
            hex(&self.arg),
        ];
        fields.join(".")
    }

    #[cfg(any(windows, test))]
    pub fn decode(text: &OsStr) -> Option<Self> {
        let mut fields = text.to_str()?.split('.');
        let mut next = || fields.next();
        let (pid, created) = (next()?.parse().ok()?, next()?.parse().ok()?);
        let (path, image) = (path(&unhex(next()?)?)?, path(&unhex(next()?)?)?);
        let export = Some(String::from_utf8(unhex(next()?)?).ok()?).filter(|export| !export.is_empty());
        let arg = unhex(next()?)?;
        let whole = next().is_none() && (export.is_some() || arg.is_empty());
        whole.then_some(Self { target: Process { pid, path, created }, image, export, arg })
    }
}

fn utf16(text: &OsStr) -> Vec<u8> {
    #[cfg(windows)]
    let units: Vec<u16> = text.encode_wide().collect();
    #[cfg(not(windows))]
    let units: Vec<u16> = text.to_string_lossy().encode_utf16().collect();
    units.into_iter().flat_map(u16::to_le_bytes).collect()
}

#[cfg(any(windows, test))]
fn path(bytes: &[u8]) -> Option<PathBuf> {
    let units: Vec<u16> = bytes.chunks(2).map(|pair| Some(u16::from_le_bytes(pair.try_into().ok()?))).collect::<Option<_>>()?;
    #[cfg(windows)]
    let path = OsString::from_wide(&units);
    #[cfg(not(windows))]
    let path = OsString::from(String::from_utf16(&units).ok()?);
    Some(path.into())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(any(windows, test))]
fn unhex(text: &str) -> Option<Vec<u8>> {
    let digits = text.as_bytes();
    if !digits.len().is_multiple_of(2) {
        return None;
    }
    digits.chunks(2).map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> Request {
        Request {
            target: Process { pid: 19860, path: r"Z:\Games\Resident Evil Requiem\re9.exe".into(), created: 134_000_000_000_000_000 },
            image: r"Z:\home\player\.local\share\impulse\service.dll".into(),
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

    #[test]
    fn a_damaged_request_is_refused() {
        let encoded = request().encode();
        let lost_export = Request { export: None, ..request() }.encode();
        let damaged =
            [format!("{encoded}.00"), encoded[..encoded.len() - 1].to_owned(), encoded.replacen('.', "x.", 1), String::new(), lost_export];
        for damaged in damaged {
            assert_eq!(Request::decode(OsStr::new(&damaged)), None, "{damaged}");
        }
    }
}
