use super::{Timing, WindowEngine};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{SyncSender, TrySendError},
    },
    thread,
    time::Duration,
};

pub(crate) type StemFrame = ([f32; 2], [f32; 2]);

pub(crate) struct WindowJob {
    pub(crate) pcm: Vec<f32>,
}

pub(crate) enum WorkerMessage {
    Ready,
    Window(Result<Vec<StemFrame>, String>),
}

pub(crate) fn process_window(
    engine: &mut dyn WindowEngine,
    input: &[f32],
    window: usize,
    timing: Timing,
    previous_tail: &mut Option<Vec<StemFrame>>,
) -> Result<Vec<StemFrame>, String> {
    if input.len() != window * 2 {
        return Err("AI live window had an incomplete input".into());
    }
    let accompaniment = engine.process_window(input)?;
    if accompaniment.len() != input.len() || accompaniment.iter().any(|x| !x.is_finite()) {
        return Err("AI live window returned invalid audio".into());
    }

    let segment_start = window - timing.margin() - timing.step;
    let segment_end = window - timing.margin() + timing.crossfade;
    let mut segment = Vec::with_capacity(segment_end - segment_start);
    for frame in segment_start..segment_end {
        let accompaniment_frame = [accompaniment[frame * 2], accompaniment[frame * 2 + 1]];
        let vocal_frame = [
            input[frame * 2] - accompaniment_frame[0],
            input[frame * 2 + 1] - accompaniment_frame[1],
        ];
        segment.push((vocal_frame, accompaniment_frame));
    }
    debug_assert_eq!(segment.len(), timing.step + timing.crossfade);

    let mut ready = Vec::with_capacity(timing.step);
    if let Some(previous) = previous_tail.as_ref() {
        for i in 0..timing.crossfade {
            let weight =
                (1.0 - (std::f32::consts::PI * i as f32 / timing.crossfade as f32).cos()) * 0.5;
            let mut mixed: StemFrame = ([0.0; 2], [0.0; 2]);
            for ch in 0..2 {
                mixed.0[ch] = previous[i].0[ch] * (1.0 - weight) + segment[i].0[ch] * weight;
                mixed.1[ch] = previous[i].1[ch] * (1.0 - weight) + segment[i].1[ch] * weight;
            }
            ready.push(mixed);
        }
        ready.extend_from_slice(&segment[timing.crossfade..timing.step]);
    } else {
        ready.extend_from_slice(&segment[..timing.step]);
    }
    *previous_tail = Some(segment[timing.step..].to_vec());
    Ok(ready)
}

pub(crate) fn send(
    sender: &SyncSender<WorkerMessage>,
    mut value: WorkerMessage,
    cancel: &AtomicBool,
) -> bool {
    while !cancel.load(Ordering::Acquire) {
        match sender.try_send(value) {
            Ok(()) => return true,
            Err(TrySendError::Disconnected(_)) => return false,
            Err(TrySendError::Full(v)) => {
                value = v;
                thread::sleep(Duration::from_millis(1));
            }
        }
    }
    false
}
