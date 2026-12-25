// @vitest-environment jsdom
/**
 * The app (Tauri) never runs the WebAssembly engine: every engine call goes to the backend. This renders the desktop
 * interface as the app does, with Tauri's IPC mocked and `engine_call` answered by the engine (loaded here only to
 * stand in for the backend). Any direct `engine()` call from the interface throws, as it would in the app, and the
 * workspace's error boundary would show it.
 */
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from 'vitest';
import { act, cleanup, configure, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { createElement } from 'react';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import * as wasm from '../engine/pkg/dbe2_wasm.js';

function backend<T>(method: string, args: unknown[]): T {
  const r = JSON.parse(wasm.call(method, JSON.stringify(args))) as { ok?: T; err?: string };
  if (r.err !== undefined) throw new Error(r.err);
  return r.ok as T;
}

// The whole app is loaded here while other test files keep every core busy: wait for things, with room.
configure({ asyncUtilTimeout: 20_000 });
vi.setConfig({ testTimeout: 60_000 });

const THRESHOLDS = { accept: 0.4, margin: 0.02, floor: 0.3 };
const calls: string[] = [];
/** The backend's uploads; Tauri sends the file name in a header the mock does not see, so tests name them in order. */
const uploads: Array<{ name: string; bytes: Uint8Array }> = [];
let uploadNames: string[] = [];
/** What the backend's cleaning agent decides; an error stands for a crash. */
let review: (() => unknown) | null = null;
let prepared: Record<string, unknown> = {};
/** The progress channel each command of a run was given. */
const channels: unknown[] = [];
/** Whether the backend has a language model. */
let ai: { available: boolean; model?: string; reason?: string } = { available: true, model: 'test-model' };

beforeAll(() => {
  (globalThis as unknown as { ResizeObserver?: unknown }).ResizeObserver ??= class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
  (globalThis as unknown as { DOMMatrixReadOnly?: unknown }).DOMMatrixReadOnly ??= class {
    m22 = 1;
  };
  mockIPC((cmd, payload) => {
    const p = (payload ?? {}) as Record<string, unknown>;
    if (/^engine_(review|prepare|finish)$/.test(cmd)) channels.push(p.onProgress);
    if (cmd === 'engine_call') {
      calls.push(String(p.method));
      return backend(String(p.method), (p.args as unknown[]) ?? []);
    }
    if (cmd === 'nl_resolve') {
      const prep = backend<{ earlyResolution?: unknown }>('nl.prepareResolve', [p.text, 'lexical']);
      return prep.earlyResolution ?? backend('nl.finalizeResolve', [prep, null, null, null, null, THRESHOLDS]);
    }
    if (cmd === 'nl_warm') throw new Error('no model in tests');
    if (cmd === 'take_opened_files') return [];
    if (cmd === 'engine_upload') {
      const body = payload as unknown;
      const bytes = typeof body === 'string' ? Uint8Array.from(atob(body), c => c.charCodeAt(0)) : new Uint8Array(body as ArrayBuffer);
      uploads.push({ name: uploadNames[uploads.length] ?? `file${uploads.length}.csv`, bytes });
      return uploads.length - 1;
    }
    if (cmd === 'ai_status') return ai;
    if (cmd === 'engine_review') return review?.() ?? null;
    if (cmd === 'engine_prepare') {
      prepared = p.options as Record<string, unknown>;
      const files = (p.uploads as number[]).map(i => uploads[i]);
      return JSON.parse(
        wasm.prepare(
          JSON.stringify(files.map(f => f.name)),
          files.map(f => f.bytes),
          JSON.stringify(p.operations),
          JSON.stringify(p.options),
          () => undefined,
        ),
      );
    }
    if (cmd === 'engine_finish') {
      const r = JSON.parse(
        wasm.finish(p.session as number, p.answers ? JSON.stringify(p.answers) : '', (p.namerError as string) ?? '', () => undefined),
      ) as { ok?: unknown; err?: string };
      if (r.err !== undefined) throw new Error(r.err);
      return r.ok;
    }
    return null;
  });
});

afterAll(() => clearMocks());
afterEach(() => {
  cleanup();
  calls.length = 0;
  uploads.length = 0;
  channels.length = 0;
  review = null;
  ai = { available: true, model: 'test-model' };
  window.history.pushState({}, '', '/');
});

async function renderApp() {
  const { loadOperationsCatalog } = await import('../config/operations');
  await loadOperationsCatalog();
  const { default: App } = await import('../App');
  render(createElement(App));
  fireEvent.click(await screen.findByRole('button', { name: 'Start' }));
  const pane = document.querySelector('.nf-tab-pane:not([hidden])') as HTMLElement;
  return { pane, palette: await within(pane).findByTestId('operation-palette') };
}

const settle = () => act(() => new Promise(r => setTimeout(r, 20)));

describe('the app reaches the engine only through the backend', () => {
  it('refuses the WebAssembly engine inside the app', async () => {
    const { engine } = await import('../engine');
    expect(() => engine('workflow.operations')).toThrow(/not used in the app/);
  });

  it('builds a pipeline from the palette with the engine deciding what is ready', async () => {
    const { pane, palette } = await renderApp();
    await settle();
    const button = (name: string) => within(palette).getByRole('button', { name: new RegExp(`^${name}\\.`) });
    await act(async () => {
      fireEvent.click(button('Data Loader'));
      await new Promise(r => setTimeout(r, 20));
    });
    await act(async () => {
      fireEvent.click(button('Data Cleaner'));
      await new Promise(r => setTimeout(r, 20));
    });
    // Clicking a step whose prerequisites are missing adds them too.
    await act(async () => {
      fireEvent.click(button('SQL Generator'));
      await new Promise(r => setTimeout(r, 50));
    });
    expect(within(pane).queryByText(/Error in workspace/i)).toBeNull();
    expect(calls).toContain('workflow.dispatch');
  });

  it('grays out data cleaning while there is no language model, and still adds the step', async () => {
    ai = { available: false, reason: 'no language model is downloaded' };
    const { refreshAi } = await import('../services/ai/models');
    const { palette } = await renderApp();
    await act(() => refreshAi());
    const cleaner = within(palette).getByRole('button', { name: /^Data Cleaner\. .*no language model is downloaded/ });
    expect(cleaner.hasAttribute('data-off')).toBe(true);
    await act(async () => {
      fireEvent.click(cleaner);
      await new Promise(r => setTimeout(r, 30));
    });
    expect(cleaner.getAttribute('data-state')).toBe('added');
  });

  it('plans from a typed request and explains each added step', async () => {
    const { pane } = await renderApp();
    const input = within(pane).getByLabelText(/describe the pipeline/i);
    fireEvent.change(input, { target: { value: 'generate sql' } });
    await act(async () => {
      fireEvent.submit(input.closest('form')!);
      await new Promise(r => setTimeout(r, 50));
    });
    const steps = await within(pane).findByRole('list', { name: 'Pipeline steps' });
    expect(within(steps).getByText('Data Loader').getAttribute('title')).toMatch(/Added because SQL Generator requires it/);
    expect(within(pane).queryByText(/Error in workspace/i)).toBeNull();
  });

  it('runs a file and shows every result view, including the diagrams and a rename', async () => {
    const { saveAppSettings } = await import('../services/appSettings');
    await saveAppSettings({ erdNotation: 'all' });
    const { pane, palette } = await renderApp();
    await settle();
    for (const op of ['3NF', 'ERD Generator', 'SQL Generator', 'Report Generator']) {
      await act(async () => {
        fireEvent.click(within(palette).getByRole('button', { name: new RegExp(`^${op}\\.`) }));
      });
      await waitFor(() => expect(within(palette).getByRole('button', { name: new RegExp(`^${op}\\.`) }).getAttribute('data-state')).toBe('added'));
    }
    // order_id -> customer_id -> customer_city: 3NF splits out the customer columns into a relation that can be renamed.
    const lines = ['order_id,customer_id,customer_city,total'];
    for (let i = 1; i <= 40; i++) lines.push(`${i},${(i % 5) + 1},city${(i % 5) + 1},${i * 3}`);
    const csv = lines.join('\n');
    uploadNames = ['orders.csv'];
    const status = { provider: 'models', model: 'test-model', connected: true, tables: 1, asked: 1, error: null };
    review = () => ({ decisions: {}, status });
    await act(async () => {
      fireEvent.change(within(pane).getByTestId('files-add-input'), {
        target: { files: [new File([csv], 'orders.csv', { type: 'text/csv' })] },
      });
    });
    await within(pane).findByText('orders.csv');
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Run the pipeline steps on the canvas' }));
      await new Promise(r => setTimeout(r, 50));
    });
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'View results' }));
      await new Promise(r => setTimeout(r, 50));
    });
    await waitFor(() => expect(calls).toContain('result.views'));
    // The cleaning agent worked first; its decisions reach the analysis and its outcome reaches the page.
    expect(prepared).toMatchObject({ reviewDecisions: {}, reviewStatus: status });
    expect(await screen.findByText(/Cleaned by test-model/)).toBeTruthy();
    // Tauri closes a channel when its command ends, so each command needs its own.
    expect(channels).toHaveLength(3);
    expect(new Set(channels).size).toBe(3);
    const open = async (name: RegExp) => {
      await act(async () => {
        fireEvent.click(await screen.findByRole('button', { name }));
        await new Promise(r => setTimeout(r, 30));
      });
    };
    // Every section of the output page, each drawn from the backend's views.
    for (const section of [/^Overview/, /^Normal Forms/, /^Functional Dependencies/, /^Cardinality/, /^Keys/, /^Quality/, /^SQL Schema/, /^Full Report/, /^Generated Files/, /^ERD Diagram/]) {
      await open(section);
    }
    // The four notations are built by the backend ("All notations" in Settings puts the switcher on the page).
    const notations = within(await screen.findByRole('group', { name: 'ER notation' }));
    for (const b of notations.getAllByRole('button')) {
      await act(async () => {
        fireEvent.click(b);
        await new Promise(r => setTimeout(r, 30));
      });
    }
    expect(calls).toContain('erd.model');
    // Renaming a relation: the backend computes the signature the name is remembered by.
    await open(/^Normal Forms/);
    await act(async () => {
      fireEvent.click(screen.getByRole('tab', { name: /^3NF/ }));
      await new Promise(r => setTimeout(r, 30));
    });
    await act(async () => {
      fireEvent.click(screen.getAllByRole('button', { name: 'rename' })[0]);
      await new Promise(r => setTimeout(r, 10));
    });
    const box = screen.getByLabelText('Relation name');
    await act(async () => {
      fireEvent.change(box, { target: { value: 'Orders' } });
      fireEvent.keyDown(box, { key: 'Enter' });
      await new Promise(r => setTimeout(r, 30));
    });
    expect(calls).toContain('naming.relationSignature');
    expect(screen.queryByText(/not used in the app/i)).toBeNull();
    expect(screen.queryByText(/Something went wrong|Error in/i)).toBeNull();
  });

  it('runs on the phone interface (Android) the same way', async () => {
    const agent = Object.getOwnPropertyDescriptor(Navigator.prototype, 'userAgent');
    Object.defineProperty(navigator, 'userAgent', { value: 'Mozilla/5.0 (Linux; Android 14) Mobile', configurable: true });
    try {
      const { isTauriMobile } = await import('../utils/platform');
      expect(isTauriMobile()).toBe(true);
      const { loadOperationsCatalog } = await import('../config/operations');
      await loadOperationsCatalog();
      const { default: MobileApp } = await import('../mobile/MobileApp');
      render(createElement(MobileApp));
      const nav = within(await screen.findByRole('navigation', { name: 'Screens' }));

      const lines = ['order_id,customer_id,customer_city,total'];
      for (let i = 1; i <= 40; i++) lines.push(`${i},${(i % 5) + 1},city${(i % 5) + 1},${i * 3}`);
      uploadNames = ['orders.csv'];
      fireEvent.click(nav.getByRole('button', { name: /Data/ }));
      await act(async () => {
        fireEvent.change(document.querySelector('input[type="file"]')!, {
          target: { files: [new File([lines.join('\n')], 'orders.csv', { type: 'text/csv' })] },
        });
        await new Promise(r => setTimeout(r, 30));
      });

      fireEvent.click(nav.getByRole('button', { name: /Pipeline/ }));
      await waitFor(() => expect(screen.getByRole('checkbox', { name: /^Report Generator/ }).getAttribute('aria-checked')).toBe('true'));
      await act(async () => {
        fireEvent.click(screen.getByRole('checkbox', { name: /^BCNF/ }));
        await new Promise(r => setTimeout(r, 30));
      });
      await waitFor(() => expect(screen.getByRole('checkbox', { name: /^BCNF/ }).getAttribute('aria-checked')).toBe('true'));
      await act(async () => {
        fireEvent.click(screen.getByRole('button', { name: /^Run/ }));
        await new Promise(r => setTimeout(r, 50));
      });
      const sections = within(await screen.findByRole('tablist', { name: 'Result sections' }));
      for (const tab of sections.getAllByRole('tab')) {
        await act(async () => {
          fireEvent.click(tab);
          await new Promise(r => setTimeout(r, 30));
        });
      }
      expect(calls).toContain('result.views');
      expect(calls).toContain('workflow.dispatch');
      expect(screen.queryByText(/not used in the app/i)).toBeNull();
      expect(screen.queryByText(/Something went wrong|Error in/i)).toBeNull();
    } finally {
      if (agent) Object.defineProperty(navigator, 'userAgent', agent);
      else delete (navigator as unknown as { userAgent?: string }).userAgent;
    }
  });
});
