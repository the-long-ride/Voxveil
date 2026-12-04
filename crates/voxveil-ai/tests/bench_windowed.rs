use std::{path::PathBuf, time::Instant};
use voxveil_ai::{Model, WindowedAi};

#[test]
#[ignore = "requires locally downloaded Spleeter weights and ONNX Runtime"]
fn spleeter_windowed_inference_time() {
    let root = PathBuf::from(
        std::env::var_os("VOXVEIL_VOCAL_TEST").unwrap_or("/home/ubuntu/voxveil-vocal-test".into()),
    );
    let directory = std::env::var_os("VOXVEIL_AI_MODEL_DIR")
        .map(PathBuf::from)
        .unwrap_or(root.join("ai/sherpa-onnx-spleeter-2stems-fp16"));
    let library = PathBuf::from(
        std::env::var_os("VOXVEIL_ORT_DYLIB")
            .expect("set VOXVEIL_ORT_DYLIB to the absolute ONNX Runtime library path"),
    );
    let mut reader = hound::WavReader::open(root.join("mix.wav")).unwrap();
    let input: Vec<f32> = match reader.spec().sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().map(Result::unwrap).collect(),
        hound::SampleFormat::Int => {
            let scale = (1_u64 << (reader.spec().bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.unwrap() as f32 / scale)
                .collect()
        }
    };
    let load_start = Instant::now();
    let mut ai = WindowedAi::load(Model::Spleeter, 48000, &directory, &library).unwrap();
    println!("load_seconds={:.3}", load_start.elapsed().as_secs_f64());
    let frames = ai.window_frames();
    let mut times = Vec::new();
    for index in 0..10 {
        let start_frame = index * 48000;
        let window = &input[start_frame * 2..(start_frame + frames) * 2];
        let start = Instant::now();
        let output = ai.separate_window(window).unwrap();
        let elapsed = start.elapsed().as_secs_f64();
        assert_eq!(output.len(), window.len());
        let energy = output.iter().map(|sample| (*sample as f64).powi(2)).sum::<f64>()
            / output.len() as f64;
        println!("window {index}: seconds={elapsed:.3} mean_square={energy:.6}");
        times.push(elapsed);
    }
    println!("window_seconds={times:?}");
}
