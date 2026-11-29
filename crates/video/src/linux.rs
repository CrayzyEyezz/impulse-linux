use std::{
    path::Path,
    sync::mpsc::{self, Receiver},
    time::Duration,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ID3D11Device;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ID3D11Texture2D;

#[derive(Debug)]
pub struct Texture {
    texture: Option<ID3D11Texture2D>,
}

impl Texture {
    pub fn get(&self) -> &ID3D11Texture2D {
        self.texture.as_ref().expect("only a drop takes it")
    }
}

pub struct Frame {
    pub texture: Texture,
    pub width: u32,
    pub height: u32,
    pub at: Duration,
}

pub trait Timed {
    fn at(&self) -> Duration;
}

impl Timed for Frame {
    fn at(&self) -> Duration {
        self.at
    }
}

pub struct Playback<F = Frame> {
    frames: Receiver<F>,
    held: Option<F>,
}

impl Playback {
    pub fn start(_file: &Path, _device: &ID3D11Device) -> anyhow::Result<Playback> {
        let (tx, frames) = mpsc::channel();
        drop(tx);
        Ok(Playback::new(frames))
    }
}

impl<F: Timed> Playback<F> {
    fn new(frames: Receiver<F>) -> Self {
        Playback { frames, held: None }
    }

    pub fn frame(&mut self, elapsed: Duration) -> Option<F> {
        let mut newest = None;
        while let Some(next) = self.held.take().or_else(|| self.frames.try_recv().ok()) {
            if next.at() > elapsed {
                self.held = Some(next);
                break;
            }
            newest = Some(next);
        }
        newest
    }

    pub fn next_due(&self) -> Option<Duration> {
        self.held.as_ref().map(Timed::at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{SyncSender, sync_channel};

    struct Due(Duration);

    impl Timed for Due {
        fn at(&self) -> Duration {
            self.0
        }
    }

    fn playback(times: &[u64]) -> (Playback<Due>, SyncSender<Due>) {
        let (tx, rx) = sync_channel(8);
        for &ms in times {
            tx.send(Due(Duration::from_millis(ms))).unwrap();
        }
        (Playback::new(rx), tx)
    }

    fn at(frame: Option<Due>) -> Option<u128> {
        frame.map(|f| f.0.as_millis())
    }

    #[test]
    fn picks_the_newest_due_frame() {
        let (mut playback, _tx) = playback(&[0, 40, 80, 120]);
        assert_eq!(at(playback.frame(Duration::from_millis(100))), Some(80));
    }

    #[test]
    fn keeps_the_frame_not_due_yet() {
        let (mut playback, _tx) = playback(&[0, 40, 80, 120]);
        playback.frame(Duration::from_millis(100));
        assert_eq!(playback.next_due(), Some(Duration::from_millis(120)));
        assert_eq!(at(playback.frame(Duration::from_millis(110))), None);
        assert_eq!(at(playback.frame(Duration::from_millis(125))), Some(120));
        assert_eq!(at(playback.frame(Duration::from_millis(500))), None);
    }

    #[test]
    fn sees_frames_that_arrive_later() {
        let (mut playback, tx) = playback(&[]);
        assert_eq!(at(playback.frame(Duration::from_secs(1))), None);
        tx.send(Due(Duration::from_millis(10))).unwrap();
        assert_eq!(at(playback.frame(Duration::from_secs(1))), Some(10));
    }

    #[test]
    fn survives_a_finished_decoder() {
        let (mut playback, tx) = playback(&[0]);
        drop(tx);
        assert_eq!(at(playback.frame(Duration::from_secs(1))), Some(0));
        assert_eq!(at(playback.frame(Duration::from_secs(2))), None);
    }
}
