/**
 * DBE₂ for phones and tablets (the Android app): the desktop app's features in a touch layout.
 * Workspaces (switch, create, rename, colour, close) replace the tab strip; each workspace has three screens
 * (Data, Pipeline, Results) behind a bottom bar. Settings hold the profile, the dark theme and a full reset.
 */
import { useCallback, useEffect, useRef, useState } from 'react';
// Tailwind, the design tokens and the diagram / code styles the shared result views are built with.
import '../styles/App.css';
import './mobile.css';
import { useWorkspaceTabs, type TabStatus } from '../hooks/useWorkspaceTabs';
import { useAppSettings } from '../hooks/useAppSettings';
import { SETTINGS_PRESETS } from '../services/appSettings';
import { useTheme } from '../theme/theme';
import { setActiveWorkspace, setWorkspaceNameResolver, toast } from '../services/notify';
import { clearCachedResult } from '../utils/resultCache';
import { ErrorBoundary } from '../components/common/ErrorBoundary';
import { MobileWorkspace } from './MobileWorkspace';
import { ConfirmSheet, WorkspaceForm, WorkspacesSheet } from './WorkspaceSheets';
import { Sheet, Switch } from './ui';
import { Walkthrough, walkthroughSeen } from '../components/Walkthrough';

type Dialog =
  | { kind: 'workspaces' }
  | { kind: 'settings' }
  | { kind: 'new' }
  | { kind: 'edit'; id: string }
  | { kind: 'close'; id: string }
  | { kind: 'reset' }
  // As on the desktop: the first workspace is named on launch, and closing the last one names its replacement.
  | { kind: 'tour' }
  | { kind: 'first' }
  | { kind: 'replace-last'; id: string };

export default function MobileApp() {
  const { tabs, activeId, nextDefaultName, status, addTab, closeTab, renameTab, setTabColor, suggestTitle, selectTab, setStatus } =
    useWorkspaceTabs();
  const [dialog, setDialog] = useState<Dialog | null>(() => ({ kind: walkthroughSeen() ? 'first' : 'tour' }));
  const { settings, update: updateSettings, applyPreset, reset: resetSettings } = useAppSettings();
  const { theme, toggle: toggleTheme } = useTheme();
  // In-app feedback on what the user just did; run outcomes go through notify(), which picks toast or system notification.
  const say = useCallback((text: string, error = false) => toast(error ? 'error' : 'info', text), []);
  const done = useCallback(() => setDialog(null), []);

  // System notifications name the workspace they are about.
  const tabsRef = useRef(tabs);
  tabsRef.current = tabs;
  useEffect(() => setWorkspaceNameResolver(id => tabsRef.current.find(t => t.id === id)?.title), []);
  useEffect(() => setActiveWorkspace(activeId), [activeId]);

  const onStatus = useCallback((id: string, s: TabStatus) => setStatus(id, s), [setStatus]);

  const finishClose = useCallback(
    (id: string, replacementName?: string) => {
      setDialog(null);
      closeTab(id, replacementName);
      clearCachedResult(id);
    },
    [closeTab],
  );
  // Closing the last workspace asks for the name of the one that replaces it.
  const close = useCallback(
    (id: string) => {
      if (tabs.length === 1 && tabs[0].id === id) setDialog({ kind: 'replace-last', id });
      else finishClose(id);
    },
    [finishClose, tabs],
  );

  const editing = dialog?.kind === 'edit' ? tabs.find(t => t.id === dialog.id) : undefined;
  const closing = dialog?.kind === 'close' ? tabs.find(t => t.id === dialog.id) : undefined;

  return (
    <ErrorBoundary componentName="Mobile Application Root">
    <div className="m-app">
      {tabs.map(tab => (
        <ErrorBoundary key={tab.id} componentName={`Workspace ${tab.title}`} resetKeys={[tab.id]}>
          <MobileWorkspace
            tab={tab}
            active={tab.id === activeId}
            say={say}
            onStatus={onStatus}
            onSuggestTitle={suggestTitle}
            onWorkspaces={() => setDialog({ kind: 'workspaces' })}
            onSettings={() => setDialog({ kind: 'settings' })}
            onActivate={() => selectTab(tab.id)}
          />
        </ErrorBoundary>
      ))}

      {dialog?.kind === 'workspaces' && (
        <WorkspacesSheet
          tabs={tabs}
          activeId={activeId}
          status={status}
          onSelect={id => {
            selectTab(id);
            done();
          }}
          onNew={() => setDialog({ kind: 'new' })}
          onEdit={id => setDialog({ kind: 'edit', id })}
          onClose={id => {
            const s = status[id];
            // Ask first when the workspace has work in it, as the desktop app does.
            if (s?.running || (s?.operations ?? 0) > 0) setDialog({ kind: 'close', id });
            else close(id);
          }}
          onDismiss={done}
        />
      )}
      {dialog?.kind === 'tour' && <Walkthrough onDone={() => setDialog({ kind: 'first' })} />}
      {dialog?.kind === 'first' && tabs[0] && (
        <WorkspaceForm
          title="Name your workspace"
          initialName={tabs[0].title}
          withColor={false}
          confirmLabel="Start"
          onConfirm={name => {
            renameTab(tabs[0].id, name);
            done();
          }}
        />
      )}
      {dialog?.kind === 'replace-last' && (
        <WorkspaceForm
          title="Name the new workspace"
          note="This was the last workspace, so a new one replaces it."
          initialName={nextDefaultName()}
          withColor={false}
          confirmLabel="Close and start"
          onConfirm={name => finishClose(dialog.id, name)}
          onDismiss={done}
        />
      )}
      {dialog?.kind === 'new' && (
        <WorkspaceForm
          title="New workspace"
          initialName={nextDefaultName()}
          withColor={false}
          confirmLabel="Create"
          onConfirm={name => {
            addTab(name);
            done();
          }}
          onDismiss={done}
        />
      )}
      {editing && (
        <WorkspaceForm
          title="Edit workspace"
          initialName={editing.title}
          initialColor={editing.color}
          withColor
          confirmLabel="Save"
          onConfirm={(name, color) => {
            renameTab(editing.id, name);
            setTabColor(editing.id, color);
            done();
          }}
          onDismiss={done}
        />
      )}
      {closing && (
        <ConfirmSheet
          title={`Close “${closing.title}”?`}
          message={
            status[closing.id]?.running
              ? 'Its run is stopped, and its files, pipeline and results are discarded.'
              : 'Its files, pipeline and results are discarded.'
          }
          confirmLabel="Close workspace"
          onConfirm={() => close(closing.id)}
          onDismiss={done}
        />
      )}
      {dialog?.kind === 'settings' && (
        <Sheet title="Settings" onClose={done}>
          <div className="m-group">
            <div className="m-row">
              <span className="m-row-text">
                <strong>Profile preset</strong>
                <small>One-tap defaults for your workflow</small>
              </span>
              <select
                aria-label="Profile preset"
                defaultValue=""
                onChange={e => {
                  const id = e.target.value as (typeof SETTINGS_PRESETS)[number]['id'];
                  if (id) {
                    applyPreset(id);
                    say(`Applied ${id} profile`);
                  }
                }}
                className="m-select"
              >
                <option value="" disabled>Choose preset…</option>
                {SETTINGS_PRESETS.map(p => (
                  <option key={p.id} value={p.id}>{p.label}</option>
                ))}
              </select>
            </div>
            <div className="m-row">
              <span className="m-row-text">
                <strong>Dark theme</strong>
              </span>
              <Switch on={theme === 'dark'} onChange={() => toggleTheme()} label="Dark theme" />
            </div>
            <div className="m-row">
              <span className="m-row-text">
                <strong>ER notation</strong>
                <small>Crow’s foot, Chen, Barker, or UML</small>
              </span>
              <select
                aria-label="ER notation"
                value={settings.erdNotation}
                onChange={e => updateSettings({ erdNotation: e.target.value as typeof settings.erdNotation })}
                className="m-select"
              >
                <option value="crow">Crow’s foot</option>
                <option value="chen">Chen</option>
                <option value="barker">Barker</option>
                <option value="uml">UML</option>
                <option value="all">All notations</option>
              </select>
            </div>
            <div className="m-row">
              <span className="m-row-text">
                <strong>SQL dialect</strong>
              </span>
              <select
                aria-label="SQL dialect"
                value={settings.sqlDialect}
                onChange={e => updateSettings({ sqlDialect: e.target.value as typeof settings.sqlDialect })}
                className="m-select"
              >
                <option value="sqlite">SQLite</option>
                <option value="postgresql">PostgreSQL</option>
                <option value="mysql">MySQL</option>
                <option value="ansi">Standard SQL (ANSI)</option>
              </select>
            </div>
            <div className="m-row">
              <span className="m-row-text">
                <strong>Skip CSV title banners</strong>
                <small>Auto-detect real header rows</small>
              </span>
              <Switch
                on={settings.skipPreambleRows}
                onChange={v => updateSettings({ skipPreambleRows: v })}
                label="Skip CSV title banners"
              />
            </div>
            <div className="m-row">
              <span className="m-row-text">
                <strong>Low-memory mode</strong>
                <small>Lower RAM on large spreadsheets</small>
              </span>
              <Switch
                on={settings.lowMemoryMode}
                onChange={v => updateSettings({ lowMemoryMode: v })}
                label="Low-memory mode"
              />
            </div>
            <div className="m-row">
              <span className="m-row-text">
                <strong>Teaching mode</strong>
                <small>Theory notes & FD plausibility hints</small>
              </span>
              <Switch
                on={settings.teachingMode}
                onChange={v => updateSettings({ teachingMode: v })}
                label="Teaching mode"
              />
            </div>
            <button
              className="m-row"
              onClick={() => {
                resetSettings();
                say('Settings restored to defaults');
              }}
            >
              <span className="m-row-text">
                <strong>Reset settings to defaults</strong>
              </span>
            </button>
            <button className="m-row" onClick={() => setDialog({ kind: 'reset' })}>
              <span className="m-row-text">
                <strong className="m-danger">Reset everything</strong>
              </span>
            </button>
          </div>
        </Sheet>
      )}
      {dialog?.kind === 'reset' && (
        <ConfirmSheet
          title="Reset everything?"
          message="Every workspace, its files, pipeline and results are cleared, and running pipelines stop."
          confirmLabel="Reset"
          onConfirm={() => window.location.reload()}
          onDismiss={done}
        />
      )}

    </div>
    </ErrorBoundary>
  );
}
