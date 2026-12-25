/**
 * AI models of the desktop app: which are downloaded, downloads in progress, and whether a language model can be used
 * (`src-tauri/src/models`). Downloads belong to the app, not to a page, so they go on while Settings is closed.
 */
import { Channel, invoke } from '@tauri-apps/api/core';
import { inTauri, isTauriMobile } from '../../utils/platform';
import { loadAppSettings, saveAppSettings, subscribeAppSettings } from '../appSettings';
import { toast } from '../notify';

export type ModelKind = 'llm' | 'decision';
export type GpuBackend = 'cuda' | 'vulkan';

export interface InstalledModel {
  id: string;
  repo: string;
  file: string;
  size: number;
  kind: ModelKind;
}
export interface RecommendedModel extends InstalledModel {
  license: string;
  label: string;
  note: string;
}
export interface ModelsStatus {
  supported: boolean;
  installed: InstalledModel[];
  recommended: RecommendedModel[];
  gpus: Array<{ name: string; memoryMb: number; backend: GpuBackend }>;
  engines: Array<{ backend: 'cpu' | GpuBackend; size: number; installed: boolean }>;
  token: { set: boolean; source: 'stored' | 'session' | 'environment' | null };
  folder: string;
}
export interface AiStatus {
  available: boolean;
  provider?: string;
  model?: string | null;
  decision?: string | null;
  reason?: string | null;
}
export interface Download {
  label: string;
  done: number;
  total: number;
}
export interface FoundModel {
  repo: string;
  downloads: number;
  license: string | null;
  gated: boolean;
}

interface State {
  /** Null until it is first known (and always in the browser and on phones). */
  models: ModelsStatus | null;
  ai: AiStatus;
  /** Null while `ai` has not been asked for yet: nothing is grayed out before the answer. */
  checked: boolean;
  downloads: Record<string, Download>;
}

/** Only the desktop app can run models. */
export const canRunModels = () => inTauri() && !isTauriMobile();

const elsewhere = (): AiStatus => ({
  available: false,
  reason: isTauriMobile() ? 'phones cannot run a language model' : 'the browser version cannot run a language model; use the desktop app',
});

let state: State = { models: null, ai: { available: false }, checked: false, downloads: {} };
const listeners = new Set<() => void>();

function set(patch: Partial<State>) {
  state = { ...state, ...patch };
  listeners.forEach(l => l());
}

export const modelsState = () => state;

const AI_KEYS = ['aiReview', 'aiLlm', 'aiDecision', 'aiGpu', 'aiLocalUrl', 'aiLocalModel', 'aiClaudeModel'] as const;
let watched = '';
let unwatch: (() => void) | null = null;

function choices(): string {
  const s = loadAppSettings();
  return JSON.stringify(AI_KEYS.map(k => s[k]));
}

/** Follows the AI settings while anything shows the state. */
export function subscribeModels(listener: () => void): () => void {
  listeners.add(listener);
  if (!unwatch) {
    watched = choices();
    unwatch = subscribeAppSettings(() => {
      const now = choices();
      if (now === watched) return;
      watched = now;
      void refreshAi();
    });
    void refreshAi();
  }
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) {
      unwatch?.();
      unwatch = null;
    }
  };
}

const text = (e: unknown) => (e instanceof Error ? e.message : String(e));

/** Whether a language model is available with these options (default: the settings). */
export async function aiStatus(options: object = loadAppSettings()): Promise<AiStatus> {
  if (!canRunModels()) return elsewhere();
  try {
    return await invoke<AiStatus>('ai_status', { options });
  } catch (e) {
    return { available: false, reason: text(e) };
  }
}

let asked = 0;
export async function refreshAi(): Promise<void> {
  const mine = ++asked;
  const ai = await aiStatus();
  if (mine === asked) set({ ai, checked: true });
}

export async function refreshModels(): Promise<void> {
  if (!canRunModels()) return;
  try {
    set({ models: await invoke<ModelsStatus>('models_status') });
  } catch (e) {
    toast('error', `The model list could not be read: ${text(e)}`);
  }
  await refreshAi();
}

async function track(id: string, name: string, work: (progress: Channel<Download>) => Promise<unknown>): Promise<boolean> {
  if (state.downloads[id]) return false;
  const progress = new Channel<Download>();
  progress.onmessage = p => state.downloads[id] && set({ downloads: { ...state.downloads, [id]: p } });
  set({ downloads: { ...state.downloads, [id]: { label: name, done: 0, total: 0 } } });
  let ok = false;
  try {
    await work(progress);
    ok = true;
    toast('success', `${name} is ready`);
  } catch (e) {
    if (text(e) === 'cancelled') toast('info', `${name}: paused. Download it again to continue where it stopped.`);
    else toast('error', `${name}: ${text(e)}`);
  }
  const { [id]: _done, ...rest } = state.downloads;
  set({ downloads: rest });
  await refreshModels();
  return ok;
}

export async function downloadModel(repo: string, file: string, kind: ModelKind): Promise<void> {
  const gpu = loadAppSettings().aiGpu;
  const id = `${repo}/${file}`;
  const ok = await track(id, file.replace(/\.gguf$/i, ''), onProgress => invoke('models_download', { repo, file, kind, gpu, onProgress }));
  if (ok) await saveAppSettings(kind === 'llm' ? { aiLlm: id } : { aiDecision: id });
}

/** Switches what runs the models; a graphics card's engine is downloaded first. */
export async function chooseGpu(gpu: 'off' | GpuBackend): Promise<void> {
  const engine = state.models?.engines.find(e => e.backend === (gpu === 'off' ? 'cpu' : gpu));
  if (engine && !engine.installed) {
    const name = gpu === 'off' ? 'Processor engine' : gpu === 'cuda' ? 'CUDA engine' : 'Vulkan engine';
    if (!(await track(`engine/${gpu}`, name, onProgress => invoke('models_install_engine', { gpu, onProgress })))) return;
  }
  await saveAppSettings({ aiGpu: gpu });
}

export const cancelDownload = (id: string) => void invoke('models_cancel', { id }).catch(() => undefined);

export async function deleteModel(id: string): Promise<void> {
  try {
    await invoke('models_delete', { id });
  } catch (e) {
    toast('error', text(e));
  }
  await refreshModels();
}

export const searchModels = (query: string, kind: ModelKind) => invoke<FoundModel[]>('models_search', { query, kind });
export const modelFiles = (repo: string) => invoke<{ repo: string; files: Array<{ file: string; size: number }> }>('models_files', { repo });

/** Saves the token in the system's credential store; empty removes it. It never comes back to the interface. */
export async function saveToken(value: string): Promise<boolean> {
  try {
    await invoke('models_set_token', { value });
  } catch (e) {
    toast('error', text(e));
    return false;
  }
  await refreshModels();
  return true;
}

export function fileSize(bytes: number): string {
  return bytes >= 1e9 ? `${(bytes / 1e9).toFixed(1)} GB` : `${Math.max(1, Math.round(bytes / 1e6))} MB`;
}

/** Reset module state (used by tests). */
export function _resetModelsForTests(): void {
  state = { models: null, ai: { available: false }, checked: false, downloads: {} };
}
