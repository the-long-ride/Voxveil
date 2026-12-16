# Classic DSP Engine Specification

## Purpose

Classic DSP is a first-class Voxveil engine and must remain useful with no AI model installed. It favors continuity, low latency, low power, and predictable licensing over perfect source isolation.

## Current algorithm

The Windows relay and owned-file playback run `ClassicEngine`, which uses the persistent adaptive STFT stereo-center suppressor for Music preservation, Balanced and Strong, and `VocalSeparator` for Vocal isolation. One processor instance is owned for the lifetime of the audio stream so FFT tables, overlap-add buffers, previous-bin magnitudes, gain smoothing, and profile state survive packet boundaries.

Processing geometry is fixed at a 512-frame transform with a 128-frame hop. For each frequency bin the processor estimates center likelihood from left/right magnitude balance and phase coherence, then attenuates the mid component while preserving the side component. The mask also applies:

- low-frequency protection for bass fundamentals;
- high-frequency protection for stereo detail;
- profile-dependent spectral-flux transient protection for percussion/attacks;
- attack/release gain smoothing;
- profile-dependent minimum center gains, allowing deep center suppression at maximum reduction.

WASAPI packets flagged `BUFFER_SILENT` are zero-filled and still passed through the retained processor. Silent source periods therefore advance the STFT timeline, overlap-add state, and fixed latency instead of pausing processor state until the next audible packet.

`vocalLevel = 1` preserves the signal. A live transition to `vocalLevel = 1` resets the retained smoothed spectral gains to unity without rebuilding the processor; audio after the existing fixed latency therefore does not inherit suppression release from the previous setting. Lower values increase center suppression inside the profile's protected frequency range.

## User-selectable profiles

### Music preservation

This is the default. Vocals 0% now deeply suppresses centered content, including centered instruments; bass and high-frequency protections are unchanged.

- minimum center gain: `0.001` (-60 dB);
- square-root center confidence for a more sensitive suppression mask;
- low protection: full below 180 Hz, ramping to full suppression by 350 Hz;
- high protection: suppression starts tapering after 5.5 kHz and is fully protected by 9 kHz;
- no transient protection.

Some vocal may remain when the stereo evidence is ambiguous.

### Balanced

This profile retains a higher center floor and squared center confidence than the retuned Music preservation profile, but applies suppression across a wider frequency range.

- minimum center gain: `0.12589255` (-18 dB);
- low protection: full below 120 Hz, ramping to full suppression by 260 Hz;
- high protection: suppression starts tapering after 7 kHz and is fully protected by 12 kHz;
- transient protection of `0.45`.

### Strong reduction

Strong is opt-in and trades centered-instrument preservation for deeper center attenuation. It starts from a `0.03162278` (-30 dB) center floor with Balanced's band and transient settings. A smoothed whole-frame side-to-mid power ratio protects near-mono material: the floor rises toward `0.5` (-6 dB) when side energy is at or below `0.001` of mid energy, then ramps back toward -30 dB by a ratio of `0.01`. This guard preserves audibility; it cannot identify vocals in mono material. Strong can still reduce centered instruments and does not guarantee a vocal-free result.

The Strong thresholds are engineering starting points, not a release-quality claim. The controlled and natural-mix evaluation in `docs/testing/classic-dsp-evaluation.md` must compare Balanced and Strong at matched levels and report accompaniment damage before Strong is promoted beyond an opt-in profile.

The three legacy profiles can change while processing is active without restarting the stream or rebuilding the processor. A Balanced → Music preservation transition, or any change to or from Strong, resets retained smoothed spectral gains to unity before the new mask settles through normal smoothing. Music preservation → Balanced keeps the retained gains and normal smoothing.

On Windows, the selected Classic DSP profile is persisted in the nonessential `windows-audio.json` preferences and restored on the next application start. Existing preference files that predate the profile field default to Music preservation. A live profile change updates the backend first, then persists the selection, then commits AppState; if persistence fails, Voxveil attempts to restore the previous live profile instead of reporting a saved selection that is not actually durable.

### Vocal isolation

An opt-in, non-AI profile served by `VocalSeparator` (`crates/voxveil-dsp/src/separator/`) on the Classic DSP relay and owned-file playback. It uses a 4,096-point STFT with a 1,024-frame hop (8,192/2,048 above 50 kHz). The fixed algorithm delay is 4,095 or 8,191 samples: roughly 85–93 ms at 44.1, 48, 88.2, and 96 kHz. Device and queue latency are separate. The engine tracks one predominant centered pitch, reduces voiced harmonics and nearby unvoiced energy, and applies a side-channel vocal-reverb mask. The mask protects low bass and much of the stereo accompaniment without promising that every instrument is preserved.

`ClassicEngine` switches between the legacy and separator paths without restarting the stream. It warms the incoming engine and fades over 20 ms; quick reversals preserve both histories and reverse the blend rather than dropping a partly audible path. The two paths have different fixed latencies, so a live transition is not sample-aligned. Zero pre-roll preserves the first sample at full Vocal and after seeking; file playback drains longer separator tails without expanding the original bounded queue.

The native APO and the fallback on an AI-configured relay use the existing low-delay Strong profile when Isolation is selected. This does not modify the AI processing path, the APO wire format, route selection, installer behavior, or the Music preservation default. With audio going through the Windows APO, Isolation does not bring the separator onto that route.

Limits: follows one predominant voice; harmonies and choirs can remain. A centered lead instrument such as saxophone or synth may be attenuated like a voice. Mono mixes have no usable stereo position evidence. See [separator evaluation](../../testing/separator-evaluation.md) for the controlled gate and current verification limitations.

## Native APO implementation boundary

The current APO callback uses a bounded, allocation-free band-limited mid suppressor. The relay and owned-file paths use the Rust STFT suppressor. Their algorithms and reported processing delay are not yet in parity. Strong is carried through shared-control ABI v4; the APO applies a bounded Strong floor and near-mono guard on top of its band-limited fallback. Do not describe the native APO and Rust paths as equivalent until the shared-DSP/latency work and parity qualification are complete.

The APO must never return to full-band hard center cancellation. A spectral APO port or bridge must prepare all state outside `APOProcess`, handle silence and bypass at a fixed delay, and pass native timing, allocation, import-residency, and qualification checks before replacing this fallback.

## Realtime constraints

- no allocations inside the active processing callback/path after stream setup;
- no filesystem/network/UI calls from the processing callback;
- finite input must remain finite;
- malformed odd trailing samples must not panic;
- profile/vocal-level updates must not reconstruct the processor per audio packet;
- silent capture packets must advance the same retained processor state as audible packets;
- engine switching occurs outside the callback and uses the realtime coordinator.

## Quality boundary

Classic DSP is stereo-position/spectral suppression, not semantic source separation. It cannot perfectly distinguish a centered singer from centered instruments in all mixes. The four profiles expose different suppression and protection tradeoffs; their names do not imply a universal ordering of vocal reduction.

## Validation protocol

Use `docs/testing/classic-dsp-fixture-corpus.md` for the approved fixture provenance/license boundary and `docs/testing/classic-dsp-evaluation.md` for repeatable real-audio A/B evaluation. The repository includes the dependency-free `voxveil-dsp` example `classic_dsp_raw`, which renders raw stereo f32 input with fixed-latency compensation so rendered outputs stay sample-aligned with the source fixture.

Quantitative tuning must use the controlled corpus matrix with independent native 44.1 kHz and 48 kHz fixtures. Subjective release acceptance must also include independently licensed natural production mixes; controlled mixtures alone are not sufficient evidence for reverb, mastering, doubles, or production-artifact behavior.

Do not commit downloaded evaluation audio. Record fixture/version provenance and license checks, source and raw-input SHA-256 values, deterministic mix recipe, rendered-output hashes, profile/Vocal settings, accompaniment damage, residual vocal, artifacts, CPU, and end-to-end latency before changing production tuning constants. Restricted/non-commercial datasets are not a commercial release baseline without separate permission for the exact recording.
