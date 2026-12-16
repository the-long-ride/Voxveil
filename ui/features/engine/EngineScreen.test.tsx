import { fireEvent, render, screen } from '@testing-library/react';
import { I18nextProvider } from 'react-i18next';
import { describe, expect, it } from 'vitest';
import { useVoxveilState } from '../../app/useVoxveilState';
import { getI18n } from '../../i18n';
import type { EngineKind } from '../../lib/types';
import { EngineScreen } from './EngineScreen';
import { useAiModelManager } from './useAiModelManager';

function Harness({ engine, installed = false, bundled = false }: { engine: EngineKind; installed?: boolean; bundled?: boolean }) {
  const model = useVoxveilState();
  const aiModel = useAiModelManager();
  return <EngineScreen
    model={{ ...model, state: { ...model.state, engine } }}
    aiModel={{ ...aiModel, status: { ...aiModel.status, installed, bundled } }}
  />;
}

function renderEngine(engine: EngineKind, installed = false, bundled = false) {
  return render(<I18nextProvider i18n={getI18n()}><Harness engine={engine} installed={installed} bundled={bundled} /></I18nextProvider>);
}

describe('Classic DSP Isolation selector', () => {
  it('starts on Music preservation and lets the user opt in to Isolation', () => {
    renderEngine('dsp');
    expect(screen.getByRole('button', { name: 'Music preservation' })).toHaveAttribute('aria-pressed', 'true');
    const isolation = screen.getByRole('button', { name: 'Vocal isolation' });
    expect(isolation).toHaveAttribute('aria-pressed', 'false');
    fireEvent.click(isolation);
    expect(isolation).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByText(/without AI.*Windows system effect uses Strong reduction/)).toBeInTheDocument();
  });

  it('does not offer Isolation while the AI engine is selected', () => {
    renderEngine('ai', true);
    expect(screen.queryByRole('button', { name: 'Vocal isolation' })).toBeNull();
  });

  it('keeps the Classic profile available in Auto with AI installed', () => {
    renderEngine('auto', true, true);
    expect(screen.getByRole('button', { name: 'Vocal isolation' })).toBeVisible();
  });
});
