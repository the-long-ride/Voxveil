use crate::{
    WindowedAi,
    player::{AiPlaybackConfig, mix_sample},
};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

#[derive(Debug)]
pub enum LiveError {
    Behind(&'static str),
    Backend(String),
}
impl std::fmt::Display for LiveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Behind(reason) => f.write_str(reason),
            Self::Backend(reason) => f.write_str(reason),
        }
    }
}

pub trait WindowEngine: Send {
    fn window_frames(&self) -> usize;
    fn process_window(&mut self, input: &[f32]) -> Result<Vec<f32>, String>;
}

#[derive(Clone)]
pub struct SharedWindowEngine {
    engine: Arc<Mutex<WindowedAi>>,
    frames: usize,
}

impl SharedWindowEngine {
    pub fn new(engine: WindowedAi) -> Self {
        let frames = engine.window_frames();
        Self {
            engine: Arc::new(Mutex::new(engine)),
            frames,
        }
    }
}

impl WindowEngine for SharedWindowEngine {
    fn window_frames(&self) -> usize {
        self.frames
    }

    fn process_window(&mut self, input: &[f32]) -> Result<Vec<f32>, String> {
        self.engine
            .lock()
            .map_err(|_| "AI engine lock was poisoned".to_string())?
            .separate_window(input)
            .map_err(|e| format!("AI inference failed: {e:?}"))
    }
}

impl WindowEngine for WindowedAi {
    fn window_frames(&self) -> usize {
        self.window_frames()
    }

    fn process_window(&mut self, input: &[f32]) -> Result<Vec<f32>, String> {
        self.separate_window(input)
            .map_err(|e| format!("AI inference failed: {e:?}"))
    }
}

#[derive(Clone, Copy)]
struct Timing {
    step: usize,
    tail_guard: usize,
    crossfade: usize,
    compute_headroom: usize,
}

impl Timing {
    fn production(rate: usize) -> Self {
        Self {
            step: rate,
            tail_guard: rate / 4,
            crossfade: rate / 10,
            compute_headroom: rate / 2,
        }
    }

    fn scaled_test(window: usize) -> Self {
        let step = (window / 4).max(2);
        Self {
            step,
            tail_guard: 1,
            crossfade: 1,
            compute_headroom: (step / 2).max(2),
        }
    }

    fn margin(self) -> usize {
        self.tail_guard + self.crossfade
    }

    fn delay(self) -> usize {
        self.step + self.tail_guard + self.crossfade + self.compute_headroom
    }
}

type StemFrame = ([f32; 2], [f32; 2]);

struct WindowJob {
    pcm: Vec<f32>,
}

pub struct LiveAi {
    input: SyncSender<WindowJob>,
    output: Receiver<Result<Vec<StemFrame>, String>>,
    cancel: Arc<AtomicBool>,
    pending: Arc<AtomicUsize>,
    worker: Option<JoinHandle<()>>,
    stems: VecDeque<StemFrame>,
    history: VecDeque<f32>,
    history_start: usize,
    input_end: usize,
    next_window_end: usize,
    window: usize,
    timing: Timing,
    delay: usize,
    elapsed: usize,
    output_limit: usize,
}

impl LiveAi {
    pub fn with_engine(sample_rate: u32, engine: Box<dyn WindowEngine>) -> Self {
        let window = engine.window_frames();
        let timing = Timing::scaled_test(window);
        Self::spawn(sample_rate, window, timing, move || Ok(engine))
    }

    pub fn production_with_engine(sample_rate: u32, engine: Box<dyn WindowEngine>) -> Self {
        let window = engine.window_frames();
        Self::spawn(
            sample_rate,
            window,
            Timing::production(sample_rate as usize),
            move || Ok(engine),
        )
    }

    pub fn new(config: AiPlaybackConfig, sample_rate: u32) -> Self {
        let window = config.model.latency_frames(sample_rate);
        let loaded = WindowedAi::load(
            config.model,
            sample_rate,
            &config.directory,
            &config.runtime,
        )
        .map(|engine| Box::new(engine) as Box<dyn WindowEngine>)
        .map_err(|e| format!("AI runtime/model load failed: {e:?}"));
        Self::spawn(
            sample_rate,
            window,
            Timing::production(sample_rate as usize),
            move || loaded,
        )
    }

    fn spawn(
        rate: u32,
        window: usize,
        timing: Timing,
        load: impl FnOnce() -> Result<Box<dyn WindowEngine>, String> + Send + 'static,
    ) -> Self {
        assert!(window > timing.step + timing.margin());
        assert!(timing.crossfade < timing.step);
        let (input, receiver) = mpsc::sync_channel(2);
        let (sender, output) = mpsc::sync_channel(8);
        let cancel = Arc::new(AtomicBool::new(false));
        let pending = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&cancel);
        let p = Arc::clone(&pending);
        let worker = thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut engine = load()?;
                let mut previous_tail: Option<Vec<StemFrame>> = None;
                while !c.load(Ordering::Acquire) {
                    let job: WindowJob = match receiver.recv_timeout(Duration::from_millis(5)) {
                        Ok(job) => job,
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(_) => break,
                    };
                    let processed = process_window(
                        engine.as_mut(),
                        &job.pcm,
                        window,
                        timing,
                        &mut previous_tail,
                    );
                    p.fetch_sub(1, Ordering::AcqRel);
                    if !send(&sender, processed, &c) {
                        break;
                    }
                }
                Ok::<_, String>(())
            }));
            let error = match result {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(e),
                Err(_) => Some("AI capture worker panicked".into()),
            };
            if let Some(error) = error {
                send(&sender, Err(error), &c);
            }
        });
        Self {
            input,
            output,
            cancel,
            pending,
            worker: Some(worker),
            stems: VecDeque::new(),
            history: VecDeque::new(),
            history_start: 0,
            input_end: 0,
            next_window_end: timing.step + timing.margin(),
            window,
            timing,
            delay: timing.delay(),
            elapsed: 0,
            output_limit: rate as usize * 2,
        }
    }

    pub fn delay_frames(&self) -> usize {
        self.delay
    }

    pub fn process(&mut self, pcm: &[f32], level: u8) -> Result<(Vec<f32>, bool), LiveError> {
        if pcm.len() % 2 != 0 {
            return Err(LiveError::Backend("AI capture is not stereo".into()));
        }
        let frames = pcm.len() / 2;
        self.collect()?;
        if !pcm.is_empty() {
            self.push_input(pcm)?;
        }
        self.collect()?;
        let silence = self.delay.saturating_sub(self.elapsed).min(frames);
        let needed = frames - silence;
        if self.stems.len() < needed {
            return Err(LiveError::Behind(
                "AI missed its fixed-delay inference deadline",
            ));
        }
        let mut mixed = vec![0.0; silence * 2];
        mixed.extend(
            self.stems
                .drain(..needed)
                .flat_map(|(vocal, accompaniment)| {
                    [
                        mix_sample(vocal[0], accompaniment[0], level),
                        mix_sample(vocal[1], accompaniment[1], level),
                    ]
                }),
        );
        self.elapsed = self.elapsed.saturating_add(frames);
        Ok((mixed, self.elapsed <= self.delay))
    }

    fn push_input(&mut self, pcm: &[f32]) -> Result<(), LiveError> {
        self.history.extend(pcm.iter().copied());
        self.input_end += pcm.len() / 2;
        let oldest = self.input_end.saturating_sub(self.window);
        if oldest > self.history_start {
            let drop_frames = (oldest - self.history_start).min(self.history.len() / 2);
            self.history.drain(..drop_frames * 2);
            self.history_start += drop_frames;
        }

        while self.input_end >= self.next_window_end {
            if self.pending.load(Ordering::Acquire) >= 2 {
                return Err(LiveError::Behind(
                    "AI inference backlog exceeded two windows",
                ));
            }
            let job = WindowJob {
                pcm: self.window_at(self.next_window_end),
            };
            self.pending.fetch_add(1, Ordering::AcqRel);
            if self.input.try_send(job).is_err() {
                self.pending.fetch_sub(1, Ordering::AcqRel);
                self.collect()?;
                return Err(LiveError::Behind(
                    "AI capture worker stopped accepting audio",
                ));
            }
            self.next_window_end += self.timing.step;
        }
        Ok(())
    }

    fn window_at(&self, end: usize) -> Vec<f32> {
        let mut window = vec![0.0; self.window * 2];
        let start = end as isize - self.window as isize;
        let first = (start.max(0) as usize).max(self.history_start);
        let last = end.min(self.input_end);
        for position in first..last {
            let source = (position - self.history_start) * 2;
            let target = (position as isize - start) as usize * 2;
            if source + 1 < self.history.len() && target + 1 < window.len() {
                window[target] = self.history[source];
                window[target + 1] = self.history[source + 1];
            }
        }
        window
    }

    fn collect(&mut self) -> Result<(), LiveError> {
        loop {
            match self.output.try_recv() {
                Ok(Ok(stems)) => {
                    if self.stems.len() + stems.len() > self.output_limit {
                        return Err(LiveError::Behind("AI output backlog exceeded two seconds"));
                    }
                    self.stems.extend(stems);
                }
                Ok(Err(error)) => return Err(LiveError::Backend(error)),
                Err(TryRecvError::Empty) => return Ok(()),
                Err(TryRecvError::Disconnected) => {
                    return Err(LiveError::Backend("AI capture worker exited".into()));
                }
            }
        }
    }
}

fn process_window(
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

fn send(
    sender: &SyncSender<Result<Vec<StemFrame>, String>>,
    mut value: Result<Vec<StemFrame>, String>,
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
impl Drop for LiveAi {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;
