import { describe, expect, it } from 'vitest';
import type { VoxveilState } from '../lib/types';
import { classicIsolationLatency, estimatedLatency } from './estimatedLatency';
import { nativeState } from './voxveilStateTestFixtures';

const classic: VoxveilState = {
  ...nativeState, engine: 'dsp', classicSuppressionProfile: 'isolation',
  audioRouteChoice: 'legacy-automatic', backendKind: 'endpoint-relay',
};

function file(rate: number | null, engine: VoxveilState['engine'] = 'dsp'): VoxveilState {
  return { ...classic, engine, audioRouteChoice: 'owned-file-playback', playback: { ...classic.playback, sampleRate: rate } };
}

describe('Classic Isolation DSP latency', () => {
  it.each([[44_100, 93], [48_000, 85], [96_000, 85], [192_000, 43]])('converts the fixed delay at %i Hz to %i ms', (rate, ms) => {
    expect(classicIsolationLatency(file(rate), true)).toBe(ms);
  });

  it.each([null, Number.NaN, 0])('does not promise a measured delay for unusable rate %s', (rate) => {
    expect(classicIsolationLatency(file(rate), false)).toBe(90);
  });

  it.each([null, 44_100, 48_000])('does not override ready AI with Auto at eligible or unknown rate %s', (rate) => {
    expect(classicIsolationLatency(file(rate, 'auto'), true)).toBeNull();
  });

  it('reports Classic in Auto when the rate cannot run AI or its model is unavailable', () => {
    expect(classicIsolationLatency(file(96_000, 'auto'), true)).toBe(85);
    expect(classicIsolationLatency(file(44_100, 'auto'), false)).toBe(93);
  });

  it('gates the estimate to a ready Classic path and keeps the AI and APO fallback estimates', () => {
    expect(classicIsolationLatency(classic, false)).toBe(90);
    expect(classicIsolationLatency({ ...classic, engine: 'auto' }, true)).toBe(90);
    expect(classicIsolationLatency({ ...classic, engine: 'ai' }, true)).toBeNull();
    expect(classicIsolationLatency({ ...classic, classicSuppressionProfile: 'strong' }, false)).toBeNull();
    expect(classicIsolationLatency({ ...classic, backendStatus: 'routing-required' }, false)).toBeNull();
    expect(classicIsolationLatency({ ...classic, backendKind: null }, false)).toBeNull();
    expect(classicIsolationLatency({ ...classic, backendKind: 'apo' }, false)).toBeNull();
    expect(classicIsolationLatency({ ...classic, audioRouteChoice: 'physical-apo' }, false)).toBeNull();
    expect(classicIsolationLatency({ ...classic, engine: 'auto', ai: { model: 'mdx-inst-hq3', systemWide: true } }, true)).toBeNull();
  });

  it('uses Isolation in system Auto when native AI explicitly reports no available configuration', () => {
    const auto = { ...classic, engine: 'auto', ai: { model: 'mdx-inst-hq3', systemWide: true } } as const;
    expect(classicIsolationLatency({ ...auto, systemAiStatus: 'unavailable' }, true)).toBe(90);
    for (const status of ['off', 'buffering', 'running', 'fell-behind', 'failed'] as const) {
      expect(classicIsolationLatency({ ...auto, systemAiStatus: status }, true)).toBeNull();
    }
  });

  it('keeps the existing estimate for unchanged engines', () => {
    expect(estimatedLatency('auto', 50)).toBe(60);
    expect(estimatedLatency('dsp', 50)).toBe(19);
    expect(estimatedLatency('ai', 50)).toBe(123);
  });
});
