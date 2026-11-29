use anyhow::{Context, Result, anyhow};
use model::{Canvas, Failure, FailureKind, Process, Ref};

use crate::{catalog::Marks, folder::Setting};

pub fn enter(marks: &Marks, _folder: &Setting, game: &Ref, _process: &Process) -> Result<Canvas> {
    let marked = marks.of(game.id()).overlay;
    Err(anyhow!("Wand's overlay for {game} is unavailable on Linux (marked: {marked})")).context(Failure::new(FailureKind::Unsupported))
}
