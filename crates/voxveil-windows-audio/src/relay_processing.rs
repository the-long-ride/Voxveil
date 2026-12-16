use crate::sample::process_capture_f32le_stereo;
use std::sync::{Arc, Condvar, Mutex};
use voxveil_ai::{
    WindowedAi,
    live::{LiveAi, LiveError, SharedWindowEngine, WindowEngine},
    player::AiPlaybackConfig,
};
use voxveil_dsp::ClassicEngine;
use voxveil_types::{ClassicSuppressionProfile, ProcessingEngineKind, SystemAiStatus, VocalLevel};

struct SharedAiLoad {
    config: AiPlaybackConfig,
    rate: u32,
    state: Mutex<Option<Result<SharedWindowEngine, String>>>,
    ready: Condvar,
}

impl SharedAiLoad {
    fn start(config: AiPlaybackConfig, rate: u32) -> Arc<Self> {
        let shared = Arc::new(Self {
            config,
            rate,
            state: Mutex::new(None),
            ready: Condvar::new(),
        });
        Self::spawn_load(&shared);
        shared
    }

    fn spawn_load(shared: &Arc<Self>) {
        let loading = Arc::clone(shared);
        let config = shared.config.clone();
        let rate = shared.rate;
        std::thread::spawn(move || {
            let result = WindowedAi::load(config.model, rate, &config.directory, &config.runtime)
                .map(SharedWindowEngine::new)
                .map_err(|e| format!("AI runtime/model load failed: {e:?}"));
            if let Ok(mut state) = loading.state.lock() {
                *state = Some(result);
                loading.ready.notify_all();
            }
        });
    }

    fn is_ready(&self) -> bool {
        self.state
            .lock()
            .map(|state| matches!(&*state, Some(Ok(_))))
            .unwrap_or(false)
    }

    fn wait_ready(self: &Arc<Self>) -> Result<SharedWindowEngine, String> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| "AI model load state was poisoned".to_string())?;
        loop {
            match state.as_ref() {
                Some(Ok(engine)) => return Ok(engine.clone()),
                Some(Err(error)) => {
                    let error = error.clone();
                    *state = None;
                    drop(state);
                    Self::spawn_load(self);
                    return Err(error);
                }
                None => {
                    state = self
                        .ready
                        .wait(state)
                        .map_err(|_| "AI model load state was poisoned".to_string())?;
                }
            }
        }
    }
}

pub(crate) struct RelayProcessor {
    dsp: ClassicEngine,
    preserve_ai_fallback: bool,
    ai: Option<LiveAi>,
    ai_factory: Option<Box<dyn Fn() -> LiveAi + Send>>,
    pub status: SystemAiStatus,
    level: u8,
    last: [f32; 2],
    fade: usize,
    log_path: Option<std::path::PathBuf>,
}
impl RelayProcessor {
    pub fn fill_idle(
        &mut self,
        idle: &mut crate::relay_idle::IdleCapture,
        now: std::time::Instant,
        queue: &mut crate::relay_buffer::RelayBuffer,
        padding: usize,
        drained: bool,
        buffer: &mut [u8],
    ) -> Result<usize, String> {
        let frames = idle.frames_due(now, drained, queue.idle_fill_frames(padding));
        if frames != 0 {
            let buffer = &mut buffer[..frames * crate::relay_buffer::FRAME_BYTES];
            self.process(buffer, true)?;
            queue.push_capture(buffer);
            queue.reset_drift();
        }
        Ok(frames)
    }
    pub fn runtime_state(&self) -> crate::relay_engine::RelayRuntimeState {
        if self.status == SystemAiStatus::Off {
            crate::relay_engine::RelayRuntimeState::Running
        } else {
            crate::relay_engine::RelayRuntimeState::Ai(self.status)
        }
    }
    pub fn new(
        rate: u32,
        level: u8,
        profile: ClassicSuppressionProfile,
        options: crate::RelayAiOptions,
    ) -> Self {
        let preserve_ai_fallback =
            options.config.is_some() || options.engine == ProcessingEngineKind::Ai;
        let ai_factory = options.config.map(|config| {
            let window = config.model.latency_frames(rate);
            let shared = SharedAiLoad::start(config, rate);
            Box::new(move || {
                let ready = shared.is_ready();
                let loading = Arc::clone(&shared);
                LiveAi::production_with_loader(rate, window, ready, move || {
                    loading
                        .wait_ready()
                        .map(|engine| Box::new(engine) as Box<dyn WindowEngine>)
                })
            }) as Box<dyn Fn() -> LiveAi + Send>
        });
        let ai = ai_factory.as_ref().map(|start| start());
        let status = if ai.is_some() {
            SystemAiStatus::Buffering
        } else {
            SystemAiStatus::Off
        };
        Self {
            dsp: ClassicEngine::new(
                rate,
                VocalLevel::new(level.min(100) as f32 / 100.0).unwrap(),
                classic_relay_profile(profile, preserve_ai_fallback),
            ),
            preserve_ai_fallback,
            ai,
            ai_factory,
            status,
            level,
            last: [0.0; 2],
            fade: 0,
            log_path: options.log_path,
        }
    }
    pub fn set_level(&mut self, level: u8) {
        self.level = level.min(100);
        self.dsp
            .set_vocal_level(VocalLevel::new(self.level as f32 / 100.0).unwrap());
    }
    pub fn set_profile(&mut self, profile: ClassicSuppressionProfile) {
        self.dsp
            .set_profile(classic_relay_profile(profile, self.preserve_ai_fallback));
    }
    pub fn capture_packet(
        &mut self,
        timeline: &mut crate::relay_buffer::CaptureTimeline,
        position: u64,
        frames: usize,
        discontinuity: bool,
        timestamp_error: bool,
        resumed: bool,
    ) -> crate::relay_buffer::CaptureUpdate {
        let update = timeline.observe(position, frames, discontinuity, timestamp_error, resumed);
        if self.ai_factory.is_some() && (update.resync_ai || (update.first && self.ai.is_some())) {
            let reason = format!(
                "AI capture frame={position} previous={:?} first={} discontinuity={discontinuity} timestamp_error={timestamp_error} idle_resume={resumed}",
                update.previous_end, update.first
            );
            if update.resync_ai {
                self.discontinuity(&reason);
            } else {
                crate::relay_ai_log::event(
                    self.log_path.as_deref(),
                    &reason,
                    "starting AI with fresh capture origin",
                );
            }
        }
        update
    }
    pub fn discontinuity(&mut self, reason: &str) {
        let Some(start) = self.ai_factory.as_ref() else {
            return;
        };
        crate::relay_ai_log::event(self.log_path.as_deref(), reason, "rebuffering AI");
        self.ai.take();
        self.ai = Some(start());
        self.status = SystemAiStatus::Buffering;
        self.fade = 256;
    }
    fn fallback(&mut self, reason: &str, status: SystemAiStatus) {
        crate::relay_ai_log::fallback(self.log_path.as_deref(), reason);
        self.ai.take();
        self.status = status;
        self.fade = 256;
    }
    pub fn process(&mut self, bytes: &mut [u8], silent: bool) -> Result<(), String> {
        let pcm: Vec<f32> = if self.ai.is_some() {
            bytes
                .chunks_exact(4)
                .map(|sample| {
                    if silent {
                        0.0
                    } else {
                        f32::from_le_bytes(sample.try_into().unwrap())
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        // Keep DSP warm so a missed AI deadline can transition without a second startup gap.
        process_capture_f32le_stereo(bytes, silent, &mut self.dsp).map_err(str::to_string)?;
        if self.ai.is_none() && self.fade == 0 {
            return Ok(());
        }
        if let Some(ai) = self.ai.as_mut() {
            match ai.process(&pcm, self.level) {
                Ok((mixed, buffering)) => {
                    self.status = if buffering {
                        SystemAiStatus::Buffering
                    } else {
                        SystemAiStatus::Running
                    };
                    for (target, sample) in bytes.chunks_exact_mut(4).zip(mixed) {
                        target.copy_from_slice(&sample.to_le_bytes());
                    }
                }
                Err(error) => {
                    let status = match error {
                        LiveError::Behind(_) => SystemAiStatus::FellBehind,
                        LiveError::Backend(_) => SystemAiStatus::Failed,
                    };
                    self.fallback(&error.to_string(), status);
                }
            }
        }
        for frame in bytes.chunks_exact_mut(8) {
            for ch in 0..2 {
                let target = &mut frame[ch * 4..ch * 4 + 4];
                let sample = f32::from_le_bytes(target.try_into().unwrap());
                let weight = self.fade as f32 / 256.0;
                let sample = sample * (1.0 - weight) + self.last[ch] * weight;
                target.copy_from_slice(&sample.to_le_bytes());
                if self.fade == 0 {
                    self.last[ch] = sample;
                }
            }
            self.fade = self.fade.saturating_sub(1);
        }
        Ok(())
    }
}

// Isolation is specific to Classic relay. Preserve the shorter existing fallback for
// active AI relays and explicit AI requests, including before or after AI availability.
fn classic_relay_profile(
    profile: ClassicSuppressionProfile,
    preserve_ai_fallback: bool,
) -> ClassicSuppressionProfile {
    if preserve_ai_fallback && profile == ClassicSuppressionProfile::Isolation {
        ClassicSuppressionProfile::Strong
    } else {
        profile
    }
}

#[cfg(test)]
#[path = "relay_idle_processing_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "relay_recovery_tests.rs"]
mod recovery_tests;
