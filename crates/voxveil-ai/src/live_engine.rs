use crate::WindowedAi;

pub trait WindowEngine: Send {
    fn window_frames(&self) -> usize;
    fn process_window(&mut self, input: &[f32]) -> Result<Vec<f32>, String>;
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
