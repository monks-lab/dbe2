// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { _resetModelsForTests, type ModelsStatus } from '../../services/ai/models';
import { loadAppSettings } from '../../services/appSettings';
import { ModelsPanel } from './ModelsPanel';
import { Walkthrough, walkthroughSeen } from '../Walkthrough';

vi.mock('../../utils/platform', async original => ({ ...(await original<object>()), inTauri: () => true, isTauriMobile: () => false }));

const llm = { id: 'a/b/m.gguf', repo: 'a/b', file: 'm.gguf', size: 2e9, kind: 'llm' as const, license: 'MIT', label: 'Model M', note: 'Small.' };
let status: ModelsStatus;
let calls: Array<[string, Record<string, unknown>]>;

beforeEach(() => {
  calls = [];
  status = {
    supported: true,
    installed: [],
    recommended: [llm],
    gpus: [],
    engines: [{ backend: 'cpu', size: 3e7, installed: false }],
    token: { set: false, source: null },
    folder: '',
  };
  mockIPC((cmd, args) => {
    calls.push([cmd, (args ?? {}) as Record<string, unknown>]);
    if (cmd === 'engine_call') return { settings: (args as { args: unknown[] }).args[0], activePreset: null, processingOptions: {} };
    if (cmd === 'models_status') return status;
    if (cmd === 'ai_status') return { available: status.installed.length > 0, model: 'm', reason: 'no language model is downloaded' };
    if (cmd === 'models_download') status = { ...status, installed: [llm] };
    if (cmd === 'models_set_token') status = { ...status, token: { set: true, source: 'stored' } };
    return null;
  });
});
afterEach(() => {
  cleanup();
  clearMocks();
  _resetModelsForTests();
});

const panel = () => render(<ModelsPanel settings={loadAppSettings()} update={() => undefined} />);

describe('ModelsPanel', () => {
  it('says cleaning is off until a model is downloaded, then uses it', async () => {
    panel();
    expect(await screen.findByText(/Data cleaning is off: no language model is downloaded/)).toBeTruthy();
    await act(async () => void fireEvent.click(await screen.findByRole('button', { name: /^Download Model M/ })));
    expect(await screen.findByText('In use')).toBeTruthy();
    expect(screen.getByText(/Ready: m cleans data/)).toBeTruthy();
    expect(calls.find(c => c[0] === 'models_download')?.[1]).toMatchObject({ repo: 'a/b', file: 'm.gguf', kind: 'llm', gpu: 'off' });
  });

  it('offers the graphics card only when one was found', async () => {
    const { unmount } = panel();
    await screen.findByRole('button', { name: /^Download Model M/ });
    expect(screen.queryByLabelText('Run models on')).toBeNull();
    unmount();
    status.gpus = [{ name: 'GeForce X', memoryMb: 4096, backend: 'cuda' }];
    panel();
    expect(await screen.findByLabelText('Run models on')).toBeTruthy();
    expect(screen.getByText(/GeForce X \(4 GB\)/)).toBeTruthy();
  });

  it('sends the token once and never shows it again', async () => {
    const { container } = panel();
    const box = await screen.findByLabelText('Hugging Face token');
    fireEvent.change(box, { target: { value: 'not-a-real-token' } });
    await act(async () => void fireEvent.submit(box.closest('form')!));
    await waitFor(() => expect(screen.getByText(/credential store/)).toBeTruthy());
    expect(container.innerHTML).not.toContain('not-a-real-token');
    expect(localStorage.getItem('dbe2.settings.v1') ?? '').not.toContain('not-a-real-token');
  });
});

describe('Walkthrough', () => {
  it('goes through every step, sets up models on the way, and is remembered', async () => {
    localStorage.removeItem('dbe2.walkthrough');
    const done = vi.fn();
    render(<Walkthrough onDone={done} />);
    const titles: string[] = [];
    for (;;) {
      titles.push(screen.getByRole('heading', { level: 2 }).textContent ?? '');
      if (titles.at(-1) === 'Get the AI models') expect(await screen.findByRole('button', { name: /^Download Model M/ })).toBeTruthy();
      const next = screen.queryByRole('button', { name: 'Next' });
      if (!next) break;
      await act(async () => void fireEvent.click(next));
    }
    expect(titles).toHaveLength(6);
    expect(walkthroughSeen()).toBe(false);
    fireEvent.click(screen.getByRole('button', { name: 'Done' }));
    expect(done).toHaveBeenCalled();
    expect(walkthroughSeen()).toBe(true);
  });
});
