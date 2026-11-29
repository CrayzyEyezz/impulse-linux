use std::io;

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
    None
}

pub fn is_window(_window: isize) -> bool {
    false
}

pub fn is_minimized(_window: isize) -> bool {
    false
}

pub fn window_of(_pid: u32) -> Option<isize> {
    None
}

pub fn first_window_of(_pid: u32) -> Option<isize> {
    None
}

pub fn exclusive(_game: isize) -> bool {
    false
}

pub fn cloak(_window: isize, _on: bool) {}

pub fn exclude_from_capture(_window: isize, _on: bool) {}

pub fn raise(_window: isize, _over: isize) -> bool {
    false
}

pub fn restore(_window: isize) -> Away {
    Away::Shown
}

pub fn put_away(_window: isize, _away: Away) {}

pub fn resize(_window: isize, _area: Area) {}

pub fn post_input(_window: isize, _message: u32, _wparam: usize, _lparam: isize) {}

pub fn lower(_window: isize, _below: Option<isize>) {}

pub fn owner(_window: isize) -> u32 {
    0
}

pub fn monitor_of(_window: isize) -> Option<Monitor> {
    None
}

pub fn client_area(_window: isize) -> Option<Area> {
    None
}

pub fn pass_through(_window: isize) {}

pub fn place(_window: isize, _area: Area) {}

pub fn show(_window: isize, _area: Area) {}

pub fn hide(_window: isize) {}

pub fn give_back(_game: isize) {}

pub struct Watch;

impl Watch {
    pub fn start(_on_change: impl FnMut() + Send + 'static) -> io::Result<Self> {
        Ok(Self)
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
