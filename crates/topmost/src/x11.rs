//! X11 windows for the overlay. Handles are the X window ids `shell` reads off GPUI.

use std::{thread, time::Duration};

use x11rb::{
    connection::Connection,
    protocol::{
        randr::ConnectionExt as _,
        shape,
        xfixes::ConnectionExt as _,
        xproto::{self, Atom, AtomEnum, ConfigureWindowAux, ConnectionExt as _, PropMode, StackMode},
    },
    rust_connection::RustConnection,
};

use super::{Area, Away, Monitor};

const ABOVE: &str = "_NET_WM_STATE_ABOVE";
const FULLSCREEN: &str = "_NET_WM_STATE_FULLSCREEN";
const STATE: &str = "_NET_WM_STATE";
const ACTIVE: &str = "_NET_ACTIVE_WINDOW";
const PID: &str = "_NET_WM_PID";
const OPACITY: &str = "_NET_WM_WINDOW_OPACITY";
const CLIENTS: &str = "_NET_CLIENT_LIST_STACKING";
const MOTIF: &str = "_MOTIF_WM_HINTS";
const FRAME: &str = "_GTK_FRAME_EXTENTS";

struct Display {
    conn: RustConnection,
    root: u32,
}

fn connect() -> Option<Display> {
    let (conn, screen) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots.get(screen)?.root;
    Some(Display { conn, root })
}

fn atom(display: &Display, name: &str) -> Option<Atom> {
    display.conn.intern_atom(false, name.as_bytes()).ok()?.reply().ok().map(|reply| reply.atom)
}

fn words(bytes: &[u8]) -> impl Iterator<Item = u32> + '_ {
    bytes.as_chunks::<4>().0.iter().copied().map(u32::from_ne_bytes)
}

fn cardinal(display: &Display, window: u32, property: Atom) -> Option<u32> {
    let reply = display.conn.get_property(false, window, property, AtomEnum::ANY, 0, 1).ok()?.reply().ok()?;
    let bytes: [u8; 4] = reply.value.get(..4)?.try_into().ok()?;
    Some(u32::from_ne_bytes(bytes))
}

fn windows(display: &Display, property: Atom) -> Vec<u32> {
    let Ok(cookie) = display.conn.get_property(false, display.root, property, AtomEnum::WINDOW, 0, 1024) else { return Vec::new() };
    let Ok(reply) = cookie.reply() else { return Vec::new() };
    words(&reply.value).filter(|id| *id != 0).collect()
}

fn message(display: &Display, window: u32, kind: Atom, data: [u32; 5]) {
    let event = xproto::ClientMessageEvent::new(32, window, kind, data);
    let mask = xproto::EventMask::SUBSTRUCTURE_REDIRECT | xproto::EventMask::SUBSTRUCTURE_NOTIFY;
    let _ = display.conn.send_event(false, display.root, mask, event);
}

fn state(display: &Display, window: u32, add: bool, name: &str) {
    let Some(kind) = atom(display, STATE) else { return };
    let Some(flag) = atom(display, name) else { return };
    message(display, window, kind, [u32::from(add), flag, 0, 1, 0]);
}

pub(super) fn foreground() -> Option<isize> {
    let display = connect()?;
    let active = atom(&display, ACTIVE)?;
    let window = cardinal(&display, display.root, active)?;
    (window != 0).then_some(window as isize)
}

pub(super) fn is_window(window: isize) -> bool {
    let Some(display) = connect() else { return false };
    display.conn.get_window_attributes(window as u32).ok().and_then(|cookie| cookie.reply().ok()).is_some()
}

pub(super) fn is_minimized(window: isize) -> bool {
    let Some(display) = connect() else { return false };
    let Some(state) = atom(&display, "WM_STATE") else { return false };
    cardinal(&display, window as u32, state) == Some(3)
}

pub(super) fn is_viewable(window: isize) -> bool {
    let Some(display) = connect() else { return false };
    visible(&display, window as u32) && !is_minimized(window)
}

pub(super) fn owner(window: isize) -> u32 {
    let Some(display) = connect() else { return 0 };
    let Some(pid) = atom(&display, PID) else { return 0 };
    cardinal(&display, window as u32, pid).unwrap_or(0)
}

pub(super) fn window_of(pid: u32) -> Option<isize> {
    listed(pid)
        .into_iter()
        .filter(|window| !transient(*window))
        .max_by_key(|window| area(*window).unwrap_or(0))
        .map(|window| window as isize)
}

pub(super) fn first_window_of(pid: u32) -> Option<isize> {
    listed(pid).into_iter().next().map(|window| window as isize)
}

fn listed(pid: u32) -> Vec<u32> {
    let Some(display) = connect() else { return Vec::new() };
    let Some(clients) = atom(&display, CLIENTS) else { return Vec::new() };
    let mut found: Vec<u32> = windows(&display, clients)
        .into_iter()
        .filter(|&window| belongs(owner_of(&display, window), pid) && visible(&display, window))
        .collect();
    found.reverse();
    found
}

fn owner_of(display: &Display, window: u32) -> u32 {
    let Some(pid) = atom(display, PID) else { return 0 };
    cardinal(display, window, pid).unwrap_or(0)
}

fn belongs(window_pid: u32, game: u32) -> bool {
    if window_pid == 0 {
        return false;
    }
    let mut pid = window_pid;
    for _ in 0..8 {
        if pid == game {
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

fn visible(display: &Display, window: u32) -> bool {
    display
        .conn
        .get_window_attributes(window)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .is_some_and(|attrs| attrs.map_state == xproto::MapState::VIEWABLE)
}

fn transient(window: u32) -> bool {
    let Some(display) = connect() else { return false };
    let Some(kind) = atom(&display, "WM_TRANSIENT_FOR") else { return false };
    cardinal(&display, window, kind).is_some()
}

fn area(window: u32) -> Option<i64> {
    let geometry = geometry_of(window)?;
    Some(i64::from(geometry.width) * i64::from(geometry.height))
}

pub(super) fn exclusive(game: isize) -> bool {
    let Some(display) = connect() else { return false };
    let Some(active) = atom(&display, ACTIVE) else { return false };
    if cardinal(&display, display.root, active) != Some(game as u32) {
        return false;
    }
    let Some(state) = atom(&display, STATE) else { return false };
    let Some(fullscreen) = atom(&display, FULLSCREEN) else { return false };
    let Ok(reply) = display.conn.get_property(false, game as u32, state, AtomEnum::ATOM, 0, 16) else { return false };
    let Ok(reply) = reply.reply() else { return false };
    let flags = words(&reply.value);
    if !flags.into_iter().any(|flag| flag == fullscreen) {
        return false;
    }
    let (Some(monitor), Some(geometry)) = (monitor_of(game), client_area(game)) else { return false };
    geometry.left <= monitor.origin.0
        && geometry.top <= monitor.origin.1
        && geometry.left + geometry.width >= monitor.origin.0 + monitor.size.0
        && geometry.top + geometry.height >= monitor.origin.1 + monitor.size.1
}

pub(super) fn cloak(window: isize, on: bool) {
    let Some(display) = connect() else { return };
    let Some(opacity) = atom(&display, OPACITY) else { return };
    if on {
        let value = 0u32;
        let _ = display.conn.change_property(PropMode::REPLACE, window as u32, opacity, AtomEnum::CARDINAL, 32, 1, &value.to_ne_bytes());
    } else {
        let _ = display.conn.delete_property(window as u32, opacity);
        show_again(&display, window as u32);
    }
    let _ = display.conn.flush();
}

pub(super) fn exclude_from_capture(_window: isize, _on: bool) {}

pub(super) fn raise(window: isize, over: isize) -> bool {
    let Some(display) = connect() else { return false };
    let list = monitors(&display);
    let Some((index, monitor)) = placed(&list, over).or_else(|| placed(&list, window)) else { return false };
    // A maximized window stays on its current output until that state is cleared.
    state(&display, window as u32, false, "_NET_WM_STATE_MAXIMIZED_HORZ");
    state(&display, window as u32, false, "_NET_WM_STATE_MAXIMIZED_VERT");
    if let Some(full) = atom(&display, "_NET_WM_FULLSCREEN_MONITORS") {
        let index = index as u32;
        message(&display, window as u32, full, [index, index, index, index, 2]);
    }
    if let Some(moveresize) = atom(&display, "_NET_MOVERESIZE_WINDOW") {
        let flags = 1 | (1 << 8) | (1 << 9) | (1 << 10) | (1 << 11) | (2 << 12);
        message(
            &display,
            window as u32,
            moveresize,
            [flags, monitor.origin.0 as u32, monitor.origin.1 as u32, monitor.size.0 as u32, monitor.size.1 as u32],
        );
    }
    state(&display, window as u32, true, ABOVE);
    state(&display, window as u32, true, FULLSCREEN);
    if let Some(active) = atom(&display, ACTIVE) {
        message(&display, window as u32, active, [2, 0, over as u32, 0, 0]);
    }
    let _ = display.conn.set_input_focus(xproto::InputFocus::PARENT, window as u32, xproto::Time::CURRENT_TIME);
    let _ = display.conn.flush();
    for _ in 0..24 {
        if foreground() == Some(window) && on_monitor(window, &monitor) {
            return true;
        }
        thread::sleep(Duration::from_millis(25));
    }
    false
}

fn on_monitor(window: isize, monitor: &Monitor) -> bool {
    client_area(window).is_some_and(|area| covers(monitor, (area.left + area.width / 2, area.top + area.height / 2)))
}

pub(super) fn restore(window: isize) -> Away {
    let away = if !is_window(window) {
        return Away::Shown;
    } else if is_minimized(window) {
        Away::Minimized
    } else if !mapped(window) {
        Away::Hidden
    } else {
        return Away::Shown;
    };
    let Some(display) = connect() else { return away };
    let _ = display.conn.map_window(window as u32);
    let _ = display.conn.flush();
    away
}

fn mapped(window: isize) -> bool {
    let Some(display) = connect() else { return false };
    visible(&display, window as u32)
}

pub(super) fn put_away(window: isize, away: Away) {
    if away == Away::Shown {
        return;
    }
    let Some(display) = connect() else { return };
    if away == Away::Hidden {
        let _ = display.conn.unmap_window(window as u32);
    } else if let Some(state) = atom(&display, "WM_CHANGE_STATE") {
        message(&display, window as u32, state, [3, 0, 0, 0, 0]);
    }
    let _ = display.conn.flush();
}

pub(super) fn resize(window: isize, area: Area) {
    place_at(window, area, None);
}

pub(super) fn post_input(_window: isize, _message: u32, _wparam: usize, _lparam: isize) {}

pub(super) fn lower(window: isize, below: Option<isize>) {
    let Some(display) = connect() else { return };
    state(&display, window as u32, false, ABOVE);
    // Fullscreen stays GPUI's switch. Clearing it here makes that switch turn it back on.
    if let Some(below) = below.map(|id| id as u32).filter(|&below| below != window as u32 && stacks_under(&display, below)) {
        let aux = ConfigureWindowAux::new().stack_mode(StackMode::BELOW).sibling(below);
        let _ = display.conn.configure_window(window as u32, &aux);
    }
    show_again(&display, window as u32);
    let _ = display.conn.flush();
}

pub(super) fn set_fullscreen(window: isize, on: bool) {
    let Some(display) = connect() else { return };
    state(&display, window as u32, on, FULLSCREEN);
    if !on {
        show_again(&display, window as u32);
    }
    let _ = display.conn.flush();
}

fn show_again(display: &Display, window: u32) {
    if !visible(display, window) {
        let _ = display.conn.map_window(window);
    }
}

fn stacks_under(display: &Display, window: u32) -> bool {
    if !visible(display, window) || transient(window) || flagged(display, window, ABOVE) || flagged(display, window, FULLSCREEN) {
        return false;
    }
    let Some(clients) = atom(display, CLIENTS) else { return false };
    windows(display, clients).contains(&window)
}

fn flagged(display: &Display, window: u32, name: &str) -> bool {
    let Some(state) = atom(display, STATE) else { return false };
    let Some(flag) = atom(display, name) else { return false };
    let Ok(cookie) = display.conn.get_property(false, window, state, AtomEnum::ATOM, 0, 16) else { return false };
    let Ok(reply) = cookie.reply() else { return false };
    words(&reply.value).any(|value| value == flag)
}

pub(super) fn monitor_of(window: isize) -> Option<Monitor> {
    let display = connect()?;
    placed(&monitors(&display), window).map(|(_, monitor)| monitor)
}

fn monitors(display: &Display) -> Vec<Monitor> {
    let Ok(reply) = display.conn.randr_get_monitors(display.root, true) else { return Vec::new() };
    let Ok(reply) = reply.reply() else { return Vec::new() };
    reply
        .monitors
        .into_iter()
        .map(|info| Monitor {
            origin: (i32::from(info.x), i32::from(info.y)),
            size: (i32::from(info.width), i32::from(info.height)),
            scale: scale(info.width, info.width_in_millimeters),
        })
        .collect()
}

fn placed(list: &[Monitor], window: isize) -> Option<(usize, Monitor)> {
    let geometry = client_area(window)?;
    let center = (geometry.left + geometry.width / 2, geometry.top + geometry.height / 2);
    list.iter().enumerate().find(|(_, monitor)| covers(monitor, center)).map(|(index, monitor)| (index, *monitor))
}

fn covers(monitor: &Monitor, point: (i32, i32)) -> bool {
    let (x, y) = monitor.origin;
    let (w, h) = monitor.size;
    point.0 >= x && point.1 >= y && point.0 < x + w && point.1 < y + h
}

fn scale(pixels: u16, mm: u32) -> f32 {
    if mm == 0 {
        return 1.;
    }
    (f32::from(pixels) / (mm as f32 / 25.4)) / 96.
}

pub(super) fn client_area(window: isize) -> Option<Area> {
    geometry_of(window as u32)
}

fn geometry_of(window: u32) -> Option<Area> {
    let display = connect()?;
    let geometry = display.conn.get_geometry(window).ok()?.reply().ok()?;
    let point = display.conn.translate_coordinates(window, display.root, 0, 0).ok()?.reply().ok()?;
    Some(Area {
        left: i32::from(point.dst_x),
        top: i32::from(point.dst_y),
        width: i32::from(geometry.width),
        height: i32::from(geometry.height),
    })
}

pub(super) fn pass_through(window: isize) {
    let Some(display) = connect() else { return };
    let _ = display.conn.xfixes_query_version(5, 0);
    let Ok(region) = display.conn.generate_id() else { return };
    if display.conn.xfixes_create_region(region, &[]).is_err() {
        return;
    }
    let _ = display.conn.xfixes_set_window_shape_region(window as u32, shape::SK::INPUT, 0, 0, region);
    let _ = display.conn.xfixes_destroy_region(region);
    let _ = display.conn.flush();
}

pub(super) fn place(window: isize, area: Area) {
    place_at(window, area, Some(true));
}

pub(super) fn show(window: isize, area: Area) {
    place_at(window, area, Some(false));
}

fn place_at(window: isize, area: Area, above: Option<bool>) {
    let Some(display) = connect() else { return };
    let mode = match above {
        Some(true) => StackMode::ABOVE,
        _ => StackMode::BELOW,
    };
    let aux = ConfigureWindowAux::new().x(area.left).y(area.top).width(area.width as u32).height(area.height as u32).stack_mode(mode);
    let _ = display.conn.configure_window(window as u32, &aux);
    let _ = display.conn.map_window(window as u32);
    if let Some(above) = above {
        state(&display, window as u32, above, ABOVE);
    }
    let _ = display.conn.flush();
}

pub(super) fn start_move(window: isize) {
    let Some(display) = connect() else { return };
    let _ = display.conn.ungrab_pointer(x11rb::CURRENT_TIME);
    let Ok(pointer) = display.conn.query_pointer(window as u32) else { return };
    let Ok(pointer) = pointer.reply() else { return };
    let Some(kind) = atom(&display, "_NET_WM_MOVERESIZE") else { return };
    message(&display, window as u32, kind, [pointer.root_x as u32, pointer.root_y as u32, 8, 1, 1]);
    let _ = display.conn.flush();
}

pub(super) fn ask_close(window: isize) {
    let Some(display) = connect() else { return };
    let Some(protocols) = atom(&display, "WM_PROTOCOLS") else { return };
    let Some(delete) = atom(&display, "WM_DELETE_WINDOW") else { return };
    let event = xproto::ClientMessageEvent::new(32, window as u32, protocols, [delete, 0, 0, 0, 0]);
    let _ = display.conn.send_event(false, window as u32, xproto::EventMask::NO_EVENT, event);
    let _ = display.conn.flush();
}

pub(super) fn hide(window: isize) {
    let Some(display) = connect() else { return };
    let _ = display.conn.unmap_window(window as u32);
    let _ = display.conn.flush();
}

pub(super) fn give_back(game: isize) {
    if !is_window(game) {
        return;
    }
    let _ = restore(game);
    let Some(display) = connect() else { return };
    if let Some(active) = atom(&display, ACTIVE) {
        message(&display, game as u32, active, [2, 0, 0, 0, 0]);
    }
    let _ = display.conn.set_input_focus(xproto::InputFocus::PARENT, game as u32, xproto::Time::CURRENT_TIME);
    let _ = display.conn.flush();
}

/// Asks the window manager to draw no frame around `window`.
pub(super) fn undecorate(window: isize) {
    let Some(display) = connect() else { return };
    if let Some(motif) = atom(&display, MOTIF) {
        let hints: [u32; 5] = [1 << 1, 0, 0, 0, 0];
        let bytes: Vec<u8> = hints.iter().flat_map(|value| value.to_ne_bytes()).collect();
        let _ = display.conn.change_property(PropMode::REPLACE, window as u32, motif, motif, 32, 5, &bytes);
    }
    if let Some(frame) = atom(&display, FRAME) {
        let zeros = [0u32; 4];
        let bytes: Vec<u8> = zeros.iter().flat_map(|value| value.to_ne_bytes()).collect();
        let _ = display.conn.change_property(PropMode::REPLACE, window as u32, frame, AtomEnum::CARDINAL, 32, 4, &bytes);
    }
    let _ = display.conn.flush();
}
