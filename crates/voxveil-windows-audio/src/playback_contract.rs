use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use voxveil_types::{AudioPlaybackSnapshot, ClassicSuppressionProfile};

pub(crate) const PLAYBACK_DECODE_FRAMES: usize = 2_048;
pub(crate) const MAX_QUEUE_FRAMES: usize = 8_192;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PlaybackCommand {
    Pause,
    Resume,
    Seek(u64),
    Stop,
    SetVocalLevel(u8),
    SetProfile(ClassicSuppressionProfile),
}

pub(crate) trait PlaybackOutput {
    fn start(&mut self) -> Result<(), String>;
    fn stop(&mut self) -> Result<(), String>;
    fn reset(&mut self) -> Result<(), String>;
    fn render(&mut self, queue: &mut VecDeque<u8>, source_eof: bool) -> Result<u64, String>;
}

pub(crate) fn set_playback_state(
    state: &Arc<Mutex<AudioPlaybackSnapshot>>,
    update: impl FnOnce(&mut AudioPlaybackSnapshot),
) {
    let mut snapshot = match state.lock() {
        Ok(snapshot) => snapshot,
        Err(poisoned) => poisoned.into_inner(),
    };
    update(&mut snapshot);
}
