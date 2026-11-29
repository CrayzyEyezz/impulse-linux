use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use crate::x11;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Clone, Copy)]
pub struct Monitor {
    pub origin: (i32, i32),
    pub size: (i32, i32),
    pub scale: f32,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Away {
    Shown,
    Minimized,
    Hidden,
}

#[derive(Clone, Copy, Default)]
pub struct Held {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    pub caps: bool,
}

const VK_SHIFT: usize = 0x10;
const VK_CONTROL: usize = 0x11;
const VK_MENU: usize = 0x12;
const VK_CAPITAL: usize = 0x14;
const VK_LSHIFT: usize = 0xA0;
const VK_LCONTROL: usize = 0xA2;
const VK_LMENU: usize = 0xA4;

pub fn layout(_game: isize) -> isize {
    0
}

pub fn key_state(held: Held) -> [u8; 256] {
    let mut state = [0; 256];
    let keys = [(held.control, [VK_CONTROL, VK_LCONTROL]), (held.alt, [VK_MENU, VK_LMENU]), (held.shift, [VK_SHIFT, VK_LSHIFT])];
    for key in keys.into_iter().filter(|(down, _)| *down).flat_map(|(_, keys)| keys) {
        state[key] = 0x80;
    }
    state[VK_CAPITAL] = u8::from(held.caps);
    state
}

pub fn foreground() -> Option<isize> {
    x11::foreground()
}

pub fn is_window(window: isize) -> bool {
    x11::is_window(window)
}

pub fn is_minimized(window: isize) -> bool {
    x11::is_minimized(window)
}

pub fn is_viewable(window: isize) -> bool {
    x11::is_viewable(window)
}

pub fn window_of(pid: u32) -> Option<isize> {
    x11::window_of(pid)
}

pub fn first_window_of(pid: u32) -> Option<isize> {
    x11::first_window_of(pid)
}

pub fn exclusive(game: isize) -> bool {
    x11::exclusive(game)
}

pub fn cloak(window: isize, on: bool) {
    x11::cloak(window, on)
}

pub fn exclude_from_capture(window: isize, on: bool) {
    x11::exclude_from_capture(window, on)
}

pub fn raise(window: isize, over: isize) -> bool {
    x11::raise(window, over)
}

pub fn restore(window: isize) -> Away {
    x11::restore(window)
}

pub fn put_away(window: isize, away: Away) {
    x11::put_away(window, away)
}

pub fn resize(window: isize, area: Area) {
    x11::resize(window, area)
}

pub fn post_input(window: isize, message: u32, wparam: usize, lparam: isize) {
    x11::post_input(window, message, wparam, lparam)
}

pub fn lower(window: isize, below: Option<isize>) {
    x11::lower(window, below)
}

pub fn set_fullscreen(window: isize, on: bool) {
    x11::set_fullscreen(window, on)
}

pub fn owner(window: isize) -> u32 {
    x11::owner(window)
}

pub fn monitor_of(window: isize) -> Option<Monitor> {
    x11::monitor_of(window)
}

pub fn client_area(window: isize) -> Option<Area> {
    x11::client_area(window)
}

pub fn pass_through(window: isize) {
    x11::pass_through(window)
}

pub fn place(window: isize, area: Area) {
    x11::place(window, area)
}

pub fn show(window: isize, area: Area) {
    x11::show(window, area)
}

pub fn hide(window: isize) {
    x11::hide(window)
}

pub fn start_move(window: isize) {
    x11::start_move(window)
}

pub fn ask_close(window: isize) {
    x11::ask_close(window)
}

pub fn give_back(game: isize) {
    x11::give_back(game)
}

pub fn undecorate(window: isize) {
    x11::undecorate(window)
}

pub struct Watch {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl Watch {
    pub fn start(mut on_change: impl FnMut() + Send + 'static) -> io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let join = thread::Builder::new().name("topmost".into()).spawn(move || {
            let mut last = foreground();
            while !flag.load(Relaxed) {
                thread::sleep(Duration::from_millis(200));
                let now = foreground();
                if now != last {
                    last = now;
                    on_change();
                }
            }
        })?;
        Ok(Self { stop, join: Some(join) })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_held_modifiers_and_caps_lock_are_in_the_state() {
        let state = key_state(Held { control: true, alt: false, shift: true, caps: true });
        let mut down = vec![VK_SHIFT, VK_CONTROL, VK_LSHIFT, VK_LCONTROL];
        down.sort_unstable();
        assert_eq!((0..256).filter(|&vk| state[vk] == 0x80).collect::<Vec<_>>(), down);
        assert_eq!(state[VK_CAPITAL], 1);
    }
}
