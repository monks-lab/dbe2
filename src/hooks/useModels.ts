import { useSyncExternalStore } from 'react';
import { modelsState, subscribeModels } from '../services/ai/models';

/** AI models, downloads, and whether a language model is available; follows the settings. */
export function useModels() {
  return useSyncExternalStore(subscribeModels, modelsState, modelsState);
}

/** Why data cannot be cleaned right now, or null when it can (or the answer is not known yet). */
export function useCleaningBlocked(): string | null {
  const { ai, checked } = useModels();
  return checked && !ai.available ? (ai.reason ?? 'no language model is available') : null;
}
