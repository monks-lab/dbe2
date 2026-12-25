/**
 * Workspace-agnostic application settings for DBE2.
 * The rules (defaults, limits, presets, engine options) are Rust's (crates/dbe2-core/src/settings.rs).
 * Persists to `localStorage` and Tauri's disk-backed `settings.json`, stays synchronized with
 * `dbe2.theme` and `dbe2.modelNaming`, and maps directly to Rust `ProcessingOptions`.
 */
import { call } from './api/backend';
import { DEFAULT_APP_SETTINGS, fillSettingsCatalog, SETTINGS_PRESETS, type SettingsCatalog, type SettingsPreset } from './settingsCatalog';
import type { ProcessingOptions, SQLDialect } from './api/databaseService';
import type { ErdDirection, ErdNotation } from './erd/erdModel';
import { getStoredSetting, setStoredSetting } from './settingsStore';
import { modelNamingDefault, modelNamingEnabled, setModelNaming } from './naming/userNames';
import { setThemePreference, themePreference, type ThemePreference } from '../theme/theme';

/** A notation, or every notation with a switcher on the ER diagram page. */
export type ErdNotationSetting = ErdNotation | 'all';
/** A dialect, or every dialect rendered and a switcher on the SQL page. */
export type SqlDialectSetting = SQLDialect | 'all';

export type SettingsPresetId = 'balanced' | 'researcher' | 'engineer' | 'student' | 'lowMemory';

export interface AppSettings {
  // Appearance
  theme: ThemePreference;
  compactDensity: boolean;
  showMinimap: boolean;
  confirmCloseWorkspace: boolean;

  // ER Diagrams & Exports
  erdNotation: ErdNotationSetting;
  erdDirection: ErdDirection;
  erdShowAttributes: 'auto' | 'always' | 'never';
  erdExportTheme: 'match' | 'light' | 'dark' | 'print';
  erdPngScale: 2 | 3;

  // Data Ingestion & CSV
  skipPreambleRows: boolean;
  mergeOverlappingFiles: boolean;
  repairAnomalies: boolean;
  /** The language model that cleans data and names tables: a downloaded one, a model server, Claude, or none. */
  aiReview: 'models' | 'server' | 'claude' | 'off';
  /** Ids of the chosen downloaded models; empty: the first one downloaded. */
  aiLlm: string;
  aiDecision: string;
  /** What runs downloaded models: the processor (`off`), or a graphics card. */
  aiGpu: 'off' | 'cuda' | 'vulkan';
  aiLocalUrl: string;
  /** Empty: the first model the server offers. */
  aiLocalModel: string;
  aiClaudeModel: string;

  // Dependency Mining & Analysis
  maxLhsSize: number;
  fdSampleSize: number;
  nearKeyRatio: number;
  fdNullSemantics: 'equal' | 'distinct';
  completeDeterminantsOnly: boolean;
  acceptApproximateFDs: boolean;
  minFdConfidence: number;
  minRowsForNonKeyDeterminants: number;
  deterministicFdBudget: boolean;
  maxFdCombinations: number;
  timeoutMs: number;
  flagSpuriousFds: boolean;

  // Normalization, Verification & Naming
  namingMode: 'model' | 'rules';
  mvdMaxAttributes: number;
  mvdTimeoutMs: number;
  losslessVerifyMaxRows: number;
  fkMinContainment: number;
  fkMinScore: number;

  // SQL & Code Generation
  sqlDialect: SqlDialectSetting;
  sqlIncludeDropTable: boolean;
  sqlIncludeFkIndexes: boolean;
  sqlIncludeComments: boolean;

  // Performance & Memory
  lowMemoryMode: boolean;
  enableParallelProcessing: boolean;
  maxParallelFiles: number;
  memoryBudgetMb: number;
  keepIntermediateRows: boolean;

  // Learning & Teaching Mode
  teachingMode: boolean;
  showTheoryExplanations: boolean;
}

const STORAGE_KEY = 'dbe2.settings.v1';

export { DEFAULT_APP_SETTINGS, SETTINGS_PRESETS };
export type { SettingsPreset };

interface SettingsState {
  settings: AppSettings;
  activePreset: SettingsPresetId | null;
  processingOptions: ProcessingOptions;
}

let cachedSettings: AppSettings | null = null;
let cachedPreset: SettingsPresetId | null = null;
/** Only the answer to the latest change is kept. */
let revision = 0;
const listeners = new Set<() => void>();

export function applyDensity(compact: boolean): void {
  if (typeof document !== 'undefined') {
    document.documentElement.dataset.density = compact ? 'compact' : 'comfortable';
  }
}

/** What the engine needs to know that lives outside the settings object. */
function env() {
  return {
    theme: themePreference(),
    namingMode: modelNamingEnabled() ? 'model' : 'rules',
    namingDefault: modelNamingDefault() ? 'model' : 'rules',
  };
}

/**
 * The applied theme (`dbe2.theme`) and the naming switch (`dbe2.modelNaming`, off by default on phones) are the
 * source of truth; the copies kept in these settings can lag behind them.
 */
function withLiveSwitches(s: Partial<AppSettings>): Partial<AppSettings> {
  const { theme, namingMode } = env();
  return { ...s, theme, namingMode: namingMode as AppSettings['namingMode'] };
}

function readStored(): Partial<AppSettings> {
  try {
    return (JSON.parse(localStorage.getItem(STORAGE_KEY) ?? '{}') as Partial<AppSettings>) ?? {};
  } catch {
    return {};
  }
}

function writeStored(s: AppSettings) {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(s));
  } catch {
    /* ignore storage errors */
  }
}

function notify() {
  listeners.forEach(fn => fn());
}

export function loadAppSettings(): AppSettings {
  // What is stored was validated by the engine when it was saved.
  cachedSettings ??= { ...DEFAULT_APP_SETTINGS, ...withLiveSwitches(readStored()) } as AppSettings;
  applyDensity(cachedSettings.compactDensity);
  return cachedSettings;
}

/** The preset the settings match exactly, if any. */
export function activeSettingsPreset(): SettingsPresetId | null {
  return cachedPreset;
}

/** Takes the engine's answer as the settings. */
function adopt(state: SettingsState): AppSettings {
  cachedSettings = state.settings;
  cachedPreset = state.activePreset;
  writeStored(state.settings);
  applyDensity(state.settings.compactDensity);
  return state.settings;
}

/** Shows `provisional` at once, then replaces it with what the engine makes of it. */
async function change(
  provisional: AppSettings,
  ask: () => Promise<SettingsState>,
  then?: (next: AppSettings) => void,
): Promise<AppSettings> {
  const mine = ++revision;
  cachedSettings = provisional;
  writeStored(provisional);
  applyDensity(provisional.compactDensity);
  notify();
  const state = await ask();
  if (mine !== revision) return loadAppSettings();
  const next = adopt(state);
  setStoredSetting(STORAGE_KEY, next);
  then?.(next);
  notify();
  return next;
}

function applySwitches(next: AppSettings) {
  if (themePreference() !== next.theme) setThemePreference(next.theme);
  if (modelNamingEnabled() !== (next.namingMode === 'model')) setModelNaming(next.namingMode === 'model');
}

export function saveAppSettings(patch: Partial<AppSettings>): Promise<AppSettings> {
  const merged = { ...loadAppSettings(), ...patch };
  const saved = change(merged, () => call<SettingsState>('settings.state', merged, env()));
  // The theme and naming switches follow the click itself, without waiting for the engine.
  if (patch.theme !== undefined && themePreference() !== patch.theme) setThemePreference(patch.theme);
  if (patch.namingMode !== undefined && modelNamingEnabled() !== (patch.namingMode === 'model')) {
    setModelNaming(patch.namingMode === 'model');
  }
  return saved;
}

export function applySettingsPreset(id: SettingsPresetId): Promise<AppSettings> {
  const current = loadAppSettings();
  return change(current, () => call<SettingsState>('settings.applyPreset', id, current, env()), applySwitches);
}

export function resetAppSettings(): Promise<AppSettings> {
  const namingMode = env().namingDefault as AppSettings['namingMode'];
  const raw: Partial<AppSettings> = { theme: 'system', namingMode };
  return change(
    { ...DEFAULT_APP_SETTINGS, ...raw },
    () => call<SettingsState>('settings.state', raw, env()),
    applySwitches,
  );
}

/** Loads the defaults and presets from the engine and validates what is stored. Run before the first render. */
export async function initAppSettings(): Promise<AppSettings> {
  fillSettingsCatalog(await call<SettingsCatalog>('settings.catalog'));
  adopt(await call<SettingsState>('settings.state', withLiveSwitches(readStored()), env()));
  notify();
  return loadAppSettings();
}

export async function hydrateAppSettings(): Promise<AppSettings> {
  const stored = await getStoredSetting<Partial<AppSettings>>(STORAGE_KEY);
  if (stored && typeof stored === 'object') {
    const merged = withLiveSwitches({ ...loadAppSettings(), ...stored });
    adopt(await call<SettingsState>('settings.state', merged, env()));
    notify();
  }
  return loadAppSettings();
}

export function subscribeAppSettings(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function exportSettingsJson(settings: AppSettings): string {
  return `${JSON.stringify({ app: 'dbe2', settingsVersion: 1, settings }, null, 2)}\n`;
}

/** Reads an exported settings file. Settings the file leaves out keep their value in `base`. */
export async function parseSettingsJson(raw: string, base: AppSettings = DEFAULT_APP_SETTINGS): Promise<AppSettings> {
  return (await call<SettingsState>('settings.import', raw, base, env())).settings;
}

/** The engine's `ProcessingOptions` for these settings. */
export async function settingsToProcessingOptions(settings: AppSettings): Promise<ProcessingOptions> {
  return (await call<SettingsState>('settings.state', settings, env())).processingOptions;
}

/** Reset internal cache (used by tests). */
export function _resetSettingsCacheForTests(): void {
  cachedSettings = null;
  cachedPreset = null;
  revision++;
}
