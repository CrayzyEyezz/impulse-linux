use std::io;

pub enum Event {
    Open,
    Stop,
    Overlay,
    Quit,
}

#[derive(Clone, Default)]
pub struct Menu {
    pub playing: Option<String>,
    pub over: bool,
    pub words: Words,
}

#[derive(Clone, Default)]
pub struct Words {
    pub open: String,
    pub stop: String,
    pub overlay: String,
    pub quit: String,
}

pub struct Tray;

impl Tray {
    pub fn new(_tip: &str, _on_event: impl Fn(Event) + 'static) -> io::Result<Self> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "no notification area"))
    }

    pub fn set_menu(&self, _menu: Menu) {}
}

pub fn claim(_after: Option<u32>) -> bool {
    true
}

pub fn hide(_window: isize) {}

pub fn show(_window: isize) {}
