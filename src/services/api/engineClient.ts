/**
 * Starts an analysis run on the Rust engine.
 *
 *  - Desktop app (Tauri): the native engine runs on a background thread in the app process
 *    (`src-tauri`), with progress streamed over a channel and cancellation by flag.
 *  - Browser: the WebAssembly build runs in a Web Worker so the window stays responsive;
 *    `cancel()` terminates the worker. Without workers it runs on the main thread.
 */
import { invoke, Channel, type InvokeArgs } from '@tauri-apps/api/core';
import { inTauri, isTauriMobile } from '../../utils/platform';
import { canReadNativePathDirectly, getNativePath, readNativeFileBlob } from '../nativeFiles';
import { isSpreadsheetXml, legacySpreadsheetToCsvFiles, needsLegacyReader } from '../processors/spreadsheetProcessor';
import DatabaseService, {
  askNamer,
  engineOptions,
  type ProcessingResult,
  type ProcessingState,
} from './databaseService';
import type { EngineMessage, NameReply } from '../../workers/engine.worker';
import type { NamerFn } from '../naming/applyNames';
import { aiStatus } from '../ai/models';

export interface EngineRun {
  promise: Promise<ProcessingResult>;
  cancel: () => void;
}

/** The app (desktop or Android): the same check every other part of the interface uses to pick the backend. */
function nativeAvailable(): boolean {
  return inTauri();
}

/** Base64 text of the bytes, built in slices so large files do not overflow the call stack. */
export function toBase64(bytes: Uint8Array): string {
  const slice = 3 * 0x4000; // a multiple of 3, so the pieces join without padding in between
  const parts: string[] = [];
  for (let i = 0; i < bytes.length; i += slice) {
    parts.push(btoa(String.fromCharCode(...bytes.subarray(i, i + slice))));
  }
  return parts.join('');
}

/**
 * The body of an `engine_upload` call. Android's WebView cannot pass a request body to the app, so Tauri sends the
 * call as JSON there; base64 text is far smaller than the byte array JSON would otherwise carry.
 */
function uploadBody(bytes: Uint8Array): InvokeArgs {
  return isTauriMobile() ? (toBase64(bytes) as unknown as InvokeArgs) : bytes;
}

/** Tauri rejects a failed command with its error text (a string), not an Error. */
function asError(e: unknown): Error {
  if (e instanceof Error) return e;
  const text = typeof e === 'string' ? e : (e as { message?: unknown } | null)?.message;
  return new Error(typeof text === 'string' && text ? text : 'the app engine stopped without a message');
}

function runNative(
  files: File[],
  operations: string[],
  onProgress: (state: ProcessingState) => void,
  options: Record<string, unknown>,
  namer: NamerFn | null | undefined,
): EngineRun {
  const runId = `${Date.now()}-${Math.random().toString(36).slice(2)}`;
  let cancelled = false;
  let rejectRun: ((e: Error) => void) | null = null;
  // One channel per command: it closes when its command ends, so a shared one would lose all later progress.
  const progressChannel = () => {
    const channel = new Channel<ProcessingState>();
    channel.onmessage = p => {
      if (!cancelled) onProgress(p);
    };
    return channel;
  };
  const promise = new Promise<ProcessingResult>((resolve, reject) => {
    rejectRun = reject;
    (async () => {
      const uploads: number[] = [];
      const notes: string[] = [];
      const skipped: Array<{ file: string; reason: string }> = [];

      // Preserve original file order: zero-copy desktop paths read straight from disk in Rust;
      // other files are uploaded as bytes (engine_upload).
      for (const f of files) {
        if (cancelled) throw new Error('Processing was cancelled.');
        const nativePath = getNativePath(f);
        if (nativePath && canReadNativePathDirectly(f) && !isTauriMobile()) {
          uploads.push(
            await invoke<number>('engine_upload_path', { path: nativePath, name: f.name, runId }),
          );
        } else {
          const materialized =
            nativePath && f.size > 0
              ? new File([await readNativeFileBlob(f)], f.name, { type: f.type, lastModified: f.lastModified })
              : f;
          // The backend reads CSV and every workbook calamine can; only the legacy formats it cannot are converted
          // here (SheetJS), after the backend has checked the bytes. The WebAssembly engine is never used.
          let toUpload: File[] = [materialized];
          if (needsLegacyReader(f.name) && (f.name.toLowerCase().endsWith('.xml') ? await isSpreadsheetXml(materialized) : true)) {
            try {
              const conv = await legacySpreadsheetToCsvFiles(materialized, (name, bytes) =>
                invoke<void>('engine_check_workbook', uploadBody(bytes), { headers: { 'x-file-name': encodeURIComponent(name) } }),
              );
              notes.push(...conv.notes);
              toUpload = conv.files;
            } catch (e) {
              skipped.push({ file: f.name, reason: asError(e).message });
              toUpload = [];
            }
          }
          for (const ef of toUpload) {
            if (cancelled) throw new Error('Processing was cancelled.');
            const bytes = new Uint8Array(await ef.arrayBuffer());
            uploads.push(
              await invoke<number>('engine_upload', uploadBody(bytes), {
                headers: { 'x-file-name': encodeURIComponent(ef.name), 'x-run-id': runId },
              }),
            );
          }
        }
      }
      // The agent works before the analysis, since it decides what is cleaned and which rules count.
      const review: Record<string, unknown> = {};
      if (options.repairAnomalies !== false && options.aiReview && options.aiReview !== 'off') {
        try {
          const r = await invoke<{ decisions: unknown; status: unknown } | null>('engine_review', {
            runId,
            uploads,
            operations,
            options: engineOptions(options, { notes, skipped }),
            onProgress: progressChannel(),
          });
          if (r) Object.assign(review, { reviewDecisions: r.decisions, reviewStatus: r.status });
        } catch (e) {
          notes.push(`The cleaning agent failed (${asError(e).message}), so the data was not changed.`);
        }
        if (cancelled) throw new Error('Processing was cancelled.');
      }
      const run = await invoke<{ session: number; naming: Array<{ key: string; columns: string[] }> }>('engine_prepare', {
        runId,
        uploads,
        operations,
        options: { ...engineOptions(options, { notes, skipped }), ...review },
        onProgress: progressChannel(),
      });
      if (cancelled) throw new Error('Processing was cancelled.');
      const effectiveNamer: NamerFn | null | undefined =
        namer ??
        (options.namingMode === 'model' && run.naming.length > 0 && (await aiStatus(options)).available
          ? (items, onNamingProgress) => {
              const namingChannel = new Channel<{ done: number; total: number }>();
              namingChannel.onmessage = p => {
                if (!cancelled) onNamingProgress?.(p.done, p.total);
              };
              return invoke<Record<string, string>>('engine_name_relations', {
                runId,
                items,
                options: engineOptions(options, { notes, skipped }),
                onProgress: namingChannel,
              });
            }
          : null);
      const { answers, error } = await askNamer(effectiveNamer, run.naming, onProgress);
      return invoke<ProcessingResult>('engine_finish', { session: run.session, answers, namerError: error, onProgress: progressChannel() });
    })().then(resolve, e => reject(asError(e)));
  });
  return {
    promise,
    cancel: () => {
      cancelled = true;
      invoke('engine_cancel', { runId }).catch(() => undefined);
      rejectRun?.(new Error('Processing was cancelled.'));
    },
  };
}

export function runEngine(
  files: File[],
  operations: string[],
  onProgress: (state: ProcessingState) => void,
  allOptions: Record<string, unknown> = {},
): EngineRun {
  // The namer is a function (it talks to the naming worker), so it stays on this side of the boundary.
  const { namer, ...options } = allOptions as Record<string, unknown> & { namer?: NamerFn | null };
  if (nativeAvailable()) return runNative(files, operations, onProgress, options, namer);

  const inThread = (): EngineRun => ({
    promise: DatabaseService.processFiles(files, operations, onProgress, { ...options, namer }),
    cancel: () => DatabaseService.cancelProcessing(),
  });

  if (typeof Worker === 'undefined') return inThread();

  let worker: Worker;
  try {
    worker = new Worker(new URL('../../workers/engine.worker.ts', import.meta.url), { type: 'module' });
  } catch {
    return inThread();
  }

  let fallback: EngineRun | null = null;
  let settle: { resolve: (r: ProcessingResult) => void; reject: (e: Error) => void } | null = null;
  const promise = new Promise<ProcessingResult>((resolve, reject) => {
    settle = { resolve, reject };
  });

  worker.onmessage = (event: MessageEvent<EngineMessage>) => {
    const msg = event.data;
    if (msg.type === 'progress') onProgress(msg.progress as ProcessingState);
    else if (msg.type === 'name-request') {
      const reply = (r: NameReply) => worker.postMessage(r);
      if (!namer) reply({ type: 'names-error', id: msg.id, message: 'no naming model' });
      else
        namer(msg.items, (done, total) => {
          reply({ type: 'names-progress', id: msg.id, done, total });
          onProgress({ phase: 'NORMAL', operation: 'naming', progress: 88, message: `Naming relations ${done}/${total}…` });
        }).then(
          names => reply({ type: 'names', id: msg.id, names }),
          e => reply({ type: 'names-error', id: msg.id, message: (e as Error)?.message ?? String(e) }),
        );
    } else if (msg.type === 'done') {
      worker.terminate();
      settle!.resolve(msg.result as ProcessingResult);
    } else if (msg.type === 'error') {
      worker.terminate();
      settle!.reject(new Error(msg.message));
    } else if (msg.type === 'clone-error') {
      worker.terminate();
      fallback = inThread();
      fallback.promise.then(settle!.resolve, settle!.reject);
    }
  };
  worker.onerror = event => {
    worker.terminate();
    fallback = inThread();
    fallback.promise.then(settle!.resolve, settle!.reject);
    event.preventDefault();
  };

  worker.postMessage({ files, operations, options, canName: !!namer });

  return {
    promise,
    cancel: () => {
      if (fallback) fallback.cancel();
      else worker.terminate();
      settle?.reject(new Error('Processing was cancelled.'));
    },
  };
}
