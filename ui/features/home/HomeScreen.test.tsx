import { render, screen } from '@testing-library/react';
import { I18nextProvider } from 'react-i18next';
import { describe, expect, it, vi } from 'vitest';
import { getI18n } from '../../i18n';
import type { VoxveilModel } from '../../app/useVoxveilState';
import { nativeState } from '../../app/voxveilStateTestFixtures';
import type { ProcessingBackendStatus, VoxveilState, WindowsInterceptionKind } from '../../lib/types';
import { HomeScreen } from './HomeScreen';

function renderHome(backendKind: WindowsInterceptionKind, backendStatus: ProcessingBackendStatus, canStartProcessing: boolean, backendDetail = 'Relay is configured and ready to start', aiReady = false, fileRoute = false, overrides: Partial<VoxveilState> = {}) {
  const model: VoxveilModel = {
    state: {
      ...nativeState, audioRouteChoice: fileRoute ? 'owned-file-playback' : 'legacy-automatic', masterEnabled: false,
      backendKind, backendStatus, backendDetail, ...overrides,
    },
    canStartProcessing,
    systemAudioEndpoints: [], physicalOutputs: [],
    systemAudioEndpointsBusy: false, systemAudioInstallBusyId: null, systemAudioInstallError: null,
    setVocalLevel: vi.fn(), setQuality: vi.fn(),
    setProcessingMode: vi.fn(), setEngine: vi.fn(), setAiPreferences: vi.fn(),
    refreshSystemAudioEndpoints: vi.fn(), installSystemAudioEndpoint: vi.fn(),
    selectPhysicalOutput: vi.fn(), openWindowsSoundSettings: vi.fn(),
    audioRouteError: null, processingOperationError: null, playbackOperationError: null,
    openAudioFile: vi.fn(async () => {}), pausePlayback: vi.fn(async () => {}),
    resumePlayback: vi.fn(async () => {}), seekPlayback: vi.fn(async () => {}), stopPlayback: vi.fn(async () => {}),
    setAudioRoute: vi.fn(async () => {}), setMasterEnabled: vi.fn(),
    setClassicSuppressionProfile: vi.fn(), setOutputMode: vi.fn(), setAppEnabled: vi.fn(),
  };
  render(<I18nextProvider i18n={getI18n()}><HomeScreen model={model} aiModelReady={aiReady} /></I18nextProvider>);
}

describe('Home readiness notice', () => {
  it('enables Auto and AI for file playback when the selected model and runtime are ready', () => {
    renderHome('endpoint-relay', 'ready', false, '', true, true);
    expect(screen.getByRole('button', { name: 'Auto' })).toBeEnabled();
    expect(screen.getByRole('button', { name: 'AI' })).toBeEnabled();
  });
  it('disables AI with an explanation while retaining Auto and DSP', () => {
    renderHome('endpoint-relay', 'ready', false, '', false, true);
    expect(screen.getByRole('button', { name: 'Auto' })).toBeEnabled();
    expect(screen.getByRole('button', { name: 'Classic DSP' })).toBeEnabled();
    expect(screen.getByRole('button', { name: 'AI' })).toBeDisabled();
    expect(screen.getByText(/AI is unavailable.*selected model/)).toBeInTheDocument();
  });
  it.each(['endpoint-relay', 'voxveil-cable-relay'] as const)('shows the configured %s detail without a readiness title', (kind) => {
    renderHome(kind, 'routing-required', true);
    expect(screen.queryByText('Ready')).toBeNull();
    expect(screen.getByText('Relay is configured and ready to start')).toBeInTheDocument();
    expect(screen.queryByText('Processing unavailable')).toBeNull();
  });

  it('shows the cable-not-default instruction without claiming readiness', () => {
    const instruction = 'Set Voxveil Input as the Windows default output, then return to Voxveil';
    renderHome('voxveil-cable-relay', 'routing-required', true, instruction);
    expect(screen.getByText(instruction)).toBeInTheDocument();
    expect(screen.queryByText('Ready')).toBeNull();
    expect(screen.queryByText('Processing unavailable')).toBeNull();
  });

  it('still marks a relay with missing routing prerequisites as unavailable', () => {
    renderHome('endpoint-relay', 'routing-required', false);
    expect(screen.getByText('Processing unavailable')).toBeInTheDocument();
  });

  it('does not show an unavailable notice for a running endpoint relay', () => {
    renderHome('endpoint-relay', 'ready', true);
    expect(screen.queryByText('Processing unavailable')).toBeNull();
  });

  it('keeps relay faults visible', () => {
    renderHome('endpoint-relay', 'faulted', false);
    expect(screen.getByText('Processing unavailable')).toBeInTheDocument();
  });
});


describe('Isolation’s active-route latency', () => {
  const isolation = { engine: 'dsp', classicSuppressionProfile: 'isolation' } as const;

  it('uses the fixed 4,095-sample delay for actual 48 kHz file playback', () => {
    renderHome('endpoint-relay', 'ready', false, '', false, true, {
      ...isolation, playback: { ...nativeState.playback, sampleRate: 48_000 },
    });
    expect(screen.getByText('~85 ms')).toBeInTheDocument();
  });

  it('reports an estimate for a ready relay with an unknown exact sample rate', () => {
    renderHome('voxveil-cable-relay', 'ready', true, '', false, false, isolation);
    expect(screen.getByText('~90 ms')).toBeInTheDocument();
  });

  it('does not claim the separator delay on the native APO fallback', () => {
    renderHome('apo', 'ready', true, '', false, false, isolation);
    expect(screen.getByText('~42 ms')).toBeInTheDocument();
  });

  it('keeps the existing live AI estimate when AI is running', () => {
    renderHome('endpoint-relay', 'ready', true, '', false, false, { ...isolation, engine: 'auto', systemAiStatus: 'running' });
    expect(screen.getByText('~12458 ms')).toBeInTheDocument();
  });
});

it('shows the ordinary system instructions when no audio component is installed', () => {
  renderHome('endpoint-relay', 'component-required', false, '', false, false, { backendDetail: null });
  expect(screen.getByText('Processing unavailable')).toBeInTheDocument();
  expect(screen.getAllByText(/Voxveil uses its native APO/).length).toBeGreaterThan(0);
});

it('keeps the existing buffering notice and system AI estimate', () => {
  renderHome('endpoint-relay', 'ready', true, '', true, false, {
    ai: { model: 'mdx-inst-hq3', systemWide: true }, systemAiStatus: 'buffering',
  });
  expect(screen.getByText('~12458 ms')).toBeInTheDocument();
});
