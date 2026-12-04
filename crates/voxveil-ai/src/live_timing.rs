#[derive(Clone, Copy)]
pub(crate) struct Timing {
    pub(crate) step: usize,
    pub(crate) tail_guard: usize,
    pub(crate) crossfade: usize,
    pub(crate) compute_headroom: usize,
}

impl Timing {
    pub(crate) fn production(rate: usize) -> Self {
        Self {
            step: rate / 2,
            tail_guard: rate / 10,
            crossfade: rate / 20,
            compute_headroom: rate * 3 / 10,
        }
    }

    pub(crate) fn scaled_test(window: usize) -> Self {
        let step = (window / 4).max(2);
        Self {
            step,
            tail_guard: 1,
            crossfade: 1,
            compute_headroom: (step / 2).max(2),
        }
    }

    pub(crate) fn margin(self) -> usize {
        self.tail_guard + self.crossfade
    }

    pub(crate) fn delay(self) -> usize {
        self.step + self.tail_guard + self.crossfade + self.compute_headroom
    }
}
