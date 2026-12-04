use crate::{Model, spectral::Spectral};
use ort::{
    session::{builder::GraphOptimizationLevel, Session},
    value::Tensor,
};
use std::path::Path;
use voxveil_model_api::SeparationError;
#[path = "model_files.rs"]
mod model_files;

pub(crate) struct OnnxModel {
    model: Model,
    sessions: Vec<Session>,
    spectral: Spectral,
}

impl OnnxModel {
    pub fn load(model: Model, directory: &Path, library: &Path) -> Result<Self, SeparationError> {
        if !library.is_absolute() || !library.is_file() {
            return Err(SeparationError::ModelUnavailable);
        }
        let verified = model_files::read_verified(model, directory)?;
        ort::init_from(library)
            .map_err(|_| SeparationError::ModelUnavailable)?
            .commit();
        let spectral = match model {
            Model::Spleeter => Spectral::new(4096, 512, 1024, false),
            Model::MdxInstHq3 => Spectral::new(6144, 256, 3072, true),
        };
        let available = std::thread::available_parallelism()
            .map(|threads| threads.get())
            .unwrap_or(2);
        let model_count = verified.len().max(1);
        let inference_threads = (available / model_count).clamp(1, 4);
        let mut sessions = Vec::new();
        for bytes in verified {
            sessions.push(
                Session::builder()
                    .and_then(|builder| builder.with_intra_threads(inference_threads))
                    .and_then(|builder| builder.with_inter_threads(1))
                    .and_then(|builder| builder.commit_from_memory(&bytes))
                    .map_err(|_| SeparationError::ModelUnavailable)?,
            );
        }
        Ok(Self {
            model,
            sessions,
            spectral,
        })
    }

    pub fn separate(&mut self, input: &[f32]) -> Result<Vec<f32>, SeparationError> {
        let mut spectra = self.spectral.analyze(input);
        let width = self.spectral.n / 2 + 1;
        let frames = self.spectral.frames;
        let bins = self.spectral.bins;
        match self.model {
            Model::Spleeter => {
                let mut magnitude = Vec::with_capacity(2 * frames * bins);
                for channel in 0..2 {
                    for frame in 0..frames {
                        let start = (channel * frames + frame) * width;
                        magnitude.extend(spectra[start..start + bins].iter().map(|z| z.norm()));
                    }
                }
                let shape = [2, 1, frames, bins];
                let (vocal_session, remaining) = self.sessions.split_at_mut(1);
                let accompaniment_session = &mut remaining[0];
                let vocal_magnitude = magnitude.clone();
                let (vocals, accompaniment) = std::thread::scope(|scope| {
                    let vocal_job =
                        scope.spawn(|| infer(&mut vocal_session[0], &shape, vocal_magnitude));
                    let accompaniment_job =
                        scope.spawn(|| infer(accompaniment_session, &shape, magnitude));
                    (
                        vocal_job
                            .join()
                            .map_err(|_| SeparationError::BackendFailure),
                        accompaniment_job
                            .join()
                            .map_err(|_| SeparationError::BackendFailure),
                    )
                });
                let vocals = vocals??;
                let accompaniment = accompaniment??;
                for channel in 0..2 {
                    for frame in 0..frames {
                        for bin in 0..width {
                            let z = &mut spectra[(channel * frames + frame) * width + bin];
                            if bin < bins {
                                let i = (channel * frames + frame) * bins + bin;
                                let a = accompaniment[i].powi(2);
                                let v = vocals[i].powi(2);
                                *z *= (a + 5e-11) / (a + v + 1e-10);
                            } else {
                                *z = Default::default();
                            }
                        }
                    }
                }
            }
            Model::MdxInstHq3 => {
                let mut tensor = vec![0.0; 4 * bins * frames];
                for channel in 0..2 {
                    for bin in 3..bins {
                        for frame in 0..frames {
                            let z = spectra[(channel * frames + frame) * width + bin];
                            tensor[(channel * 2 * bins + bin) * frames + frame] = z.re;
                            tensor[((channel * 2 + 1) * bins + bin) * frames + frame] = z.im;
                        }
                    }
                }
                let prediction = infer(&mut self.sessions[0], &[1, 4, bins, frames], tensor)?;
                spectra.fill(Default::default());
                for channel in 0..2 {
                    for bin in 0..bins {
                        for frame in 0..frames {
                            let z = &mut spectra[(channel * frames + frame) * width + bin];
                            z.re = prediction[(channel * 2 * bins + bin) * frames + frame] * 1.022;
                            z.im = prediction[((channel * 2 + 1) * bins + bin) * frames + frame]
                                * 1.022;
                        }
                    }
                }
            }
        }
        Ok(self.spectral.synthesize(&spectra, input.len() / 2))
    }
}

fn infer(
    session: &mut Session,
    shape: &[usize],
    data: Vec<f32>,
) -> Result<Vec<f32>, SeparationError> {
    let input =
        Tensor::from_array((shape.to_vec(), data)).map_err(|_| SeparationError::BackendFailure)?;
    let outputs = session
        .run(ort::inputs![input])
        .map_err(|_| SeparationError::BackendFailure)?;
    let (actual_shape, samples) = outputs[0]
        .try_extract_tensor::<f32>()
        .map_err(|_| SeparationError::BackendFailure)?;
    if actual_shape.iter().map(|&v| v as usize).collect::<Vec<_>>() != shape
        || samples.iter().any(|x| !x.is_finite())
    {
        return Err(SeparationError::BackendFailure);
    }
    Ok(samples.to_vec())
}

#[cfg(test)]
mod windows_diagnostic_tests {
    use super::*;
    use crate::{resample, Model};
    use std::path::PathBuf;

    fn stats(name: &str, values: &[f32]) {
        let mut min = f32::INFINITY;
        let mut max = f32::NEG_INFINITY;
        let mut sum = 0.0;
        let mut square = 0.0;
        let mut nonzero = 0usize;
        for &x in values {
            min = min.min(x);
            max = max.max(x);
            sum += x as f64;
            square += (x as f64).powi(2);
            nonzero += usize::from(x != 0.0);
        }
        let mean = sum / values.len() as f64;
        let rms = (square / values.len() as f64).sqrt();
        println!("{name}: len={} min={min:.6e} max={max:.6e} mean={mean:.6e} rms={rms:.6e} nonzero={nonzero}", values.len());
    }


    fn compare(name: &str, actual: &[f32], reference: &[f32]) {
        let mut error = 0.0;
        let mut energy = 0.0;
        let mut xy = 0.0;
        let mut xx = 0.0;
        let mut yy = 0.0;
        for (&a, &b) in actual.iter().zip(reference) {
            error += ((a - b) as f64).powi(2);
            energy += (b as f64).powi(2);
            xy += a as f64 * b as f64;
            xx += (a as f64).powi(2);
            yy += (b as f64).powi(2);
        }
        let correlation = xy / (xx.sqrt() * yy.sqrt());
        println!("{name}: relative_error={:.6} correlation={correlation:.6}", (error / energy).sqrt());
    }


    fn write_f32(path: &std::path::Path, values: &[f32]) {
        let bytes: Vec<u8> = values.iter().flat_map(|value| value.to_le_bytes()).collect();
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    #[ignore = "requires local Spleeter weights, ONNX Runtime and real audio"]
    fn diagnose_spleeter_stages() {
        let root = PathBuf::from(
            std::env::var_os("VOXVEIL_VOCAL_TEST").unwrap_or("/home/ubuntu/voxveil-vocal-test".into()),
        );
        let directory = std::env::var_os("VOXVEIL_AI_MODEL_DIR")
            .map(PathBuf::from)
            .unwrap_or(root.join("ai/sherpa-onnx-spleeter-2stems"));
        let runtime = PathBuf::from(std::env::var_os("VOXVEIL_ORT_DYLIB").unwrap());
        let mut reader = hound::WavReader::open(root.join("mix.wav")).unwrap();
        let input: Vec<f32> = match reader.spec().sample_format {
            hound::SampleFormat::Float => reader.samples::<f32>().map(Result::unwrap).collect(),
            hound::SampleFormat::Int => {
                let scale = (1_u64 << (reader.spec().bits_per_sample - 1)) as f32;
                reader.samples::<i32>().map(|s| s.unwrap() as f32 / scale).collect()
            }
        };
        let frames48 = Model::Spleeter.latency_frames(48000);
        let input = &input[..frames48 * 2];
        stats("input_48k", input);
        let native_frames = Model::Spleeter.native_chunk_frames();
        let native = resample::convert(input, 48000, 44100, native_frames).unwrap();
        stats("native_44k", &native);
        let onnx = OnnxModel::load(Model::Spleeter, &directory, &runtime).unwrap();
        let spectra = onnx.spectral.analyze(&native);
        stats("spectra_real", &spectra.iter().map(|z| z.re).collect::<Vec<_>>());
        stats("spectra_mag", &spectra.iter().map(|z| z.norm()).collect::<Vec<_>>());
        let width = onnx.spectral.n / 2 + 1;
        let frames = onnx.spectral.frames;
        let bins = onnx.spectral.bins;
        let mut magnitude = Vec::with_capacity(2 * frames * bins);
        for channel in 0..2 {
            for frame in 0..frames {
                let start = (channel * frames + frame) * width;
                magnitude.extend(spectra[start..start + bins].iter().map(|z| z.norm()));
            }
        }
        stats("model_input", &magnitude);
        write_f32(&root.join("diag-model-input.bin"), &magnitude);
        let shape = [2, 1, frames, bins];
        let available = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2);
        let default_threads = (available / 2).clamp(1, 4);
        println!("available_parallelism={available} default_threads={default_threads}");
        let verified = model_files::read_verified(Model::Spleeter, &directory).unwrap();
        for (name, optimization, threads) in [
            ("default", None, default_threads),
            ("single_thread", None, 1),
            ("optimization_disabled", Some(GraphOptimizationLevel::Disable), default_threads),
        ] {
            let mut sessions = Vec::new();
            for bytes in &verified {
                let builder = Session::builder()
                    .and_then(|builder| builder.with_intra_threads(threads))
                    .and_then(|builder| builder.with_inter_threads(1))
                    .unwrap();
                let builder = match optimization {
                    Some(level) => builder.with_optimization_level(level).unwrap(),
                    None => builder,
                };
                sessions.push(builder.commit_from_memory(bytes).unwrap());
            }
            let vocals = infer(&mut sessions[0], &shape, magnitude.clone()).unwrap();
            let accompaniment = infer(&mut sessions[1], &shape, magnitude.clone()).unwrap();
            stats(&format!("raw_vocal_output_{name}"), &vocals);
            stats(&format!("raw_accompaniment_output_{name}"), &accompaniment);
            compare(&format!("vocal_vs_input_{name}"), &vocals, &magnitude);
            compare(&format!("accompaniment_vs_input_{name}"), &accompaniment, &magnitude);
            if name == "default" {
                write_f32(&root.join("diag-vocal-default.bin"), &vocals);
                write_f32(&root.join("diag-accompaniment-default.bin"), &accompaniment);
            }
        }
    }
}
