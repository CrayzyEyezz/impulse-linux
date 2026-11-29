//! Impulse's icon in the notification area and its menu, the window hidden behind it, and the one Impulse
//! of a session. Windows only.
//! The icon lives on a hidden window of the thread that makes it, whose message loop runs its events.

#[cfg(not(windows))]
mod linux;
#[cfg(windows)]
mod windows;

#[cfg(not(windows))]
pub use linux::{Event, Menu, Tray, Words, claim, hide, show};
#[cfg(windows)]
pub use windows::{Event, Menu, Tray, Words, claim, hide, show};
