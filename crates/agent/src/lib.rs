//! The game's process: find it, check what may enter it, load a DLL into it and start an export.
//! No handle crosses this boundary, so it can later run as a helper inside a Proton prefix.

pub const WAND_PUBLISHERS: &[&str] = &["WeMod LLC", "Daring Development Inc."];

#[cfg(windows)]
mod elevated;
#[cfg(windows)]
mod event;
#[cfg(windows)]
mod exit;
#[cfg(windows)]
mod handle;
#[cfg(windows)]
mod image;
#[cfg(windows)]
mod inject;
#[cfg(not(windows))]
mod linux;
#[cfg(windows)]
mod pause;
#[cfg(windows)]
mod process;
#[cfg(not(windows))]
mod proton;
mod request;
#[cfg(windows)]
mod trust;

#[cfg(windows)]
pub use elevated::{elevated, serve_elevated};
#[cfg(windows)]
pub use event::signaled;
#[cfg(windows)]
pub use exit::{Exit, exit};
#[cfg(windows)]
pub use image::{Image, Program};
#[cfg(windows)]
pub use inject::{load, map};
#[cfg(not(windows))]
pub use linux::{
    Exit, Image, Program, elevated, exit, guest, idle, load, map, of, resume, serve_elevated, settled, signaled, signed, suspend, wait, x64,
};
#[cfg(windows)]
pub use pause::{idle, resume, suspend};
#[cfg(windows)]
pub use process::{of, settled, wait, x64};
#[cfg(windows)]
pub use trust::check as signed;
