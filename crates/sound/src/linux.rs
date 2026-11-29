use std::path::Path;

use crate::Cue;

pub fn play(_cue: Cue, _file: Option<&Path>) {}

pub(crate) fn path_units(file: &Path) -> usize {
    file.as_os_str().to_string_lossy().chars().count()
}
