//! Keys and buttons from the X11 display. A Wayland window in front is unseen: XWayland only hears what it is given.

use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc,
    },
    thread::{self, JoinHandle},
};

use model::mouse::{self, LBUTTON, MBUTTON, RBUTTON, WHEEL_DOWN, WHEEL_UP, XBUTTON1, XBUTTON2};
use x11rb::{
    connection::Connection,
    protocol::{
        xinput::{ConnectionExt as _, EventMask, XIEventMask},
        xproto::{self, ConnectionExt as _, CreateWindowAux, EventMask as XEventMask, WindowClass},
    },
    rust_connection::RustConnection,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stroke {
    pub vk: u8,
    pub down: bool,
    pub repeat: bool,
    pub held: bool,
    pub scan: u16,
}

pub struct Hook {
    aux: RustConnection,
    wake: u32,
    atom: u32,
    mouse: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl Hook {
    pub fn start(mouse: bool, handler: impl FnMut(Stroke) -> bool + Send + 'static) -> io::Result<Self> {
        let (ready, started) = mpsc::sync_channel(1);
        let mouse = Arc::new(AtomicBool::new(mouse));
        let stop = Arc::new(AtomicBool::new(false));
        let (mouse_flag, stop_flag) = (mouse.clone(), stop.clone());
        let join = thread::Builder::new().name("keyhook".into()).spawn(move || {
            let Err(error) = listen(mouse_flag, stop_flag, handler, &ready) else { return };
            let _ = ready.send(Err(error));
        })?;
        let (wake, atom) = started.recv().map_err(|_| io::Error::other("the hook thread ended"))??;
        let (aux, _) = x11rb::connect(None).map_err(|error| io::Error::other(error.to_string()))?;
        Ok(Self { aux, wake, atom, mouse, stop, join: Some(join) })
    }

    pub fn set_mouse(&self, on: bool) -> io::Result<()> {
        self.mouse.store(on, Relaxed);
        self.poke()
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        let _ = self.poke();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Hook {
    fn poke(&self) -> io::Result<()> {
        let event = xproto::ClientMessageEvent::new(32, self.wake, self.atom, [0u32; 5]);
        self.aux.send_event(false, self.wake, XEventMask::NO_EVENT, event).map_err(|error| io::Error::other(error.to_string()))?;
        self.aux.flush().map_err(|error| io::Error::other(error.to_string()))
    }
}

fn listen(
    mouse: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    handler: impl FnMut(Stroke) -> bool + Send + 'static,
    ready: &mpsc::SyncSender<io::Result<(u32, u32)>>,
) -> io::Result<()> {
    let (conn, screen) = x11rb::connect(None).map_err(|error| io::Error::other(error.to_string()))?;
    conn.xinput_xi_query_version(2, 2).map_err(io_error)?.reply().map_err(io_error)?;
    let root = conn.setup().roots[screen].root;
    let wake = conn.generate_id().map_err(io_error)?;
    let atom = conn.intern_atom(false, b"IMPULSE_WAKE").map_err(io_error)?.reply().map_err(io_error)?.atom;
    conn.create_window(0, wake, root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &CreateWindowAux::new())
        .map_err(io_error)?
        .check()
        .map_err(io_error)?;
    let mask = XIEventMask::RAW_KEY_PRESS | XIEventMask::RAW_KEY_RELEASE | XIEventMask::RAW_BUTTON_PRESS | XIEventMask::RAW_BUTTON_RELEASE;
    let select = EventMask { deviceid: 1, mask: vec![mask] };
    conn.xinput_xi_select_events(root, &[select]).map_err(io_error)?.check().map_err(io_error)?;
    let keys = keymap(&conn)?;
    conn.flush().map_err(io_error)?;
    ready.send(Ok((wake, atom))).map_err(|_| io::Error::other("the hook was dropped"))?;
    let mut keys_down = Keys { handler: Box::new(handler), state: [State::Up; 256] };
    for vk in held(&conn, &keys)? {
        keys_down.seed(vk);
    }
    loop {
        if stop.load(Relaxed) {
            return Ok(());
        }
        let event = conn.wait_for_event().map_err(io_error)?;
        if !mouse.load(Relaxed) {
            keys_down.release_mouse();
        }
        match event {
            x11rb::protocol::Event::XinputRawKeyPress(event) => feed(&mut keys_down, event.detail, true, false, &keys, true),
            x11rb::protocol::Event::XinputRawKeyRelease(event) => feed(&mut keys_down, event.detail, false, false, &keys, true),
            x11rb::protocol::Event::XinputRawButtonPress(event) => {
                feed(&mut keys_down, event.detail, true, true, &keys, mouse.load(Relaxed))
            }
            x11rb::protocol::Event::XinputRawButtonRelease(event) => {
                feed(&mut keys_down, event.detail, false, true, &keys, mouse.load(Relaxed))
            }
            x11rb::protocol::Event::ClientMessage(_) if stop.load(Relaxed) => return Ok(()),
            _ => {}
        }
    }
}

fn feed(keys: &mut Keys, detail: u32, down: bool, button: bool, map: &Keymap, mouse: bool) {
    if button && !mouse {
        return;
    }
    let Some(vk) = (if button { button_vk(detail) } else { map.vk(detail) }) else { return };
    let scan = u16::try_from(detail).unwrap_or(0);
    if button && matches!(vk, WHEEL_UP | WHEEL_DOWN) {
        if down {
            keys.key(vk, true, scan);
            keys.key(vk, false, scan);
        }
        return;
    }
    keys.key(vk, down, scan);
}

fn held(conn: &RustConnection, map: &Keymap) -> io::Result<Vec<u8>> {
    let bits = conn.query_keymap().map_err(io_error)?.reply().map_err(io_error)?.keys;
    let mut down = Vec::new();
    for keycode in 0..256u32 {
        let byte = bits[keycode as usize / 8];
        if byte & (1 << (keycode % 8)) != 0
            && let Some(vk) = map.vk(keycode)
            && !mouse::is_mouse(vk)
        {
            down.push(vk);
        }
    }
    Ok(down)
}

fn keymap(conn: &RustConnection) -> io::Result<Keymap> {
    let setup = conn.setup();
    let (first, count) = (setup.min_keycode, setup.max_keycode - setup.min_keycode + 1);
    let reply = conn.get_keyboard_mapping(first, count).map_err(io_error)?.reply().map_err(io_error)?;
    Ok(Keymap { first, per: reply.keysyms_per_keycode, keysyms: reply.keysyms })
}

struct Keymap {
    first: u8,
    per: u8,
    keysyms: Vec<u32>,
}

impl Keymap {
    fn vk(&self, keycode: u32) -> Option<u8> {
        let index = keycode.checked_sub(u32::from(self.first))? * u32::from(self.per);
        let sym = *self.keysyms.get(index as usize)?;
        vk_of_keysym(sym)
    }
}

fn button_vk(detail: u32) -> Option<u8> {
    Some(match detail {
        1 => LBUTTON,
        2 => MBUTTON,
        3 => RBUTTON,
        4 => WHEEL_UP,
        5 => WHEEL_DOWN,
        8 => XBUTTON1,
        9 => XBUTTON2,
        _ => return None,
    })
}

pub(crate) fn vk_of_keysym(sym: u32) -> Option<u8> {
    Some(match sym {
        0x0020 => 0x20,
        0x002d => 0xBD,
        0x0030..=0x0039 => sym as u8,
        0x003b => 0xBA,
        0x003d => 0xBB,
        0x0061..=0x007a => (sym - 0x20) as u8,
        0x002c => 0xBC,
        0x002e => 0xBE,
        0x002f => 0xBF,
        0x0060 => 0xC0,
        0x005b => 0xDB,
        0x005c => 0xDC,
        0x005d => 0xDD,
        0x0027 => 0xDE,
        0xff08 => 0x08,
        0xff09 => 0x09,
        0xff0d | 0xff8d => 0x0D,
        0xff1b => 0x1B,
        0xff50 => 0x24,
        0xff51 => 0x25,
        0xff52 => 0x26,
        0xff53 => 0x27,
        0xff54 => 0x28,
        0xff55 => 0x21,
        0xff56 => 0x22,
        0xff57 => 0x23,
        0xff63 => 0x2D,
        0xffff => 0x2E,
        0xffbe..=0xffd5 => 0x70 + (sym - 0xffbe) as u8,
        0xffe1 => 0xA0,
        0xffe2 => 0xA1,
        0xffe3 => 0xA2,
        0xffe4 => 0xA3,
        0xffe5 => 0x14,
        0xffe9 | 0xfe03 => 0xA4,
        0xffea => 0xA5,
        0xffeb => 0x5B,
        0xffec => 0x5C,
        0xffb0..=0xffb9 => 0x60 + (sym - 0xffb0) as u8,
        0xffaa => 0x6A,
        0xffab => 0x6B,
        0xffad => 0x6D,
        0xffae => 0x6E,
        0xffaf => 0x6F,
        _ => return None,
    })
}

fn io_error(error: impl ToString) -> io::Error {
    io::Error::other(error.to_string())
}

pub fn caps_lock() -> bool {
    let Ok((conn, screen)) = x11rb::connect(None) else { return false };
    let root = conn.setup().roots[screen].root;
    let Ok(pointer) = conn.query_pointer(root) else { return false };
    let Ok(pointer) = pointer.reply() else { return false };
    u16::from(pointer.mask) & u16::from(xproto::KeyButMask::LOCK) != 0
}

/// Whether `pid` owns the foreground window, or a parent of the process that does.
pub fn owns_foreground(pid: u32) -> bool {
    related(foreground_pid(), pid)
}

pub fn foreground_pid() -> u32 {
    let Ok((conn, screen)) = x11rb::connect(None) else { return 0 };
    let root = conn.setup().roots[screen].root;
    let Ok(active) = conn.intern_atom(false, b"_NET_ACTIVE_WINDOW") else { return 0 };
    let Ok(active) = active.reply() else { return 0 };
    let Ok(pid) = conn.intern_atom(false, b"_NET_WM_PID") else { return 0 };
    let Ok(pid) = pid.reply() else { return 0 };
    let Some(window) = cardinal(&conn, root, active.atom) else { return 0 };
    cardinal(&conn, window, pid.atom).unwrap_or(0)
}

fn related(front: u32, live: u32) -> bool {
    if front == 0 || live == 0 {
        return false;
    }
    let mut pid = front;
    for _ in 0..8 {
        if pid == live {
            return true;
        }
        let Some(parent) = parent(pid) else { return false };
        if parent <= 1 {
            return false;
        }
        pid = parent;
    }
    false
}

fn parent(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
}

fn cardinal(conn: &RustConnection, window: u32, atom: u32) -> Option<u32> {
    let reply = conn.get_property(false, window, atom, xproto::AtomEnum::ANY, 0, 1).ok()?.reply().ok()?;
    let bytes: [u8; 4] = reply.value.get(..4)?.try_into().ok()?;
    Some(u32::from_ne_bytes(bytes))
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Up,
    Shown,
    Hidden,
    Held,
}

struct Keys {
    handler: Box<dyn FnMut(Stroke) -> bool>,
    state: [State; 256],
}

impl Keys {
    fn key(&mut self, vk: u8, down: bool, scan: u16) -> bool {
        let state = &mut self.state[usize::from(vk)];
        let stroke = |repeat| Stroke { vk, down, repeat, held: false, scan };
        match (down, *state) {
            (true, State::Up) => {
                let hide = (self.handler)(stroke(false));
                *state = if hide { State::Hidden } else { State::Shown };
                hide
            }
            (true, State::Shown) => {
                (self.handler)(stroke(true));
                false
            }
            (true, State::Hidden) => true,
            (true, State::Held) | (false, State::Up) => false,
            (false, _) => {
                *state = State::Up;
                (self.handler)(stroke(false));
                false
            }
        }
    }

    fn seed(&mut self, vk: u8) {
        self.state[usize::from(vk)] = State::Held;
        (self.handler)(Stroke { vk, down: true, repeat: false, held: true, scan: 0 });
    }

    fn release_mouse(&mut self) {
        for vk in [LBUTTON, RBUTTON, MBUTTON, XBUTTON1, XBUTTON2] {
            if self.state[usize::from(vk)] != State::Up {
                self.key(vk, false, 0);
            }
        }
    }
}

#[allow(non_camel_case_types, reason = "matches the Windows modifier type")]
pub(crate) type HOT_KEY_MODIFIERS = u32;

pub(crate) const MOD_ALT: HOT_KEY_MODIFIERS = 0x0001;
pub(crate) const MOD_CONTROL: HOT_KEY_MODIFIERS = 0x0002;
pub(crate) const MOD_SHIFT: HOT_KEY_MODIFIERS = 0x0004;
pub(crate) const MOD_WIN: HOT_KEY_MODIFIERS = 0x0008;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_modifiers_and_function_keys_use_windows_codes() {
        assert_eq!(vk_of_keysym(0x61), Some(0x41));
        assert_eq!(vk_of_keysym(0xffe3), Some(0xA2));
        assert_eq!(vk_of_keysym(0xffc3), Some(0x75));
        assert_eq!(vk_of_keysym(0xffeb), Some(0x5B));
        assert_eq!(vk_of_keysym(1), None);
    }

    #[test]
    fn a_childs_window_counts_as_its_parent() {
        let me = std::process::id();
        assert!(related(me, me));
        assert!(!related(0, me));
        if let Some(parent) = parent(me).filter(|parent| *parent > 1) {
            assert!(related(me, parent));
            assert!(!related(parent, me));
        }
    }
}
