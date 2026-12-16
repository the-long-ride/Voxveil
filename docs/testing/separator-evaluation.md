# Vocal separator evaluation

## Procedure

1. Acquire and hash verified local stem files using `separator-stem-corpus.md`.
2. Run `cargo run -p voxveil-dsp --release --example separator_eval -- --pair V,I ... --csv <file> --render <dir>`.
3. Metrics per song (all at Vocal 0, latency compensated):
   - `SDR_inst = 10·log10(Σ i² / Σ (y − i)²)` — output vs clean instrumental, comparable across every profile;
   - `vocal_reduction_dB = 10·log10(Σ v² / Σ v_out²)` — Isolation only, via `SeparatorEvalTap`;
   - `inst_damage_SDR = 10·log10(Σ i² / Σ (i_out − i)²)` — Isolation only;
   - Offline elapsed processing time as a percentage of input duration. This is a throughput proxy, not an audio-thread deadline or a measured CPU utilization.
4. Offline release bench: `cargo run -p voxveil-dsp --release --example separator_bench`.
5. Tune one parameter family at a time with `--sweep key=v1,v2,...`; pick the value with the best median `SDR_inst` subject to median `inst_damage_SDR ≥ 12 dB`, then confirm by listening. Never change a default from listening alone.

Acceptance (design spec §9.3): `SDR_inst` beats Strong by ≥ 4 dB; `vocal_reduction_dB` ≥ 20; `inst_damage_SDR` ≥ 12; CPU ≤ 5% of one core; listening pass with no musical noise, drum pumping or hollow centered instruments.

## Results

### 2026-09-30 — synthetic only (initial defaults)

No licensed stem corpus has been acquired yet, so these numbers come from synthetic signals and are **not** release evidence.

Unit/integration scene (`crates/voxveil-dsp/tests/vocal_separator.rs`, 48 kHz, 4 s, first second excluded):

| Component | Attenuation at Vocal 0 |
|---|---|
| Centered vibrato voice (220 Hz, 10 harmonics) | 22.1 dB |
| Centered noise-burst drums | 4.4 dB |
| Centered 55 Hz bass | 0.0 dB |
| Pure side 1234 Hz tone | 0.0 dB |

Harness smoke run (synthetic voice over drums + bass + side tone + off-center pad, 6 s, whole file including warm-up):

| Variant | SDR_inst | vocal_reduction | inst_damage | CPU % |
|---|---|---|---|---|
| music-preservation | 7.48 | — | — | 0.52 |
| balanced | 11.04 | — | — | 0.52 |
| strong | 11.72 | — | — | 0.55 |
| isolation | 19.81 | 17.44 | 23.24 | 0.62 |

Offline bench: 60 s of 48 kHz stereo in 0.385 s (0.64% of input duration, release build, development machine).

Open: acquire ≥ 6 licensed pairs, record the baseline table here, run the sweeps, and add a per-song listening verdict. Drum loss on the synthetic scene (4.4 dB) sits close to its 4.5 dB limit; `center_share` 0.2 improved both SDR and damage in the smoke sweep and is the first candidate to confirm on real stems.


### 2026-12-16 — rebase verification

The release-mode evaluator ran on two independent six-second synthetic pairs at 44.1 and 48 kHz. Centered vocals use 220 Hz ±50-cent, 5.5 Hz vibrato with ten `1/h` harmonics at gain 0.1. Accompaniment uses 55 Hz bass at gain 0.2, antiphase 1,234 Hz at gain 0.1, seeded (`9`) 0.5-second noise bursts with 30 ms decay, and 349 Hz pad at gain 0.035 (right at 20%); both stems are stereo PCM16. These fixtures are synthetic and do not qualify the profile for general use or replace the licensed-stem/listening gate above.

| Sample rate | Strong accompaniment SDR | Isolation accompaniment SDR | Isolation vocal reduction | Isolation accompaniment damage SDR |
|---|---:|---:|---:|---:|
| 44.1 kHz | 13.84 dB | 22.06 dB | 20.63 dB | 24.48 dB |
| 48 kHz | 12.39 dB | 22.40 dB | 20.93 dB | 24.79 dB |

The 60-second offline benchmark took 0.71–0.77 s across three runs on the development host. This does not measure Windows hardware latency, CPU occupancy, or real-time scheduling.

Natural-mix smoke: [The Muffin Man, performed by Sinclair Ukiri](https://commons.wikimedia.org/wiki/File:The_Muffin_Man_(performed_by_Sinclair_Ukiri).ogg), [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/), license checked 2026-12-16. Original SHA-256 `d1859a7f5d987065b8901d5ec0af396a225a282f12d9f3efc521253039879778`; stereo 44.1 kHz f32 decoded with FFmpeg, raw SHA-256 `e860414dad22d3835a4bc3e0435ad2ebc41fe6c80ffffe175cf424b304c70930`. All four rendered outputs contained 868,219 finite, sample-aligned stereo frames. Full-Vocal Isolation reproduced the source within `2.4e-7` peak sample error. The natural mix has no separate vocal reference; these checks do not quantify real-song vocal removal, confirm listening quality, or establish Windows end-to-end latency. Audio and renders remain untracked.
