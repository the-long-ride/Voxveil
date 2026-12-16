use super::*;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    mpsc,
};
use std::time::Instant;

#[derive(Default)]
struct TestOutput {
    running: bool,
    frames_rendered: Arc<AtomicUsize>,
    frames_per_write: Option<usize>,
}

impl PlaybackOutput for TestOutput {
    fn start(&mut self) -> Result<(), String> {
        assert!(!self.running);
        self.running = true;
        Ok(())
    }

    fn stop(&mut self) -> Result<(), String> {
        assert!(self.running);
        self.running = false;
        Ok(())
    }

    fn reset(&mut self) -> Result<(), String> {
        assert!(!self.running);
        Ok(())
    }

    fn render(&mut self, queue: &mut VecDeque<u8>, _source_eof: bool) -> Result<u64, String> {
        assert!(self.running);
        assert!(queue.len() / 8 <= MAX_QUEUE_FRAMES);
        let frames = (queue.len() / 8).min(self.frames_per_write.unwrap_or(usize::MAX));
        self.frames_rendered.fetch_add(frames, Ordering::Relaxed);
        drop(queue.drain(..frames * 8));
        Ok(0)
    }
}

fn write_pcm_track(path: &std::path::Path, rate: u32, total: usize) {
    let mut wav =
        b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0\0\0\0\0\0\0\0\0\x04\0\x10\0data\0\0\0\0"
            .to_vec();
    wav[4..8].copy_from_slice(&(36 + total as u32 * 4).to_le_bytes());
    wav[24..28].copy_from_slice(&rate.to_le_bytes());
    wav[28..32].copy_from_slice(&(rate * 4).to_le_bytes());
    wav[40..44].copy_from_slice(&(total as u32 * 4).to_le_bytes());
    wav.resize(44 + total * 4, 0);
    std::fs::write(path, wav).unwrap();
}

fn wait_for_state(
    state: &Mutex<OwnedPlaybackSnapshot>,
    predicate: impl Fn(&OwnedPlaybackSnapshot) -> bool,
) -> OwnedPlaybackSnapshot {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let snapshot = state.lock().unwrap().clone();
        if predicate(&snapshot) {
            return snapshot;
        }
        assert!(
            Instant::now() < deadline,
            "unexpected playback state: {snapshot:?}"
        );
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn seeking_an_ended_track_renders_from_the_new_position() {
    const TOTAL: usize = 4_096;
    const TARGET: usize = 2_048;
    let path = std::env::temp_dir().join(format!("voxveil-playback-{}.wav", std::process::id()));
    write_pcm_track(&path, 48_000, TOTAL);

    let state = Arc::new(Mutex::new(OwnedPlaybackSnapshot::default()));
    let worker_state = Arc::clone(&state);
    let output = TestOutput::default();
    let frames_rendered = Arc::clone(&output.frames_rendered);
    let (tx, rx) = mpsc::channel();
    let worker_path = path.clone();
    let worker = thread::spawn(move || {
        run_playback(
            MediaDecoder::open(&worker_path).unwrap(),
            output,
            0,
            ClassicSuppressionProfile::default(),
            rx,
            worker_state,
        )
    });

    let ended = wait_for_state(&state, |snapshot| snapshot.status == PlaybackStatus::Ended);
    assert_eq!(ended.position_frames, TOTAL as u64);
    let first_rendered = frames_rendered.load(Ordering::Relaxed);
    assert!(first_rendered >= TOTAL);

    tx.send(PlaybackCommand::Seek(TARGET as u64)).unwrap();
    let ended_again = wait_for_state(&state, |snapshot| {
        snapshot.status == PlaybackStatus::Ended
            && frames_rendered.load(Ordering::Relaxed) > first_rendered
    });
    assert_eq!(ended_again.position_frames, TOTAL as u64);
    assert_eq!(
        frames_rendered.load(Ordering::Relaxed),
        first_rendered * 2 - TARGET
    );

    tx.send(PlaybackCommand::Stop).unwrap();
    worker.join().unwrap().unwrap();
    std::fs::remove_file(path).unwrap();
}

#[test]
fn slow_output_drains_isolation_tail_without_overflow_and_can_seek() {
    const TOTAL: usize = 10_240;
    const TARGET: usize = 2_048;
    for (rate, delay) in [(48_000, 4_095), (96_000, 8_191)] {
        let path = std::env::temp_dir().join(format!(
            "voxveil-isolation-tail-{}-{rate}.wav",
            std::process::id()
        ));
        write_pcm_track(&path, rate, TOTAL);
        let state = Arc::new(Mutex::new(OwnedPlaybackSnapshot::default()));
        let worker_state = Arc::clone(&state);
        let output = TestOutput {
            frames_per_write: Some(256),
            ..Default::default()
        };
        let rendered = Arc::clone(&output.frames_rendered);
        let (tx, rx) = mpsc::channel();
        let worker_path = path.clone();
        let worker = thread::spawn(move || {
            run_playback(
                MediaDecoder::open(&worker_path).unwrap(),
                output,
                100,
                ClassicSuppressionProfile::Isolation,
                rx,
                worker_state,
            )
        });
        let ended = wait_for_state(&state, |s| {
            s.status == PlaybackStatus::Ended || worker.is_finished()
        });
        if worker.is_finished() {
            panic!(
                "{rate} Hz worker stopped before it could be reused: {:?}",
                worker.join().unwrap()
            );
        }
        assert_eq!(ended.status, PlaybackStatus::Ended, "{rate} Hz");
        assert_eq!(ended.position_frames, TOTAL as u64);
        assert_eq!(rendered.load(Ordering::Relaxed), TOTAL + delay);
        tx.send(PlaybackCommand::Seek(TARGET as u64)).unwrap();
        let again = wait_for_state(&state, |s| {
            worker.is_finished()
                || (s.status == PlaybackStatus::Ended
                    && rendered.load(Ordering::Relaxed) > TOTAL + delay)
        });
        assert_eq!(again.status, PlaybackStatus::Ended, "{rate} Hz after seek");
        assert_eq!(again.position_frames, TOTAL as u64);
        assert_eq!(
            rendered.load(Ordering::Relaxed),
            2 * (TOTAL + delay) - TARGET
        );
        tx.send(PlaybackCommand::Stop).unwrap();
        worker.join().unwrap().unwrap();
        std::fs::remove_file(path).unwrap();
    }
}
