use std::{
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};
use voxveil_ai::{live::LiveAi, player::AiPlaybackConfig, Model};

fn read(path: &std::path::Path) -> Vec<f32> {
    let mut reader = hound::WavReader::open(path).unwrap();
    match reader.spec().sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().map(Result::unwrap).collect(),
        hound::SampleFormat::Int => {
            let scale = (1_u64 << (reader.spec().bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.unwrap() as f32 / scale)
                .collect()
        }
    }
}

#[test]
#[ignore = "requires locally downloaded Spleeter weights, ONNX Runtime and a real vocal song"]
fn spleeter_live_overlapping_windows_keep_up_and_render_real_song() {
    let root = PathBuf::from(
        std::env::var_os("VOXVEIL_VOCAL_TEST").unwrap_or("/home/ubuntu/voxveil-vocal-test".into()),
    );
    let config = AiPlaybackConfig {
        model: Model::Spleeter,
        directory: std::env::var_os("VOXVEIL_AI_MODEL_DIR")
            .map(PathBuf::from)
            .unwrap_or(root.join("ai/sherpa-onnx-spleeter-2stems-fp16")),
        runtime: PathBuf::from(std::env::var_os("VOXVEIL_ORT_DYLIB").unwrap()),
    };
    let mut input = read(&root.join("mix.wav"));
    let song_samples = input.len();
    input.extend(std::iter::repeat_n(0.0, 48000 * 2 * 4));
    let load_start = Instant::now();
    let mut ai = LiveAi::new(config, 48000);
    while !ai.is_ready() {
        ai.process(&[], 0).unwrap();
        assert!(load_start.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(1));
    }
    let load_seconds = load_start.elapsed().as_secs_f64();
    let packet = 480 * 2;
    let mut output = Vec::with_capacity(input.len());
    let start = Instant::now();
    for chunk in input.chunks(packet) {
        let packet_start = Instant::now();
        let (mixed, _) = ai.process(chunk, 0).unwrap();
        output.extend(mixed);
        let elapsed = packet_start.elapsed();
        if elapsed < Duration::from_millis(10) {
            thread::sleep(Duration::from_millis(10) - elapsed);
        }
    }
    assert_eq!(output.len(), input.len());
    let song_output = &output[ai.delay_frames() * 2..ai.delay_frames() * 2 + song_samples];
    let mut writer = hound::WavWriter::create(
        root.join("live-ai-out.wav"),
        hound::WavSpec {
            channels: 2,
            sample_rate: 48000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )
    .unwrap();
    for sample in song_output {
        writer.write_sample(*sample).unwrap();
    }
    writer.finalize().unwrap();
    let max_step = song_output
        .chunks_exact(2)
        .map(|f| f[0])
        .collect::<Vec<_>>()
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0f32, f32::max);
    let energy: f64 = song_output.iter().map(|x| (*x as f64).powi(2)).sum();
    let mean_square = energy / song_output.len() as f64;
    assert!(energy.is_finite() && mean_square > 1.0e-4);
    assert!(max_step < 0.5);
    println!(
        "live overlapping real-song ok: load_s={load_seconds:.3} elapsed_s={:.3} delay_s={:.3} energy={energy:.3} mean_square={mean_square:.6} max_left_step={max_step:.4}",
        start.elapsed().as_secs_f64(),
        ai.delay_frames() as f64 / 48000.0,
    );
}
