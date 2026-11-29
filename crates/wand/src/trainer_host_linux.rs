use std::path::Path;

use anyhow::{Context, Result, anyhow};
use model::{Failure, FailureKind, Process};

pub struct TrainerHost {
    pub process: Process,
}

impl TrainerHost {
    pub fn start(_exe: &Path, _game: &Process) -> Result<Self> {
        Err(anyhow!("Wand's external trainer host is unavailable on Linux")).context(Failure::new(FailureKind::Unsupported))
    }
}
