/**
 * One workspace on the phone: its files, pipeline, request box, run and results. It runs on the same hooks as a
 * desktop workspace (useWorkflowGraph, useNLWorkflow, useNormalization, the result cache), so undo/redo, saved
 * workflow files, plan previews and cached results behave identically. Workspaces stay mounted while hidden, so a
 * run continues in the background when another workspace is on screen.
 */
/* eslint-disable @typescript-eslint/no-explicit-any -- engine results are untyped (see useResultViews) */
import { motion } from 'framer-motion';
import { useCallback, useEffect, useRef, useState } from 'react';
import { Play } from 'lucide-react';
import { useNormalization } from '../hooks/useNormalization';
import { useWorkflowGraph } from '../hooks/useWorkflowGraph';
import { useNLWorkflow } from '../hooks/useNLWorkflow';
import { OPERATIONS } from '../config/operations';
import { baseNameOf, isSupportedInput } from '../utils/fileList';
import type { ProcessingOptions, SQLDialect } from '../services/api/databaseService';
import { notify } from '../services/notify';
import { loadCachedResult, saveCachedResult } from '../utils/resultCache';
import { saveFileInBackground } from '../utils/saveFile';
import type { WorkspaceTab, TabStatus } from '../hooks/useWorkspaceTabs';
import { DataScreen, fileSize } from './DataScreen';
import { PipelineScreen, type PipelineControls } from './PipelineScreen';
import { ResultsScreen } from './ResultsScreen';
import { RunSheet } from './RunSheet';
import { BottomNav, TopBar, type Screen } from './ui';

type Say = (text: string, error?: boolean) => void;

export function MobileWorkspace({
  tab,
  active,
  say,
  onStatus,
  onSuggestTitle,
  onWorkspaces,
  onSettings,
  onActivate,
}: {
  tab: WorkspaceTab;
  active: boolean;
  say: Say;
  onStatus: (id: string, status: TabStatus) => void;
  onSuggestTitle: (id: string, title: string) => void;
  onWorkspaces: () => void;
  onSettings: () => void;
  /** Bring this workspace on screen (a toast's "View" for a run that finished in the background). */
  onActivate: () => void;
}) {
  const tabId = tab.id;
  const [screen, setScreenState] = useState<Screen>('data');
  const [files, setFiles] = useState<File[]>([]);
  const [dialect, setDialect] = useState<SQLDialect | undefined>(undefined);
  const [results, setResults] = useState<any | null>(() => loadCachedResult(tabId));
  const [fresh, setFresh] = useState(false);
  const { isProcessing, progress, processFiles, cancelProcessing } = useNormalization();

  // A run's outcome: a toast when the user is looking, a system notification (with the app's logo) when they are away.
  // Warnings and routine confirmations stay in the log.
  // The graph's own notes (phase-order hints, "removed operation") are routine on a list-based pipeline, where
  // every step is placed in run order: only its errors reach the user.
  const graphLog = useCallback(
    (level: 'info' | 'success' | 'warning' | 'error', message: string) => {
      if (level === 'error') say(message, true);
      else console.debug(`[pipeline] ${message}`);
    },
    [say],
  );
  const graph = useWorkflowGraph({ log: graphLog });

  // A new workspace starts with the default goal, so Run works right away (once the engine has the empty graph).
  const seeded = useRef(false);
  useEffect(() => {
    if (!graph.loaded || seeded.current) return;
    seeded.current = true;
    if (graph.placedOperationLabels.length === 0) void graph.applyDefaultGoal();
  }, [graph]);

  // Android's back button walks back through this workspace's screens.
  const setScreen = useCallback((s: Screen) => {
    setScreenState(prev => {
      if (prev !== s) window.history.pushState({ screen: s }, '');
      return s;
    });
    if (s === 'results') setFresh(false);
  }, []);
  useEffect(() => {
    if (!active) return;
    const onPop = (e: PopStateEvent) => setScreenState((e.state?.screen as Screen) ?? 'data');
    window.addEventListener('popstate', onPop);
    return () => window.removeEventListener('popstate', onPop);
  }, [active]);

  const steps = graph.orderedSteps;

  const run = useCallback(
    async (extra: ProcessingOptions = {}) => {
      if (isProcessing) return say('This workspace is already running.');
      if (!files.length) {
        say('Add at least one file first.', true);
        return setScreen('data');
      }
      if (!steps.length) return say('Check at least one step, or describe a pipeline.', true);
      const check = graph.validation;
      if (!check.isValid) return say(`The pipeline is not valid: ${check.errors.join('; ')}`, true);
      if (graph.operationLabels.length === 0) return say('The pipeline is not valid: No operations are connected to Start', true);
      const result: any = await processFiles(files, graph.operationLabels, { sqlDialect: dialect, ...extra });
      if (result?.success) {
        setResults(result);
        saveCachedResult(result, tabId);
        // On screen, the results open by themselves; a run in another workspace offers to open them.
        notify('success', `Pipeline completed for ${files.length} table(s)`, tabId, active ? {} : { action: { label: 'View', onClick: () => { onActivate(); setScreen('results'); } } });
        if (active) setScreen('results');
        else setFresh(true);
      } else if (result && !/cancel/i.test(result.error ?? '')) {
        notify('error', `Processing failed: ${result.error ?? 'unknown error'}`, tabId);
      }
    },
    [active, dialect, files, graph.validation, graph.operationLabels, isProcessing, onActivate, processFiles, say, setScreen, steps.length, tabId],
  );

  const nl = useNLWorkflow({
    graph,
    run: () => void run(),
    hasFiles: files.length > 0,
    workspaceId: tabId,
    onOptions: o => setDialect(o.dialect as SQLDialect | undefined),
  });

  useEffect(() => {
    onStatus(tabId, { running: isProcessing, operations: steps.length });
  }, [isProcessing, onStatus, steps.length, tabId]);

  const addFiles = useCallback(
    async (picked: File[]) => {
      // The engine decides which files it can read.
      const verdicts = await Promise.all(picked.map(isSupportedInput));
      const ok = picked.filter((_, i) => verdicts[i]);
      const rejected = picked.filter((_, i) => !verdicts[i]);
      if (ok.length) {
        setFiles(prev => [...prev, ...ok]);
        onSuggestTitle(tabId, baseNameOf(ok[0].name));
      }
      if (rejected.length) say(`Not a CSV or spreadsheet: ${rejected.map(f => f.name).join(', ')}`, true);
    },
    [onSuggestTitle, say, tabId],
  );

  const pipeline: PipelineControls = {
    steps,
    canUndo: graph.canUndo,
    canRedo: graph.canRedo,
    undo: graph.undo,
    redo: graph.redo,
    setSteps: next => void graph.replaceSteps(next),
    // The engine adds a step with its prerequisites, or removes it with the steps that need it, and says which.
    toggle: op => void graph.toggleStep(op),
    save: () => {
      const snapshot = graph.serializeSnapshot();
      const name = `dbe2-workflow-${snapshot.timestamp.slice(0, 19).replace(/[:T]/g, '-')}.json`;
      saveFileInBackground(name, JSON.stringify(snapshot, null, 2), 'application/json');
    },
    open: file => {
      file.text().then(
        text => {
          void graph.loadSnapshot(text).then(ok => ok && say(`Opened ${file.name}`));
        },
        () => say(`Could not read ${file.name}`, true),
      );
    },
  };

  const detail =
    screen === 'data'
      ? files.length
        ? `${files.length} ${files.length === 1 ? 'file' : 'files'} · ${fileSize(files.reduce((n, f) => n + f.size, 0))}`
        : 'No files'
      : screen === 'pipeline'
        ? `${steps.length} of ${Object.keys(OPERATIONS).length} steps${dialect ? ` · SQL: ${dialect}` : ''}`
        : results
          ? `Last run: ${results.duration ?? '—'}`
          : 'No run yet';

  return (
    <div className={`m-ws${active ? '' : ' m-hidden'}`} aria-hidden={!active}>
      <TopBar title={tab.title} color={tab.color} running={isProcessing} detail={detail} onTitle={onWorkspaces} onSettings={onSettings} />

      <main className={`m-screen${screen === 'pipeline' ? ' m-with-cta' : ''}`}>
        {/* Screens fade and rise in; the system's reduce-motion setting turns this off (MotionConfig). */}
        <motion.div key={screen} initial={{ opacity: 0, y: 8 }} animate={{ opacity: 1, y: 0 }} transition={{ duration: 0.22, ease: [0.16, 1, 0.3, 1] }}>
          {screen === 'data' && (
            <DataScreen files={files} busy={isProcessing} onAdd={addFiles} onRemove={i => setFiles(prev => prev.filter((_, j) => j !== i))} />
          )}
          {screen === 'pipeline' && <PipelineScreen pipeline={pipeline} nl={nl} />}
          {screen === 'results' && (
            <ResultsScreen results={results} onGoData={() => setScreen('data')} onMerge={() => void run({ mergeOverlappingFiles: true })} onKeepOriginals={keptOriginals => void run({ keptOriginals })} />
          )}
        </motion.div>
      </main>

      {screen === 'pipeline' && (
        <div className="m-cta">
          <button className="m-btn m-btn-primary m-btn-block" onClick={() => void run()} disabled={isProcessing || !steps.length || !files.length}>
            <Play />
            Run
            <span className="m-cta-count">{steps.length}</span>
          </button>
        </div>
      )}

      <BottomNav screen={screen} onGo={setScreen} files={files.length} resultsReady={fresh} />

      {active && isProcessing && <RunSheet progress={progress} onCancel={cancelProcessing} />}
    </div>
  );
}
