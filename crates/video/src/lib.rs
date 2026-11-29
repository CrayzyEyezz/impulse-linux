//! Short MP4 clips decoded to NV12 textures on the window's D3D11 device. Data only, no UI. Windows only.

#[cfg(windows)]
mod decoder;
#[cfg(windows)]
mod gpu;
#[cfg(not(windows))]
mod linux;
#[cfg(windows)]
mod playback;
#[cfg(windows)]
mod reader;
#[cfg(windows)]
mod runtime;

#[cfg(windows)]
use std::time::Duration;

#[cfg(windows)]
pub use gpu::Texture;
#[cfg(not(windows))]
pub use linux::{Frame, ID3D11Device, ID3D11Texture2D, Playback, Texture, Timed};
#[cfg(windows)]
pub use playback::{Playback, Timed};
#[cfg(windows)]
pub use windows::Win32::Graphics::Direct3D11::ID3D11Device;

#[cfg(windows)]
pub struct Frame {
    /// NV12, the picture's own size; back to the decoder once the frame is dropped.
    pub texture: Texture,
    pub width: u32,
    pub height: u32,
    /// From the start of the playback; it keeps growing across loops.
    pub at: Duration,
}

#[cfg(windows)]
impl Timed for Frame {
    fn at(&self) -> Duration {
        self.at
    }
}
