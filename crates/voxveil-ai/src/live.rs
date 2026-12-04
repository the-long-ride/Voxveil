use crate::{
    player::{mix_sample, AiPlaybackConfig},
    WindowedAi,
};
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError},
        Arc,
    },
    thread,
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
#[path = "live_engine.rs"]
mod engine;
#[path = "live_timing.rs"]
mod timing;
#[path = "live_window.rs"]
mod window;

pub use engine::{SharedWindowEngine, WindowEngine};
use timing::Timing;
use window::{process_window, send, StemFrame, WindowJob, WorkerMessage};

pub struct LiveAi {
    input: SyncSender<WindowJob>,
    output: Receiver<WorkerMessage>,
    cancel: Arc<AtomicBool>,
    pending: Arc<AtomicUsize>,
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
    ready: bool,
}

impl LiveAi {
    pub fn with_engine(sample_rate: u32, engine: Box<dyn WindowEngine>) -> Self {
        let window = engine.window_frames();
        let timing = Timing::scaled_test(window);
        Self::spawn(sample_rate, window, timing, true, move || Ok(engine))
    }

    pub fn production_with_loader(
        sample_rate: u32,
        window: usize,
        ready: bool,
        load: impl FnOnce() -> Result<Box<dyn WindowEngine>, String> + Send + 'static,
    ) -> Self {
        Self::spawn(
            sample_rate,
            window,
            Timing::production(sample_rate as usize),
            ready,
            load,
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
            false,
            move || loaded,
        )
    }

    fn spawn(
        rate: u32,
        window: usize,
        timing: Timing,
        ready: bool,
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
        thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut engine = load()?;
                if !send(&sender, WorkerMessage::Ready, &c) {
                    return Ok::<_, String>(());
                }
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
                    if !send(&sender, WorkerMessage::Window(processed), &c) {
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
                send(&sender, WorkerMessage::Window(Err(error)), &c);
            }
        });
        Self {
            input,
            output,
            cancel,
            pending,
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
            ready,
        }
    }

    pub fn delay_frames(&self) -> usize {
        self.delay
    }

    pub fn is_ready(&self) -> bool {
        self.ready
    }

    pub fn process(&mut self, pcm: &[f32], level: u8) -> Result<(Vec<f32>, bool), LiveError> {
        if pcm.len() % 2 != 0 {
            return Err(LiveError::Backend("AI capture is not stereo".into()));
        }
        let frames = pcm.len() / 2;
        self.collect()?;
        if !self.ready {
            return Ok((vec![0.0; pcm.len()], true));
        }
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
                Ok(WorkerMessage::Ready) => self.ready = true,
                Ok(WorkerMessage::Window(Ok(stems))) => {
                    if self.stems.len() + stems.len() > self.output_limit {
                        return Err(LiveError::Behind("AI output backlog exceeded two seconds"));
                    }
                    self.stems.extend(stems);
                }
                Ok(WorkerMessage::Window(Err(error))) => return Err(LiveError::Backend(error)),
                Err(TryRecvError::Empty) => return Ok(()),
                Err(TryRecvError::Disconnected) => {
                    return Err(LiveError::Backend("AI capture worker exited".into()));
                }
            }
        }
    }
}

impl Drop for LiveAi {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;
