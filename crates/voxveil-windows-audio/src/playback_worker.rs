use std::collections::VecDeque;
#[cfg(windows)]
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex,
    mpsc::{Receiver, TryRecvError},
};
use std::thread;
use std::time::Duration;

use voxveil_audio_core::AudioProcessor;
use voxveil_dsp::ClassicEngine;
use voxveil_media::{MAX_READ_FRAMES, MediaDecoder};
use voxveil_types::{
    AudioPlaybackSnapshot as OwnedPlaybackSnapshot, AudioPlaybackStatus as PlaybackStatus,
    ClassicSuppressionProfile, VocalLevel,
};

#[cfg(windows)]
use super::playback_output::WasapiOutput;
#[cfg(windows)]
use crate::device::EndpointDescriptor;
use crate::playback_contract::{
    MAX_QUEUE_FRAMES, PLAYBACK_DECODE_FRAMES, PlaybackCommand, PlaybackOutput, set_playback_state,
};

#[cfg(windows)]
pub(super) fn run_playback_worker(
    path: PathBuf,
    endpoint: EndpointDescriptor,
    initial_vocal_level: u8,
    initial_profile: ClassicSuppressionProfile,
    commands: Receiver<PlaybackCommand>,
    state: Arc<Mutex<OwnedPlaybackSnapshot>>,
) -> Result<(), String> {
    let decoder = MediaDecoder::open(&path).map_err(|error| error.to_string())?;
    let output = WasapiOutput::open(&endpoint, decoder.info().sample_rate)?;
    run_playback(
        decoder,
        output,
        initial_vocal_level,
        initial_profile,
        commands,
        state,
    )
}

fn run_playback(
    mut decoder: MediaDecoder,
    mut output: impl PlaybackOutput,
    initial_vocal_level: u8,
    initial_profile: ClassicSuppressionProfile,
    commands: Receiver<PlaybackCommand>,
    state: Arc<Mutex<OwnedPlaybackSnapshot>>,
) -> Result<(), String> {
    let info = decoder.info();
    let mut processor = new_processor(info.sample_rate, initial_vocal_level, initial_profile)?;
    let mut current_vocal_level = initial_vocal_level;
    let mut current_profile = initial_profile;
    let mut queue = VecDeque::<u8>::with_capacity(MAX_QUEUE_FRAMES * 8);
    let mut pcm = Vec::<f32>::with_capacity(PLAYBACK_DECODE_FRAMES * 2);
    let mut status = PlaybackStatus::Playing;
    // At EOF, track silence still to feed and silence already fed. The PCM buffer and
    // render queue keep their original fixed caps even for the 8,191-frame DSP tail.
    let mut tail: Option<(usize, usize)> = None;

    output.start()?;
    set_playback_state(&state, |snapshot| {
        snapshot.status = PlaybackStatus::Playing;
        snapshot.sample_rate = Some(info.sample_rate);
        snapshot.total_frames = info.total_frames;
        snapshot.position_frames = 0;
        snapshot.error = None;
    });

    let result = (|| -> Result<(), String> {
        'playback: loop {
            loop {
                let command = if status == PlaybackStatus::Playing {
                    commands.try_recv()
                } else {
                    commands.recv().map_err(|_| TryRecvError::Disconnected)
                };
                match command {
                    Ok(PlaybackCommand::Stop) => break 'playback Ok(()),
                    Ok(PlaybackCommand::Pause) if status == PlaybackStatus::Playing => {
                        output.stop()?;
                        status = PlaybackStatus::Paused;
                        set_playback_state(&state, |snapshot| snapshot.status = status);
                    }
                    Ok(PlaybackCommand::Resume) if status == PlaybackStatus::Paused => {
                        output.start()?;
                        status = PlaybackStatus::Playing;
                        set_playback_state(&state, |snapshot| snapshot.status = status);
                    }
                    Ok(PlaybackCommand::Seek(frame)) => {
                        let total = info.total_frames.unwrap_or(frame);
                        let target = frame.min(total);
                        let resume_after_seek = status != PlaybackStatus::Paused;
                        if status == PlaybackStatus::Playing {
                            output.stop()?;
                            status = PlaybackStatus::Paused;
                        }
                        output.reset()?;
                        queue.clear();
                        processor =
                            new_processor(info.sample_rate, current_vocal_level, current_profile)?;
                        let actual = decoder.seek(target).map_err(|error| error.to_string())?;
                        tail = None;
                        if resume_after_seek {
                            output.start()?;
                            status = PlaybackStatus::Playing;
                        }
                        set_playback_state(&state, |snapshot| {
                            snapshot.position_frames = actual;
                            snapshot.status = status;
                            snapshot.error = None;
                        });
                    }
                    Ok(PlaybackCommand::SetVocalLevel(value)) => {
                        current_vocal_level = value.min(100);
                        let level = VocalLevel::new(current_vocal_level as f32 / 100.0)
                            .map_err(str::to_string)?;
                        processor.set_vocal_level(level);
                    }
                    Ok(PlaybackCommand::SetProfile(profile)) => {
                        current_profile = profile;
                        if tail.is_none() {
                            processor.set_profile(profile);
                        }
                    }
                    Ok(_) => {}
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => break 'playback Ok(()),
                }
            }

            let queued_frames = queue.len() / 8;
            if tail.is_none() && queued_frames < MAX_QUEUE_FRAMES - PLAYBACK_DECODE_FRAMES {
                let frames = decoder
                    .read_frames(PLAYBACK_DECODE_FRAMES.min(MAX_READ_FRAMES), &mut pcm)
                    .map_err(|error| error.to_string())?;
                if frames > 0 {
                    processor.process_stereo_interleaved(&mut pcm);
                    enqueue_processed(&mut queue, &pcm)?;
                } else {
                    tail = Some((processor.drain_latency_frames(), 0));
                }
            }
            if let Some((remaining, fed)) = &mut tail {
                while *remaining > 0 && queue.len() / 8 < MAX_QUEUE_FRAMES {
                    let room = MAX_QUEUE_FRAMES - queue.len() / 8;
                    let frames = (*remaining).min(room).min(PLAYBACK_DECODE_FRAMES);
                    pcm.clear();
                    pcm.resize(frames * 2, 0.0);
                    processor.process_stereo_interleaved(&mut pcm);
                    enqueue_processed(&mut queue, &pcm)?;
                    *remaining -= frames;
                    *fed += frames;
                }
            }

            let source_eof = tail.is_some_and(|(remaining, _)| remaining == 0);
            let device_pending = output.render(&mut queue, source_eof)?;
            let queued_after_write = (queue.len() / 8) as u64;
            let audible_position = decoder
                .position_frames()
                .saturating_add(tail.map_or(0, |(_, fed)| fed as u64))
                .saturating_sub(queued_after_write)
                .saturating_sub(device_pending)
                .saturating_sub(processor.latency_frames() as u64);
            set_playback_state(&state, |snapshot| {
                snapshot.position_frames = info
                    .total_frames
                    .map_or(audible_position, |total| audible_position.min(total));
            });

            if source_eof && queue.is_empty() && device_pending == 0 {
                output.stop()?;
                status = PlaybackStatus::Ended;
                set_playback_state(&state, |snapshot| {
                    snapshot.status = status;
                    snapshot.position_frames =
                        info.total_frames.unwrap_or(decoder.position_frames());
                });
            } else {
                thread::sleep(Duration::from_millis(2));
            }
        }
    })();

    let stop_result = if status == PlaybackStatus::Playing {
        output.stop()
    } else {
        Ok(())
    };
    match (result, stop_result) {
        (Err(error), _) => Err(error),
        (Ok(()), Err(error)) => Err(error),
        (Ok(()), Ok(())) => Ok(()),
    }
}

fn new_processor(
    sample_rate: u32,
    vocal_level: u8,
    profile: ClassicSuppressionProfile,
) -> Result<ClassicEngine, String> {
    let level = VocalLevel::new(vocal_level.min(100) as f32 / 100.0).map_err(str::to_string)?;
    Ok(ClassicEngine::new(sample_rate, level, profile))
}

pub(super) fn enqueue_processed(queue: &mut VecDeque<u8>, pcm: &[f32]) -> Result<(), String> {
    if pcm.len() % 2 != 0 {
        return Err("processed audio buffer ended between stereo frames".into());
    }
    let bytes = pcm
        .len()
        .checked_mul(std::mem::size_of::<f32>())
        .ok_or_else(|| "processed audio buffer size overflow".to_string())?;
    let max_bytes = MAX_QUEUE_FRAMES * 8;
    if queue
        .len()
        .checked_add(bytes)
        .is_none_or(|total| total > max_bytes)
    {
        return Err("local playback exceeded the bounded output buffer".into());
    }
    for sample in pcm {
        queue.extend(sample.to_le_bytes());
    }
    Ok(())
}

#[cfg(test)]
#[path = "playback_worker_tests.rs"]
mod tests;
