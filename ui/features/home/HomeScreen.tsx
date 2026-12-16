import { useTranslation } from 'react-i18next';
import { classicIsolationLatency } from '../../app/estimatedLatency';
import { ScreenIntro } from '../../components/ScreenIntro';
import { RangeControl } from '../../components/RangeControl';
import { SegmentedControl } from '../../components/SegmentedControl';
import type { VoxveilModel } from '../../app/useVoxveilState';
import type { ProcessingBackendStatus, ProcessingLoad } from '../../lib/types';
import { SystemAudioEndpoints } from './SystemAudioEndpoints';
import { SystemAiNotice } from './SystemAiNotice';

const LOAD_KEYS: Record<ProcessingLoad, string> = {
  idle: 'status.idleLoad',
  low: 'status.lowLoad',
  medium: 'status.mediumLoad',
  high: 'status.highLoad',
};

function loadLabelKey(load: ProcessingLoad): string {
  return LOAD_KEYS[load];
}

const BACKEND_KEYS: Record<Exclude<ProcessingBackendStatus, 'ready' | 'component-required'>, string> = {
  'routing-required': 'processing.backendRoutingRequired',
  unsupported: 'processing.backendUnsupported',
  faulted: 'processing.backendFaulted',
};

function backendDescription(status: Exclude<ProcessingBackendStatus, 'ready'>, t: (key: string) => string): string {
  if (status === 'component-required') return t('systemAudio.backendDescription');
  return t(BACKEND_KEYS[status]);
}

export function HomeScreen({ model, aiModelReady }: { model: VoxveilModel; aiModelReady: boolean }) {
  const { t } = useTranslation();
  const { state } = model;
  const fileRouteSelected = state.audioRouteChoice === 'owned-file-playback';
  const aiRelayActive = state.systemAiStatus === 'running' || state.systemAiStatus === 'buffering';
  const latencyEstimate = aiRelayActive && !fileRouteSelected ? 12458
    : classicIsolationLatency(state, aiModelReady) ?? (
      fileRouteSelected && state.engine !== 'dsp' && aiModelReady
        ? (state.ai?.model === 'mdx-inst-hq3' ? 5921 : 11958)
        : state.estimatedLatencyMs
    );
  const showSystemAudio = !fileRouteSelected && (state.backendStatus === 'component-required'
    || state.backendStatus === 'routing-required'
    || state.backendKind !== null
    || model.systemAudioEndpoints.length > 0);

  return (
    <section className="screen" aria-labelledby="home-title">
      <ScreenIntro id="home-title" title={t('home.title')} description={t('home.description')} />

      {state.audioRouteError && <div className="backend-notice" role="alert">{state.audioRouteError}</div>}

      {fileRouteSelected ? (
        <div className="backend-notice" role="status">
          <strong>{t('systemAudio.ownedPlaybackRoute')}</strong>
          <span>{t('systemAudio.ownedPlaybackDescription')}</span>
        </div>
      ) : state.backendStatus !== 'ready' && (
        <div className="backend-notice" role="status">
          {!model.canStartProcessing && <strong>{t('processing.backendUnavailable')}</strong>}
          <span>{state.backendDetail ?? backendDescription(state.backendStatus, t)}</span>
        </div>
      )}

      {showSystemAudio && (
        <SystemAudioEndpoints
          endpoints={model.systemAudioEndpoints}
          backendStatus={state.backendStatus}
          backendKind={state.backendKind}
          audioRouteChoice={state.audioRouteChoice}
          physicalOutputs={model.physicalOutputs}
          selectedPhysicalOutputId={state.physicalOutputEndpointId}
          busy={model.systemAudioEndpointsBusy}
          installBusyId={model.systemAudioInstallBusyId}
          error={model.systemAudioInstallError}
          onRefresh={model.refreshSystemAudioEndpoints}
          onInstall={model.installSystemAudioEndpoint}
          onSelectPhysicalOutput={model.selectPhysicalOutput}
          onOpenSoundSettings={model.openWindowsSoundSettings}
        />
      )}

      <div className="primary-controls">
        <RangeControl id="vocals" label={t('processing.vocals')} value={state.vocalLevel} valueLabel={`${state.vocalLevel}%`} onChange={model.setVocalLevel} />
        <RangeControl id="quality" label={t('processing.quality')} value={state.quality} startLabel={t('processing.lowLatency')} endLabel={t('processing.highQuality')} onChange={model.setQuality} />
      </div>
      {!fileRouteSelected && state.ai?.systemWide && <SystemAiNotice status={state.systemAiStatus ?? 'off'} />}

      <div className="control-grid">
        <SegmentedControl label={t('processing.mode')} value={state.processingMode} onChange={model.setProcessingMode} options={[
          { value: 'all', label: t('processing.allOutput') },
          { value: 'per-app', label: t('processing.perApp'), disabled: fileRouteSelected || !state.perAppProcessingAvailable },
        ]} />
        <SegmentedControl label={t('processing.engine')} value={state.engine} onChange={model.setEngine} options={[
          { value: 'auto', label: t('engine.auto') },
          { value: 'dsp', label: t('engine.dsp') },
          { value: 'ai', label: t('engine.ai'), disabled: !aiModelReady },
        ]} />
      </div>

      {!aiModelReady && <p className="privacy-note">{t('aiPlayer.notReady')}</p>}
      <p className="privacy-note">{t('aiPlayer.playerOnly')}</p>
      <div className="status-strip" aria-label={t('status.current')}>
        <div><span>{t('status.latency')}</span><strong className="mono">~{latencyEstimate} ms</strong></div>
        <div><span>{t('status.load')}</span><strong>{t(loadLabelKey(state.load))}</strong></div>
        <div><span>{t('status.output')}</span><strong>{state.physicalOutput}</strong></div>
      </div>
    </section>
  );
}
