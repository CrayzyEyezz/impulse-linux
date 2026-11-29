//! Everything WeMod/Wand: its API through the browser bridge, the session handed off from Wand,
//! the catalog, trainer metadata and DLLs, Wand's install, and the Tophat host. Read `CLAUDE.md`.

mod attach;
mod binary;
mod catalog;
mod folder;
mod inject;
mod install;
mod locale;
mod map;
mod overlay;
mod provider;
mod proxy;
mod run;
#[cfg(not(windows))]
mod runtime;
mod session;
#[cfg_attr(not(windows), allow(dead_code, reason = "the Wand profile reader is used by Windows sign-in"))]
mod store;
mod texts;
mod tophat;
mod trainer;
#[cfg(windows)]
mod trainer_host;
#[cfg(not(windows))]
#[path = "trainer_host_linux.rs"]
mod trainer_host;
mod transport;

pub use provider::Wand;

#[cfg(not(windows))]
pub fn take_launch_callback(data_dir: &std::path::Path, args: impl Iterator<Item = String>) -> bool {
    session::oauth_linux::take_callback(data_dir, args)
}

#[cfg(not(windows))]
pub fn register_oauth_handler(data_dir: &std::path::Path) {
    session::oauth_linux::register(data_dir)
}

const SOURCE: &str = "wand";

fn source() -> model::SourceId {
    model::SourceId::new(SOURCE).expect("a valid source id")
}
