#[derive(Default)]
pub(crate) struct ReserveCorrection {
    pub(crate) baseline: Option<usize>,
    direction: i8,
    outside_frames: usize,
    credit: usize,
}

impl ReserveCorrection {
    pub(crate) fn clear_pending(&mut self) {
        self.direction = 0;
        self.outside_frames = 0;
        self.credit = 0;
    }

    pub(crate) fn correct(
        &mut self,
        fill: usize,
        target: usize,
        reserve: usize,
        captured: usize,
        confirmation_frames: usize,
    ) -> i8 {
        let baseline = *self
            .baseline
            .get_or_insert_with(|| fill.clamp(target - reserve * 3 / 4, target));
        let displacement = fill as isize - baseline as isize;
        if self.outside_frames >= confirmation_frames {
            if displacement * isize::from(self.direction) >= -(reserve as isize / 4) {
                self.clear_pending();
                return 0;
            }
        } else {
            if displacement.unsigned_abs() <= reserve / 2 {
                self.clear_pending();
                return 0;
            }
            let direction = -displacement.signum() as i8;
            if direction != self.direction {
                self.clear_pending();
                self.direction = direction;
            }
            self.outside_frames += captured;
            if self.outside_frames < confirmation_frames {
                return 0;
            }
        }

        const FRAMES_PER_CORRECTION: usize = 4_000;
        self.credit += captured;
        if self.credit < FRAMES_PER_CORRECTION {
            return 0;
        }
        self.credit -= FRAMES_PER_CORRECTION;
        self.direction
    }
}
