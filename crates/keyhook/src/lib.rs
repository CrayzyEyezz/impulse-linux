//! Hotkeys, ported from Easymic's `Core/Hotkeys` without its input router: matching, capture and the
//! keyboard and mouse hook, for every hotkey of the app. A trigger is a `model::Chord` or a `Key`.

mod capture;
mod key;
mod matcher;

#[cfg(windows)]
mod hook;
#[cfg(not(windows))]
mod linux;
#[cfg(windows)]
mod mouse;

pub use capture::{Capture, Outcome, Step};
pub use key::{Key, Modifiers};
pub use matcher::{Binding, Matcher, Trigger};

#[cfg(windows)]
pub use hook::{Hook, Stroke, caps_lock, foreground_pid, owns_foreground};
#[cfg(not(windows))]
pub use linux::{Hook, Stroke, caps_lock, foreground_pid, owns_foreground};
