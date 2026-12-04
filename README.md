# Voxveil

Voxveil is a local-first, cross-platform real-time vocal-reduction application. It is designed around a shared Rust audio core, native platform audio adapters, and a responsive Tauri/React interface.

## Current implementation

This source tree contains:

- responsive Editorial Monochrome UI with light/dark/system themes;
- English, Vietnamese, Chinese, Korean, Japanese, Spanish, and French bundles;
- local-only state and a narrow typed Tauri command bridge;
- Classic DSP adaptive stereo-center suppression with user-selectable **Music preservation** and **Balanced** profiles and no AI dependency;
- local AI separation with both models bundled in Windows packages;
- global/per-app routing policy and communication-audio bypass rules;
- fixed-capacity audio buffering and runtime degradation primitives;
- Standard/Pro System edition metadata and platform capability contracts;
- dependency, LOC, i18n, network-surface, coverage, license, repository-hygiene, and automatic-workflow-free policy gates;
- a Windows x64 componentized Audio Processing Object implementation under `native/windows/apo`;
- a render-only first-party Windows virtual-driver source/package boundary derived from a pinned and cryptographically identified Microsoft SysVAD subtree;
- local/manual-only Windows application + native component staging via `npm run build:windows`.

### AI separation

Windows packages bundle UVR MDX Inst HQ3 (the default player model, about 67 MB)
and Spleeter 2-stems FP32 (the system-wide model, about 76 MB), adding about
**143 MB** of model weights. AI works on first launch without a model download.
Existing saved player selections are preserved. Both use
MIT-licensed weights; retain Deezer/Spleeter and Ultimate Vocal Remover (UVR)
credits. ONNX Runtime is MIT; full licenses and attribution are in
[`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).

Auto uses ready AI for 44.1/48 kHz files, otherwise Classic DSP. System-wide AI
requires the separate **Use AI for system-wide audio** opt-in, always uses Spleeter
independently of the player selection, and
applies to the WASAPI relay, not physical APOs. It runs overlapping full-size
Spleeter windows every 500 ms and consumes their recent tails, reducing the
fixed AI delay to 1.15 seconds (about 1.3 seconds with device/reserve buffering)
at the cost of repeated inference. **video and games can still be noticeably out
of sync**. Stems stay separate for live slider
changes. Capture holes up to about 200 ms are bridged as silence; only
unrecoverable capture-timeline jumps restart AI buffering. Startup flags and
timestamp-only errors do not disable AI. A missed inference deadline is logged
and crossfades to DSP; toggle processing to retry. Events go to stderr and a bounded
`relay-ai.log` in the application log directory. Engine/opt-in changes restart the
relay. MDX remains a file-playback option because it may not sustain real time.

Builds fetch both models from the revision-pinned catalog URLs, check size limits
and SHA-256, and stage them as Tauri resources; no model binaries are committed.
`scripts/windows/build-windows.ps1` does this for both full and `-NoDrivers`
packages. Manual builds cache the downloads in `target/ai-model-cache`, keyed by
the catalog; restored files are always rehashed. Runtime prefers bundled files
and verifies hashes again before inference. Settings marks them **Bundled ·
installed** and hides Remove; the backend also rejects their removal. If bundled
files are absent or invalid (for example in development), consent-based download
to local application data remains available, as does removal of downloaded copies.
MDX measures initial separation throughput and, above roughly RTF 0.9, waits
upfront for a play-through reserve (10% rate margin plus a two-chunk tail/250 ms guard),
showing an estimated remaining wait. Seeking re-estimates for the remaining
track. Its unmixed stems use an automatically deleted private temporary disk
cache, keeping RAM bounded; ensure free disk space for decoded stems (about
0.77 MB per audio second at 48 kHz). Spleeter keeps its streaming prefetch path.

### Windows without drivers

- **Local files:** select local file playback and open an audio file in Voxveil. Audio goes directly through Voxveil to your output; no driver or system-wide routing is needed.
- **Other apps (spare-output endpoint relay):** select the automatic route. When no loaded Voxveil APO or supported virtual cable is available:
  1. Set an unused physical output (for example monitor HDMI or spare line-out) as the Windows default output.
  2. In Voxveil, choose a **different** physical output, such as your headphones.
  3. Enable processing. Restart or reroute apps that continue playing to their previous output.
  Do not listen to the spare output: it still carries unprocessed audio. This requires two distinct Windows render endpoints; it cannot capture and play back on the same device. The source shared format must be stereo 32-bit float (configure it in Windows Sound device properties). Unsupported formats produce an error rather than being processed.

Without a driver, the relay processes the whole mix on the Windows default output, including call/VoIP audio playing there while Processing is on. To keep calls untouched, set the call app (or the Windows default communications device) to a different output; per-app call bypass requires the APO.

Build on Windows with Visual Studio C++ Build Tools, Windows SDK, Rust and Node.js (no WDK required):

```powershell
npm run build:windows:driverless
```

The driverless package is staged in `dist/windows-x64/Voxveil-Driverless`, with no APO, virtual driver, privileged installer or system-audio component. Manual Build produces this package by default; enable `windows_drivers` to include the virtual driver/APO build (requires WDK). The existing full Windows build remains available.

### Windows system audio

Windows interception uses explicit backend precedence:

1. **Endpoint-scoped loaded Voxveil APO** — `VoxveilApo.dll` must have a real non-discovery AudioDG instance and `install-state.json` must show that Voxveil installed/bound the APO on the current Windows default render endpoint. A stale loaded instance on another endpoint does not win backend selection.
2. **Voxveil virtual endpoint relay** — otherwise, if a verified Voxveil virtual render endpoint is installed, it is preferred as the relay source.
3. **Driverless endpoint relay** — otherwise, loopback capture of the current default physical output relays to a different, explicitly selected physical output.

When Windows changes the default output away from an APO-installed physical endpoint while an old AudioDG graph remains alive, Voxveil does not treat the process-wide `loaded>0` counter as proof that the APO covers the new route. The APO app gate is disabled before virtual-relay processing so a stale instance cannot suppress relay fallback or double-process the relay destination.

The relay path is:

```text
Windows applications
  -> controlled source render endpoint (Voxveil Input or default physical output)
  -> WASAPI loopback capture
  -> Voxveil Rust DSP / optional AI
  -> selected physical output
```

The Classic DSP relay retains a persistent 512-frame / 128-hop spectral-center processor. It estimates center likelihood from stereo magnitude balance and phase coherence, protects bass/high-frequency detail and transients, and uses non-zero suppression floors so maximum vocal reduction does not hard-delete the center. **Music preservation** is the default; **Balanced** trades more centered-instrument attenuation for stronger vocal reduction. See `docs/specs/audio/classic-dsp.md`.

The selected physical output is stored by endpoint ID, virtual endpoints are excluded from the physical-output list, and Voxveil rejects a route that would render back into the interception endpoint. `ready` is reported only while the selected interception strategy is actually active. A missing relay source is `component-required`; installed-but-not-default routing or a missing safe sink is `routing-required`; relay startup/runtime failures are `faulted`.

The UI can open Windows Sound settings for manual routing. The relay intentionally does not mutate Windows defaults through undocumented `PolicyConfig` interfaces.

The first-party virtual driver exposes one render endpoint (`Voxveil Input`), no capture/microphone endpoint, and a stereo 48 kHz float32 path compatible with the same user-mode relay. Its INF applicability follows the exact pinned SysVAD sample boundary and is restricted to Windows 11 build 22621 (22H2) or later; Windows 10 system-wide processing remains available through the Tier 1 relay path where supported. The local WDK project does not test-sign itself. Its Microsoft SysVAD dependency is materialized only at build time after verifying both the pinned upstream commit and exact `audio/sysvad` tree SHA; the materialized source tree is ignored and is not vendored into this repository. Driver build tooling prepares and validates x64/Arm64 unsigned submission directories. Attestation CAB creation is an explicit release-boundary operation through `scripts/windows/new-driver-attestation-cab.ps1`, after which returned Microsoft-signed packages are independently verified and pilot versus retail staging remains separate. Microsoft attestation signing is treated as a pilot/direct-validation path, not as Windows Certified retail qualification.

The componentized APO uses the Windows 11 CAPX model while retaining older initialization compatibility:

- `native/windows/package/VoxveilApo.inf` installs the APO software component and COM/audio-engine registration;
- `native/windows/package/VoxveilApoExtension.inf.template` supports signed endpoint-interface CAPX binding;
- the Windows 11 CAPX context is `{63E268CE-4CBC-48E0-BEB6-55103316F477}`;
- the controllable Voxveil vocal-suppression effect is `{B9FD554E-8F72-4B20-9AB1-13F8E8BFDD02}`;
- discovery-only `IAudioSystemEffects3` instances increment `capx` diagnostics but never the `loaded` real-processing counter;
- Windows system-effect state and the Voxveil app master state are independent processing gates;
- production Windows 11 packages use the context-qualified CAPX association under `FX\0\{context}`;
- direct `voxveil-control.exe attach-effects` root-`FX\0` mutation is retained only for explicit development/legacy flows and is not the production CAPX path;
- `scripts/windows/probe-apo-capx.ps1` reads `loaded`, `capx`, `system-effect`, and heartbeat state without mutating the system;
- APO uninstall is scoped to the APO/Extension INF names recorded by its installer and does not fall back to deleting every Voxveil driver, so the independent first-party virtual driver is not removed accidentally.

The repository never represents unsigned or test-signed kernel/audio packages as retail-ready. Certificate purchase, identity vetting, Partner Center submission, Microsoft signing, HLK/WHCP qualification, and release validation are external release operations tied to the exact artifacts being shipped.

Build the Windows development package from an x64 Developer PowerShell with Visual Studio C++ Build Tools and the Windows Driver Kit installed:

```powershell
npm run build:windows
```

The staged output is written to `dist/windows-x64/Voxveil` by default. The `npm run build:windows` entrypoint performs a clean dependency install, runs `cargo test --workspace`, the UI/Node test suite, TypeScript typechecking, and the full repository quality gate, then compiles and validates the x64 first-party virtual-driver submission before invoking the Windows desktop packager with only dependency installation skipped. The packager reruns its focused Windows-audio and quality checks and builds/executes the native APO policy tests before compiling the control/APO projects, virtual-device helper, and Tauri executable and writing SHA-256 checksums. The unsigned driver submission is verification output only and is not silently staged as a distributable signed driver.

For a standalone virtual-driver build, use `npm run build:windows-driver:x64` (or the Arm64 variant). That command materializes the exact pinned SysVAD source after commit/tree verification, compiles the driver, and validates the submission directory; it does not perform certificate, Partner Center, or automatic attestation-CAB operations. See `docs/release/windows-driver-signing.md` for the explicit submission workflow.

For release-candidate staging, signed native packages are opt-in inputs and are verified before they replace development artifacts in the staged desktop package. Set only the inputs that are available for the release being assembled:

```powershell
$env:VOXVEIL_SIGNED_APO_DIR = 'C:\path\to\microsoft-signed-apo-package'
$env:VOXVEIL_SIGNED_DRIVER_DIR = 'C:\path\to\microsoft-signed-virtual-driver-package'
$env:VOXVEIL_SIGNED_DRIVER_RELEASE_CHANNEL = 'Retail'
npm run build:windows
```

`VOXVEIL_SIGNED_APO_DIR` must contain the matching production `VoxveilApo.inf`, `VoxveilApo.dll`, `VoxveilApo.cat`, `VoxveilApoExtension.inf`, and `VoxveilApoExtension.cat`. The build invokes `verify-signed-apo-package.ps1` through the staging wrapper, checks the fixed CAPX/Extension identities, catalog membership, x64 PE architecture, Microsoft catalog signatures, and the APO DLL PETrust/Authenticode signature before copying those files into `system-audio`. The stager also writes `apo-verification.json`; endpoint discovery requires that marker, and the elevated installer re-hashes all five signed artifacts against it immediately before PnP installation. If this variable is absent, the locally built APO artifacts remain development artifacts and must not be treated as a production-signed APO package.

`VOXVEIL_SIGNED_DRIVER_DIR` is independently validated by the virtual-driver staging gate. Retail is the default signed-driver release channel and requires matching external release evidence; pilot use must be selected explicitly with `VOXVEIL_SIGNED_DRIVER_RELEASE_CHANNEL=Pilot`.

Real Windows audio behavior still requires the hardware/OS verification matrices under `docs/testing/` before release. Retail claims additionally require the release gates under `docs/release/`.

## Privacy and networking

Voxveil processing is designed to work with no network connection. The application has no telemetry, analytics, remote fonts, cloud audio processing, or generic Tauri HTTP capability. Network-dependent developer operations such as package installation, advisory lookup, driver-source import, signing submission, and release publishing are build-time/repository operations rather than app runtime behavior.

### Optional AI model

Windows packages include reviewed, hash-pinned AI weights, verified again before inference. Settings shows them as bundled/installed and hides Remove. Without bundled files, the Engine and Settings screens offer consent-based downloads pinned to an approved revision, stored in local application data and verified before installation. Downloaded copies can be removed when no bundled copy is present. See `docs/specs/audio/ai-model-delivery.md`.
