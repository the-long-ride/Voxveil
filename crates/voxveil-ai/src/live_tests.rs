use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

struct Fake {
    processed: Arc<AtomicUsize>,
    gate: Option<Receiver<()>>,
}

impl WindowEngine for Fake {
    fn window_frames(&self) -> usize {
        8
    }

    fn process_window(&mut self, input: &[f32]) -> Result<Vec<f32>, String> {
        if let Some(gate) = self.gate.take() {
            gate.recv_timeout(Duration::from_secs(2)).unwrap();
        }
        self.processed.fetch_add(input.len() / 2, Ordering::Release);
        Ok(input.iter().map(|sample| sample * 0.25).collect())
    }
}

fn fake(processed: Arc<AtomicUsize>) -> Fake {
    Fake {
        processed,
        gate: None,
    }
}

#[test]
fn fixed_delay_alignment_and_live_mixing_survive_many_model_boundaries() {
    let processed = Arc::new(AtomicUsize::new(0));
    let mut ai = LiveAi::with_engine(20, Box::new(fake(Arc::clone(&processed))));
    assert_eq!(ai.delay_frames(), 6);
    assert_eq!(ai.process(&[], 100).unwrap(), (vec![], true));
    for n in 0..100 {
        let level = [0, 50, 100][n % 3];
        let input = n as f32 + 1.0;
        let (output, buffering) = ai.process(&[input, -input], level).unwrap();
        if n < ai.delay_frames() {
            assert_eq!(output, vec![0.0, 0.0]);
            assert!(buffering);
        } else {
            let original = (n - ai.delay_frames()) as f32 + 1.0;
            let expected = original * (0.25 + 0.75 * level as f32 / 100.0);
            assert_eq!(output, vec![expected, -expected]);
            assert!(!buffering);
        }
        thread::sleep(Duration::from_millis(3));
    }
    assert!(processed.load(Ordering::Acquire) > 100);
}

#[test]
fn stalled_inference_reports_a_missed_deadline_instead_of_synthesizing_audio() {
    let processed = Arc::new(AtomicUsize::new(0));
    let (release, gate) = mpsc::channel();
    let mut engine = fake(processed);
    engine.gate = Some(gate);
    let mut ai = LiveAi::with_engine(20, Box::new(engine));
    assert!(ai.process(&[1.0, 1.0], 100).unwrap().1);
    assert!(matches!(
        ai.process(&[1.0; 28], 100),
        Err(LiveError::Behind(_))
    ));
    drop(ai);
    let _ = release.send(());
}

#[test]
fn invalid_input_backpressure_and_load_errors_are_explicit() {
    let mut ai = LiveAi::with_engine(20, Box::new(fake(Arc::new(AtomicUsize::new(0)))));
    assert!(matches!(
        ai.process(&[1.0], 100),
        Err(LiveError::Backend(_))
    ));

    let mut failed = LiveAi::spawn(
        20,
        8,
        Timing::scaled_test(8),
        || Err("missing model".into()),
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        if let Err(error) = failed.collect() {
            assert!(matches!(error, LiveError::Backend(_)));
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        thread::yield_now();
    }
}
