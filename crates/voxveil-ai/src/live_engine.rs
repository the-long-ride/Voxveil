use crate::WindowedAi;
use std::sync::{Arc, Mutex};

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
