import { useEffect, useId, useState, type ReactNode } from 'react';
import { Cpu, FileSpreadsheet, GitBranch, Network, Settings as SettingsIcon, Sparkles } from 'lucide-react';
import { Modal } from '@/components/common/Modal';
import { Button } from '@/components/ui/button';
import { SegmentedControl } from '@/components/ui/segmented-control';
import { useAppSettings } from '../hooks/useAppSettings';
import { useModels } from '../hooks/useModels';
import { canRunModels, refreshModels } from '../services/ai/models';
import { SETTINGS_PRESETS, type SettingsPresetId } from '../services/appSettings';
import { wantsMobileUi } from '../utils/platform';
import { GpuRow, ModelList, TokenRow } from './settings/ModelsPanel';

const SEEN = 'dbe2.walkthrough';

export function walkthroughSeen(): boolean {
  try {
    return localStorage.getItem(SEEN) === 'done';
  } catch {
    return true; // nothing can be remembered: do not show it on every launch
  }
}

function remember() {
  try {
    localStorage.setItem(SEEN, 'done');
  } catch {
    /* storage unavailable */
  }
}

interface Step {
  icon: typeof Cpu;
  title: string;
  body: ReactNode;
}

function Points({ items }: { items: Array<[string, string]> }) {
  return (
    <dl className="space-y-2.5">
      {items.map(([term, text]) => (
        <div key={term}>
          <dt className="font-medium text-gray-900">{term}</dt>
          <dd className="text-gray-700">{text}</dd>
        </div>
      ))}
    </dl>
  );
}

function ModelsStep() {
  const { models } = useModels();
  const { settings, update } = useAppSettings();
  return (
    <div className="space-y-3">
      <p>
        A language model cleans your data and names the tables. It runs on this computer, and your data stays here. Until you
        have one, data cleaning is grayed out; everything else works.
      </p>
      {!models && <p role="status" className="text-gray-600">Looking at what this computer can run…</p>}
      {models?.supported && (
        <>
          <ModelList kind="llm" chosen={settings.aiLlm} onChoose={id => update({ aiLlm: id })} />
          <p>A decision model gives the language model a second opinion on which column rules are real. It is optional.</p>
          <ModelList kind="decision" chosen={settings.aiDecision} onChoose={id => update({ aiDecision: id })} />
          <div className="border-t border-gray-200">
            <GpuRow settings={settings} />
          </div>
          <div className="border-t border-gray-200">
            <TokenRow />
          </div>
        </>
      )}
      <p className="text-gray-600">Downloads continue while you work. Ollama, LM Studio and Claude can be set up in Settings instead.</p>
    </div>
  );
}

function SettingsStep() {
  const { settings, update, activePreset, applyPreset } = useAppSettings();
  return (
    <div className="space-y-4">
      <div>
        <p className="mb-1.5 font-medium text-gray-900">Theme</p>
        <SegmentedControl
          label="Theme"
          value={settings.theme}
          onValueChange={theme => update({ theme })}
          options={[
            { value: 'system', label: 'System' },
            { value: 'light', label: 'Light' },
            { value: 'dark', label: 'Dark' },
          ]}
        />
      </div>
      <div>
        <p className="mb-1.5 font-medium text-gray-900">Profile</p>
        <div className="flex flex-wrap gap-2" role="group" aria-label="Profile">
          {SETTINGS_PRESETS.map(p => (
            <Button key={p.id} size="sm" variant={activePreset === p.id ? 'primary' : 'secondary'} aria-pressed={activePreset === p.id} onClick={() => applyPreset(p.id as SettingsPresetId)}>
              {p.label}
            </Button>
          ))}
        </div>
        <p className="mt-1.5 min-h-10 text-gray-600">{SETTINGS_PRESETS.find(p => p.id === activePreset)?.description}</p>
      </div>
      <p>Settings also hold the diagram notation, SQL dialect, how strictly column rules are judged, and memory limits. This tour can be opened there again.</p>
    </div>
  );
}

function steps(): Step[] {
  const phone = wantsMobileUi();
  return [
    {
      icon: Sparkles,
      title: 'Welcome to DBE₂',
      body: <p>DBE₂ turns spreadsheets and CSV files into a database design: clean tables, keys, an ER diagram and SQL. This short tour shows how, and sets up what you need.</p>,
    },
    {
      icon: FileSpreadsheet,
      title: 'Add your files',
      body: (
        <Points
          items={[
            ['CSV and Excel files', phone ? 'Add them on the Data screen.' : 'Drop them on the Files panel, or open them from your file manager.'],
            ['Several files together', 'Each becomes a table, and DBE₂ finds the links between them.'],
            ['Workspaces', phone ? 'Each keeps its own files, steps and results.' : 'Each tab keeps its own files, steps and results.'],
          ]}
        />
      ),
    },
    {
      icon: GitBranch,
      title: 'Choose the steps',
      body: (
        <Points
          items={[
            ['Pick what you want', 'Choose a result, for example ERD Generator. The steps it needs are added for you.'],
            ['Or say it', 'Type a request such as “clean the data and draw an ER diagram”.'],
            ['Run', 'DBE₂ looks for columns that decide other columns, and splits the data into tables along those rules.'],
          ]}
        />
      ),
    },
    ...(canRunModels() ? [{ icon: Cpu, title: 'Get the AI models', body: <ModelsStep /> }] : []),
    {
      icon: Network,
      title: 'Read the results',
      body: (
        <Points
          items={[
            ...(phone ? [] : [['Overview', 'What the cleaning changed and why. Tick a repair to undo it.'] as [string, string]]),
            ['ER diagram', 'Four notations. Rename tables, and export as SVG or PNG.'],
            ['SQL and reports', 'Ready to run in SQLite, PostgreSQL or MySQL, with every normal form explained.'],
          ]}
        />
      ),
    },
    { icon: SettingsIcon, title: 'Make it yours', body: <SettingsStep /> },
  ];
}

/** Shown on the first launch, and again from Settings: what each part of the app does, with the setup on the way. */
export function Walkthrough({ onDone }: { onDone: () => void }) {
  const [list] = useState(steps);
  const [at, setAt] = useState(0);
  const titleId = useId();
  const { icon: Icon, title, body } = list[at];
  const last = at === list.length - 1;
  // The first look at the graphics cards takes a second or two, so it starts before the models step.
  useEffect(() => {
    if (canRunModels()) void refreshModels();
  }, []);
  const finish = () => {
    remember();
    onDone();
  };
  return (
    <Modal labelledBy={titleId} onCancel={undefined}>
      <div className="nf-walkthrough" onKeyDown={e => e.key === 'Escape' && finish()}>
        <p className="text-xs tabular-nums text-gray-600">Step {at + 1} of {list.length}</p>
        <h2 id={titleId} className="mt-1 flex items-center gap-2 text-lg font-semibold text-gray-900" aria-live="polite">
          <Icon className="size-5 shrink-0 text-teal-700" aria-hidden />
          {title}
        </h2>
        <div key={at} className="nf-walkthrough-body mt-3 text-sm leading-relaxed text-gray-800" tabIndex={-1}>
          {body}
        </div>
        <div className="mt-5 flex items-center gap-2">
          {!last && <Button variant="ghost" onClick={finish}>Skip the tour</Button>}
          <div className="ml-auto flex gap-2">
            {at > 0 && <Button onClick={() => setAt(at - 1)}>Back</Button>}
            <Button variant="primary" onClick={() => (last ? finish() : setAt(at + 1))}>{last ? 'Done' : 'Next'}</Button>
          </div>
        </div>
      </div>
    </Modal>
  );
}
