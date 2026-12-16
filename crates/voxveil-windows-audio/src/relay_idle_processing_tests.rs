use super::*;
use crate::{
    relay_buffer::{FRAME_BYTES, MAX_CAPTURE_FRAMES, RelayBuffer},
    relay_idle::IdleCapture,
};
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use voxveil_ai::live::WindowEngine;

struct Delayed {
    processed: Arc<AtomicUsize>,
}
impl WindowEngine for Delayed {
    fn window_frames(&self) -> usize {
        64
    }

    fn process_window(&mut self, input: &[f32]) -> Result<Vec<f32>, String> {
        self.processed.fetch_add(input.len() / 2, Ordering::Release);
        Ok(input.iter().map(|sample| sample * 0.25).collect())
    }
}

fn short_clips_survive_packetless_silence(ai: bool) {
    let rate = 100;
    let mut processor = RelayProcessor::new(
        rate,
        100,
        ClassicSuppressionProfile::default(),
        crate::RelayAiOptions::default(),
    );
    let processed = Arc::new(AtomicUsize::new(0));
    if ai {
        processor.ai = Some(LiveAi::with_engine(
            rate,
            Box::new(Delayed {
                processed: Arc::clone(&processed),
            }),
        ));
        processor.status = SystemAiStatus::Buffering;
    }
    let mut queue = RelayBuffer::new(10, rate);
    let mut device = VecDeque::from(vec![0.0; 10]);
    let start = Instant::now();
    let mut idle = IdleCapture::new(start);
    let mut buffer = vec![0; MAX_CAPTURE_FRAMES * FRAME_BYTES];
    let mut output = Vec::new();
    for frame in 0..3000 {
        let now = start + Duration::from_millis(frame * 10);
        if frame == 0 || frame == 1500 {
            assert_eq!(idle.captured(now), frame != 0);
            let mut pcm: Vec<u8> = [0.5f32, -0.5, 0.25, -0.25]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect();
            processor.process(&mut pcm, false).unwrap();
            queue.push_capture(&pcm);
        }
        output.push(device.pop_front().unwrap());
        processor
            .fill_idle(&mut idle, now, &mut queue, 9, true, &mut buffer)
            .unwrap();
        if ai {
            std::thread::sleep(Duration::from_micros(500));
            assert_ne!(processor.status, SystemAiStatus::FellBehind);
        }
        let bytes = queue.render_queue();
        let sample = if bytes.is_empty() {
            0.0
        } else {
            let frame: Vec<u8> = bytes.drain(..FRAME_BYTES).collect();
            f32::from_le_bytes(frame[..4].try_into().unwrap())
        };
        device.push_back(sample);
    }
    let audible: Vec<(usize, f32)> = output
        .into_iter()
        .enumerate()
        .filter(|(_, sample)| sample.abs() > 0.01)
        .collect();
    assert_eq!(
        audible.len(),
        4,
        "both two-frame clips must play completely"
    );
    for (i, (_, sample)) in audible.iter().enumerate() {
        assert!((sample - [0.5, 0.25][i % 2]).abs() < 1e-5);
    }
    assert_eq!(
        audible[2].0 - audible[0].0,
        1500,
        "resuming must not duplicate idle silence"
    );
    if ai {
        assert!(
            (20..80).contains(&audible[0].0),
            "first AI clip starts near the scaled fixed delay, got {}",
            audible[0].0
        );
    }
}

#[test]
fn short_ai_clips_play_at_fixed_delay_during_idle_and_after_resume() {
    short_clips_survive_packetless_silence(true);
}

#[test]
fn idle_silence_also_flushes_the_dsp_tail() {
    short_clips_survive_packetless_silence(false);
}

#[test]
fn idle_top_up_is_bounded_and_does_not_change_the_reserve_target() {
    let mut queue = RelayBuffer::new(4800, 48000);
    assert_eq!(queue.idle_fill_frames(4800), 0);
    queue.render_queue().clear();
    assert_eq!(queue.idle_fill_frames(0), MAX_CAPTURE_FRAMES);
}

#[test]
fn classic_isolation_uses_the_separator_through_the_real_relay_pcm_path() {
    use voxveil_audio_core::AudioProcessor;
    use voxveil_types::ClassicSuppressionProfile as Profile;

    for (rate, expected_latency) in [(44_100, 4_095), (48_000, 4_095), (96_000, 8_191)] {
        let mut processor = RelayProcessor::new(rate, 100, Profile::Isolation, Default::default());
        assert_eq!(
            processor.runtime_state(),
            crate::relay_engine::RelayRuntimeState::Running
        );
        assert_eq!(
            processor.dsp.latency_frames(),
            expected_latency,
            "{rate} Hz"
        );
        let mut warmup = vec![0; (expected_latency + 1) * 2 * FRAME_BYTES];
        processor.process(&mut warmup, true).unwrap();
        let mut impulse: Vec<u8> = [0.5f32, -0.5]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
        processor.process(&mut impulse, false).unwrap();
        assert!(impulse.iter().all(|byte| *byte == 0));
        let mut remainder = vec![0; expected_latency * FRAME_BYTES];
        for chunk in remainder.chunks_mut(256 * FRAME_BYTES) {
            chunk.fill(255); // WASAPI's silent flag, not the incoming bytes, must supply silence.
            processor.process(chunk, true).unwrap();
        }
        let last = (expected_latency - 1) * FRAME_BYTES;
        assert!(
            remainder[..last]
                .chunks_exact(4)
                .all(|v| f32::from_le_bytes(v.try_into().unwrap()).abs() < 1.0e-6)
        );
        assert!(
            (f32::from_le_bytes(remainder[last..last + 4].try_into().unwrap()) - 0.5).abs()
                < 1.0e-5
        );
    }
}

#[test]
fn an_ai_relay_request_keeps_the_existing_low_delay_classic_fallback() {
    use voxveil_audio_core::AudioProcessor;
    use voxveil_types::{ClassicSuppressionProfile as Profile, ProcessingEngineKind};

    let options = crate::RelayAiOptions {
        engine: ProcessingEngineKind::Ai,
        ..Default::default()
    };
    let mut processor = RelayProcessor::new(48_000, 0, Profile::Balanced, options);
    processor.set_profile(Profile::Isolation);
    let mut audio = vec![0; 12_000 * FRAME_BYTES];
    processor.process(&mut audio, true).unwrap();
    assert_eq!(processor.dsp.latency_frames(), 511);
}
