use std::{os::windows::ffi::OsStrExt, path::Path, ptr, sync::OnceLock};

use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_FILENAME, SND_MEMORY, SND_NODEFAULT};

use crate::{Cue, synth};

/// Starts `cue` without waiting for it, as the WAV `file` when that plays and else as its own tone; a cue
/// that starts while another plays replaces it. A file is opened inside the call.
pub fn play(cue: Cue, file: Option<&Path>) {
    if file.is_some_and(play_file) {
        return;
    }
    static CUES: OnceLock<[Vec<u8>; 6]> = OnceLock::new();
    let cues = CUES.get_or_init(|| Cue::ALL.map(synth::wav));
    let buffer = &cues[cue as usize];
    // SAFETY: the buffer lives in a static and never moves, so it outlives the async playback;
    // SND_MEMORY reads it as a complete WAV file and a null module is valid for it.
    unsafe {
        PlaySoundW(buffer.as_ptr().cast(), ptr::null_mut(), SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}

/// Whether winmm took the file: it opens it before it returns, and a missing or unreadable one is refused.
fn play_file(file: &Path) -> bool {
    let name: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: `name` is NUL-terminated and, as the file is opened during the call, need not outlive it.
    unsafe { PlaySoundW(name.as_ptr(), ptr::null_mut(), SND_FILENAME | SND_ASYNC | SND_NODEFAULT) != 0 }
}

pub(crate) fn path_units(file: &Path) -> usize {
    file.as_os_str().encode_wide().count()
}
