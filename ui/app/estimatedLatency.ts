import type { EngineKind, VoxveilState } from '../lib/types';

export function estimatedLatency(engine: EngineKind, quality: number): number {
  if (engine === 'dsp') return Math.round(8 + quality * 0.22);
  if (engine === 'ai') return Math.round(55 + quality * 1.35);
  return Math.round(24 + quality * 0.72);
}

type IsolationEstimateState = Pick<VoxveilState,
  'engine' | 'classicSuppressionProfile' | 'audioRouteChoice' | 'playback' | 'backendKind' | 'backendStatus' | 'ai' | 'systemAiStatus'>;

/** Estimated algorithm delay, not measured device, buffer, or end-to-end latency. */
export function classicIsolationLatency(state: IsolationEstimateState, aiModelReady: boolean): number | null {
  if (state.classicSuppressionProfile !== 'isolation' || state.engine === 'ai') return null;
  if (state.audioRouteChoice === 'owned-file-playback') {
    const rate = state.playback.sampleRate;
    // Auto may choose AI only at 44.1/48 kHz. Until a track's rate is known, don't override its estimate.
    if (state.engine === 'auto' && aiModelReady && (rate === null || rate === 44_100 || rate === 48_000)) return null;
    return rate !== null && Number.isFinite(rate) && rate >= 8_000
      ? Math.round((rate > 50_000 ? 8_191 : 4_095) * 1_000 / rate)
      : 90;
  }
  if (state.audioRouteChoice === 'physical-apo' || state.backendStatus !== 'ready'
    || (state.backendKind !== 'voxveil-cable-relay' && state.backendKind !== 'endpoint-relay')
    || (state.engine === 'auto' && state.ai?.systemWide && state.systemAiStatus !== 'unavailable')) return null;
  return 90;
}
