use std::sync::{
    mpsc::{Receiver, TryRecvError},
    Arc, Mutex,
};
use std::time::Duration;

use voxveil_types::{ClassicSuppressionProfile, SystemAiStatus};
use wasapi::{Device, DeviceEnumerator, Direction, SampleType, StreamMode};

use crate::relay_buffer::{
    CaptureTimeline, RelayBuffer, RenderClock, DEVICE_BUFFER_MS, FRAME_BYTES, MAX_CAPTURE_FRAMES,
    MAX_KNOWN_CAPTURE_GAP_FRAMES,
};
use crate::relay_engine::{RelayCommand, RelayRuntimeState, RelaySpec};
use crate::relay_idle::IdleCapture;
use crate::relay_processing::RelayProcessor;

const MAX_PACKETS_PER_TICK: usize = 16;

struct ComGuard;

impl Drop for ComGuard {
    fn drop(&mut self) {
        wasapi::deinitialize();
    }
}

fn relay_format_supported(channels: u16, bits: u16, is_float: bool) -> bool {
    channels == 2 && bits == 32 && is_float
}

fn capture_packet_within_bound(frames: usize) -> bool {
    frames <= MAX_CAPTURE_FRAMES
}

fn set_state(state: &Arc<Mutex<RelayRuntimeState>>, next: RelayRuntimeState) {
    if let Ok(mut state) = state.lock() {
        *state = next;
    }
}

fn active_render_device_by_id(
    enumerator: &DeviceEnumerator,
    wanted_id: &str,
) -> Result<Device, String> {
    let collection = enumerator
        .get_device_collection(&Direction::Render)
        .map_err(|error| error.to_string())?;

    for device in &collection {
        let device = device.map_err(|error| error.to_string())?;
        let id = device.get_id().map_err(|error| error.to_string())?;
        if id == wanted_id {
            return Ok(device);
        }
    }

    Err(format!("active render endpoint not found: {wanted_id}"))
}

pub(crate) fn run_relay_worker_with_profile(
    spec: RelaySpec,
    initial_vocal_level: u8,
    initial_profile: ClassicSuppressionProfile,
    ai: crate::RelayAiOptions,
    control_rx: Receiver<RelayCommand>,
    state: Arc<Mutex<RelayRuntimeState>>,
) -> Result<(), String> {
    let result = run_relay_worker_inner(
        spec,
        initial_vocal_level,
        initial_profile,
        ai,
        control_rx,
        &state,
    );
    match &result {
        Ok(()) => set_state(&state, RelayRuntimeState::Stopped),
        Err(error) => set_state(&state, RelayRuntimeState::Faulted(error.clone())),
    }
    result
}

fn run_relay_worker_inner(
    spec: RelaySpec,
    initial_vocal_level: u8,
    initial_profile: ClassicSuppressionProfile,
    ai: crate::RelayAiOptions,
    control_rx: Receiver<RelayCommand>,
    state: &Arc<Mutex<RelayRuntimeState>>,
) -> Result<(), String> {
    wasapi::initialize_mta()
        .ok()
        .map_err(|error| error.to_string())?;
    let _com = ComGuard;

    let enumerator = DeviceEnumerator::new().map_err(|error| error.to_string())?;
    let source_device = active_render_device_by_id(&enumerator, &spec.source_endpoint_id)?;
    let physical_device =
        active_render_device_by_id(&enumerator, &spec.physical_output_endpoint_id)?;

    let mut capture_client = source_device
        .get_iaudioclient()
        .map_err(|error| error.to_string())?;
    let source_format = capture_client
        .get_mixformat()
        .map_err(|error| error.to_string())?;
    let sample_type = source_format
        .get_subformat()
        .map_err(|error| error.to_string())?;
    if !relay_format_supported(
        source_format.get_nchannels(),
        source_format.get_bitspersample(),
        sample_type == SampleType::Float,
    ) || source_format.get_blockalign() as usize != FRAME_BYTES
    {
        return Err(
            "The Windows source output shared format must be stereo 32-bit float. Select that format in Windows Sound device properties or choose another spare output".into(),
        );
    }

    let capture_mode = StreamMode::PollingShared {
        autoconvert: false,
        buffer_duration_hns: DEVICE_BUFFER_MS as i64 * 10_000,
    };
    capture_client
        .initialize_client(&source_format, &Direction::Capture, &capture_mode)
        .map_err(|error| error.to_string())?;
    let capture = capture_client
        .get_audiocaptureclient()
        .map_err(|error| error.to_string())?;

    let mut render_client = physical_device
        .get_iaudioclient()
        .map_err(|error| error.to_string())?;
    let render_mode = StreamMode::PollingShared {
        autoconvert: true,
        buffer_duration_hns: DEVICE_BUFFER_MS as i64 * 10_000,
    };
    render_client
        .initialize_client(&source_format, &Direction::Render, &render_mode)
        .map_err(|error| error.to_string())?;
    let render = render_client
        .get_audiorenderclient()
        .map_err(|error| error.to_string())?;
    let render_clock = RenderClock::new(&render_client);
    let render_capacity = render_client
        .get_buffer_size()
        .map_err(|error| error.to_string())? as usize;
    let sample_rate = source_format.get_samplespersec();
    let mut queue = RelayBuffer::new(render_capacity, sample_rate);
    let mut capture_buffer = vec![0_u8; MAX_CAPTURE_FRAMES * FRAME_BYTES];
    let mut gap_buffer = vec![0_u8; MAX_KNOWN_CAPTURE_GAP_FRAMES * FRAME_BYTES];
    let mut processor = RelayProcessor::new(sample_rate, initial_vocal_level, initial_profile, ai);

    render
        .write_to_device(
            render_capacity,
            &vec![0; render_capacity * FRAME_BYTES],
            None,
        )
        .map_err(|error| error.to_string())?;
    render_client
        .start_stream()
        .map_err(|error| error.to_string())?;
    if let Err(error) = capture_client.start_stream() {
        let _ = render_client.stop_stream();
        return Err(error.to_string());
    }

    let mut timeline = CaptureTimeline::default();
    let mut idle = IdleCapture::new(std::time::Instant::now());
    set_state(state, processor.runtime_state());

    let loop_result: Result<(), String> = 'relay: loop {
        loop {
            match control_rx.try_recv() {
                Ok(RelayCommand::SetVocalLevel(value)) => {
                    processor.set_level(value);
                }
                Ok(RelayCommand::SetSuppressionProfile(profile)) => {
                    processor.set_profile(profile);
                }
                Ok(RelayCommand::Stop) => break 'relay Ok(()),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break 'relay Ok(()),
            }
        }

        let mut capture_drained = false;
        let mut captured_frames = 0;
        for _ in 0..MAX_PACKETS_PER_TICK {
            let frame_count = match capture.get_next_packet_size() {
                Ok(Some(frames)) if frames > 0 => frames as usize,
                Ok(_) => {
                    capture_drained = true;
                    break;
                }
                Err(error) => break 'relay Err(error.to_string()),
            };
            if !capture_packet_within_bound(frame_count) {
                break 'relay Err(format!(
                    "relay capture packet exceeded bounded buffer: {frame_count} frames"
                ));
            }
            let bytes = frame_count * FRAME_BYTES;
            let (read_frames, info) = match capture.read_from_device(&mut capture_buffer[..bytes]) {
                Ok(value) => value,
                Err(error) => break 'relay Err(error.to_string()),
            };
            let read_frames = read_frames as usize;
            if read_frames > frame_count {
                break 'relay Err(
                    "WASAPI capture returned more frames than the announced packet".into(),
                );
            }
            if read_frames == 0 {
                capture_drained = true;
                break;
            }
            let update = processor.capture_packet(
                &mut timeline,
                info.index,
                read_frames,
                info.flags.data_discontinuity,
                info.flags.timestamp_error,
                idle.captured(std::time::Instant::now()),
            );
            let gap = update.gap;
            let overlap = update.overlap.min(read_frames);
            if update.reset_clock {
                queue.reset_drift();
            } else {
                queue.observe_clocks(info.index, info.timestamp, || render_clock.position());
            }
            for buffer in
                gap_buffer[..gap * FRAME_BYTES].chunks_mut(MAX_CAPTURE_FRAMES * FRAME_BYTES)
            {
                if let Err(error) = processor.process(buffer, true) {
                    break 'relay Err(error.to_string());
                }
                queue.push_capture(buffer);
            }
            let buffer = &mut capture_buffer[overlap * FRAME_BYTES..read_frames * FRAME_BYTES];
            if !buffer.is_empty() {
                if let Err(error) = processor.process(buffer, info.flags.silent) {
                    break 'relay Err(error.to_string());
                }
                queue.push_capture(buffer);
            }
            captured_frames += read_frames - overlap;
        }

        if processor.status != SystemAiStatus::Off {
            set_state(state, RelayRuntimeState::Ai(processor.status));
        }

        let writable = match render_client.get_available_space_in_frames() {
            Ok(frames) => frames as usize,
            Err(error) => break Err(error.to_string()),
        };
        if let Err(error) = processor.fill_idle(
            &mut idle,
            std::time::Instant::now(),
            &mut queue,
            render_capacity - writable,
            capture_drained,
            &mut gap_buffer,
        ) {
            break Err(error);
        }
        queue.balance(render_capacity - writable, captured_frames);
        let frames_to_write = writable.min(queue.queued_frames());
        if frames_to_write > 0 {
            if let Err(error) =
                render.write_to_device_from_deque(frames_to_write, queue.render_queue(), None)
            {
                break Err(error.to_string());
            }
        }

        if capture_drained {
            std::thread::sleep(Duration::from_millis(1));
        }
    };

    let capture_stop = capture_client
        .stop_stream()
        .map_err(|error| error.to_string());
    let render_stop = render_client
        .stop_stream()
        .map_err(|error| error.to_string());

    loop_result?;
    capture_stop?;
    render_stop?;
    Ok(())
}

#[cfg(test)]
#[path = "wasapi_relay_tests.rs"]
mod tests;
