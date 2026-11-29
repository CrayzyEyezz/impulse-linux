use std::io;

#[allow(non_camel_case_types, reason = "matches the Windows modifier type")]
pub(crate) type HOT_KEY_MODIFIERS = u32;

pub(crate) const MOD_ALT: HOT_KEY_MODIFIERS = 0x0001;
pub(crate) const MOD_CONTROL: HOT_KEY_MODIFIERS = 0x0002;
pub(crate) const MOD_SHIFT: HOT_KEY_MODIFIERS = 0x0004;
pub(crate) const MOD_WIN: HOT_KEY_MODIFIERS = 0x0008;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stroke {
    pub vk: u8,
    pub down: bool,
    pub repeat: bool,
    pub held: bool,
    pub scan: u16,
}

pub struct Hook;

impl Hook {
    pub fn start(_mouse: bool, _handler: impl FnMut(Stroke) -> bool + Send + 'static) -> io::Result<Self> {
        Ok(Self)
    }

    pub fn set_mouse(&self, _on: bool) -> io::Result<()> {
        Ok(())
    }
}

pub fn caps_lock() -> bool {
    false
}

pub fn foreground_pid() -> u32 {
    0
}
