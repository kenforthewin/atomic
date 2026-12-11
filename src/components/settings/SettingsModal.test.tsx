import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { useSettingsStore } from '../../stores/settings';
import { SettingsModal } from './SettingsModal';

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock('../../lib/transport', async (importOriginal) => ({
  ...await importOriginal<typeof import('../../lib/transport')>(),
  getTransport: () => ({ invoke, isConnected: () => false }),
  isLocalServer: () => true,
}));
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn().mockResolvedValue('signed_in'),
}));

describe('AI provider settings', () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(async () => {
    vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
    invoke.mockReset();
    useSettingsStore.setState({
      settings: { provider: 'openai_compat', llm_provider: 'codex_cli' },
      sources: {},
      error: null,
    });
    container = document.createElement('div');
    document.body.appendChild(container);
    root = createRoot(container);
    await act(async () => {
      root.render(<SettingsModal isOpen initialTab="ai" onClose={() => {}} />);
    });
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  async function clickOption(label: string) {
    const button = Array.from(document.querySelectorAll('button')).find(
      (item) => item.textContent?.trim() === label,
    );
    expect(button).toBeDefined();
    await act(async () => button!.click());
  }

  it('keeps Codex selected when saving the replacement provider fails', async () => {
    invoke.mockRejectedValueOnce(new Error('Save failed'));
    vi.spyOn(console, 'error').mockImplementation(() => {});

    await clickOption('OpenAI Codex CLI');
    await clickOption('OpenRouter');

    expect(invoke.mock.calls).toEqual([
      ['set_setting', { key: 'provider', value: 'openrouter' }],
    ]);
    expect(useSettingsStore.getState().settings).toMatchObject({
      provider: 'openai_compat',
      llm_provider: 'codex_cli',
    });
    expect(document.body.textContent).toContain('Failed to save setting');
  });

  it('changes the embedding provider without changing the selected CLI', async () => {
    invoke.mockResolvedValueOnce(undefined);

    await clickOption('OpenAI Compatible');
    await clickOption('OpenRouter');

    expect(invoke.mock.calls).toEqual([
      ['set_setting', { key: 'provider', value: 'openrouter' }],
    ]);
    expect(useSettingsStore.getState().settings).toMatchObject({
      provider: 'openrouter',
      llm_provider: 'codex_cli',
    });
  });
});
