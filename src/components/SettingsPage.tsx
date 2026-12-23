import { useEffect, useMemo, useRef, useState } from 'react';
import { motion } from 'framer-motion';
import {
  ArrowLeft,
  Cpu,
  Database,
  Download,
  FileSpreadsheet,
  GitBranch,
  GraduationCap,
  Monitor,
  Moon,
  Layers,
  Network,
  Palette,
  RotateCcw,
  Search,
  Sparkles,
  Sun,
  Upload,
} from 'lucide-react';
import { Button, IconButton } from '@/components/ui/button';
import { isTauriMobile } from '../utils/platform';
import { Input, NumberField } from '@/components/ui/input';
import { SegmentedControl } from '@/components/ui/segmented-control';
import { SimpleSelect } from '@/components/ui/select';
import { Switch } from '@/components/ui/switch';
import { useAppSettings } from '../hooks/useAppSettings';
import {
  exportSettingsJson,
  parseSettingsJson,
  SETTINGS_PRESETS,
  type AppSettings,
  type ErdNotationSetting,
  type SqlDialectSetting,
  type SettingsPresetId,
} from '../services/appSettings';
import { saveFile } from '../utils/saveFile';
import { isDesktopTauri } from '../utils/platform';
import { toast } from '../services/notify';
import type { ErdDirection } from '../services/erd/erdModel';
import { SQL_DIALECTS } from '../services/sqlDialects';

type CategoryId =
  | 'appearance'
  | 'erd'
  | 'ingestion'
  | 'analysis'
  | 'normalization'
  | 'sql'
  | 'performance'
  | 'learning';

interface CategoryMeta {
  id: CategoryId;
  label: string;
  icon: typeof Palette;
  keywords: string;
}

const CATEGORIES: CategoryMeta[] = [
  {
    id: 'appearance',
    label: 'Appearance',
    icon: Palette,
    keywords: 'theme mode dark light system compact density minimap workspace close confirm light dark theme density minimap workspace safeguards',
  },
  {
    id: 'erd',
    label: 'ER Diagrams & Export',
    icon: Network,
    keywords: 'all notations erd diagram crow chen barker uml notation direction attributes svg png print dpi export default notation layout orientation svg png export defaults',
  },
  {
    id: 'ingestion',
    label: 'Data Ingestion & Cleaning',
    icon: FileSpreadsheet,
    keywords: 'clean cleaning anomalies typo missing ai llm ollama claude review csv spreadsheet header preamble banner skip merge overlapping files import header detection spreadsheets multi-file merging',
  },
  {
    id: 'analysis',
    label: 'FD Mining & Analysis',
    icon: GitBranch,
    keywords: 'fd functional dependency sample exact near key ratio null semantics approximate confidence deterministic budget timeout combinations spurious coincidental minimum rows non-key determinant sampling near-key pruning null semantics determinism spurious-fd warnings',
  },
  {
    id: 'normalization',
    label: 'Normalization & Keys',
    icon: Layers,
    keywords: 'naming model rules ai 4nf mvd multivalued lossless verify join rows foreign key fk containment score table naming 4nf mvd search bounds lossless verification foreign-key thresholds',
  },
  {
    id: 'sql',
    label: 'SQL & Code Generation',
    icon: Database,
    keywords: 'all dialects sql ddl dialect sqlite postgresql mysql standard drop table index foreign key comments target sql dialect indexes drop statements header comments',
  },
  {
    id: 'performance',
    label: 'Performance & Memory',
    icon: Cpu,
    keywords: 'memory ram low parallel threads workers cpu budget intermediate rows large csv low-memory mode parallel file threads memory budgets intermediate rows',
  },
  {
    id: 'learning',
    label: 'Learning & Teaching',
    icon: GraduationCap,
    keywords: 'student teaching learning education hints theory explanations bcnf 3nf 4nf guided explanations relational theory hints students instructors',
  },
];

interface SettingRowProps {
  id: string;
  label: string;
  control: React.ReactNode;
}

function SettingRow({ id, label, control }: SettingRowProps) {
  return (
    <div className="flex flex-col justify-between gap-3 py-3 sm:flex-row sm:items-center">
      <label htmlFor={id} className="min-w-0 pr-2 text-sm font-medium text-gray-900">
        {label}
      </label>
      <div className="shrink-0">{control}</div>
    </div>
  );
}

interface Props {
  onBack: () => void;
}

export default function SettingsPage({ onBack }: Props) {
  const { settings, activePreset, update, applyPreset, reset } = useAppSettings();
  const [activeCategory, setActiveCategory] = useState<CategoryId>('appearance');
  const [search, setSearch] = useState('');
  const fileInputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        const target = e.target as HTMLElement | null;
        const tag = target?.tagName;
        // Escape inside an open dropdown closes the dropdown, not the page.
        const inPopup = !!target?.closest?.('[role="listbox"], [data-radix-popper-content-wrapper]');
        if (tag !== 'INPUT' && tag !== 'SELECT' && tag !== 'TEXTAREA' && !inPopup && !e.defaultPrevented) {
          onBack();
        }
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [onBack]);

  const matchingCategories = useMemo(() => {
    const q = search.trim().toLowerCase();
    if (!q) return CATEGORIES;
    // Every word must appear somewhere in the section, so "dark mode" or "sql dialect" still find it.
    const words = q.split(/\s+/);
    return CATEGORIES.filter(c => {
      const text = `${c.label} ${c.keywords}`.toLowerCase();
      return words.every(w => text.includes(w));
    });
  }, [search]);

  const shownCategories = search.trim()
    ? matchingCategories
    : CATEGORIES.filter(c => c.id === activeCategory);

  const handlePreset = (id: SettingsPresetId) => {
    applyPreset(id);
    const meta = SETTINGS_PRESETS.find(p => p.id === id);
    if (meta) toast('info', `Applied ${meta.label} settings preset`);
  };

  const handleExport = () => {
    saveFile('dbe2-settings.json', exportSettingsJson(settings), 'application/json')
      .then(saved => {
        // The desktop app confirms a save itself; a cancelled dialog is not an export.
        if (saved && !isDesktopTauri()) toast('info', 'Exported settings to dbe2-settings.json');
      })
      .catch(() => toast('error', 'Could not save dbe2-settings.json'));
  };

  const handleImport = async (file: File | undefined) => {
    if (!file) return;
    try {
      const text = await file.text();
      update(await parseSettingsJson(text, settings));
      toast('info', `Imported settings from ${file.name}`);
    } catch {
      toast('error', 'Could not read settings JSON file');
    } finally {
      if (fileInputRef.current) fileInputRef.current.value = '';
    }
  };

  const handleReset = () => {
    reset();
    toast('info', 'Settings restored to defaults');
  };

  const renderCategory = (cat: CategoryMeta) => {
    switch (cat.id) {
      case 'appearance':
        return (
          <div className="divide-y divide-gray-200">
            <SettingRow
              id="set-theme"
              label="Color theme"
              control={
                <SegmentedControl
                  id="set-theme"
                  label="Color theme"
                  value={settings.theme}
                  onValueChange={v => update({ theme: v })}
                  options={[
                    { value: 'system', label: 'System', icon: <Monitor aria-hidden /> },
                    { value: 'light', label: 'Light', icon: <Sun aria-hidden /> },
                    { value: 'dark', label: 'Dark', icon: <Moon aria-hidden /> },
                  ]}
                />
              }
            />
            <SettingRow
              id="set-minimap"
              label="ER diagram minimap"
              control={
                <Switch
                  id="set-minimap"
                  checked={settings.showMinimap}
                  onCheckedChange={v => update({ showMinimap: v })}
                />
              }
            />
            <SettingRow
              id="set-density"
              label="Compact density"
              control={
                <Switch
                  id="set-density"
                  checked={settings.compactDensity}
                  onCheckedChange={v => update({ compactDensity: v })}
                />
              }
            />
            <SettingRow
              id="set-confirm-close"
              label="Confirm before closing active workspaces"
              control={
                <Switch
                  id="set-confirm-close"
                  checked={settings.confirmCloseWorkspace}
                  onCheckedChange={v => update({ confirmCloseWorkspace: v })}
                />
              }
            />
          </div>
        );

      case 'erd':
        return (
          <div className="divide-y divide-gray-200">
            <SettingRow
              id="set-erd-notation"
              label="ER notation"
              control={
                <SimpleSelect
                  id="set-erd-notation"
                  value={settings.erdNotation}
                  onValueChange={v => update({ erdNotation: v as ErdNotationSetting })}
                  options={[
                    { value: 'crow', label: 'Crow’s foot (IE)' },
                    { value: 'chen', label: 'Chen (Elmasri & Navathe)' },
                    { value: 'barker', label: 'Barker (Oracle CASE)' },
                    { value: 'uml', label: 'UML Class Diagram' },
                    { value: 'all', label: 'All notations' },
                  ]}
                />
              }
            />
            <SettingRow
              id="set-erd-direction"
              label="Layout direction"
              control={
                <SimpleSelect
                  id="set-erd-direction"
                  value={settings.erdDirection}
                  onValueChange={v => update({ erdDirection: v as ErdDirection })}
                  options={[
                    { value: 'TB', label: 'Top to bottom' },
                    { value: 'LR', label: 'Left to right' },
                  ]}
                />
              }
            />
            <SettingRow
              id="set-erd-attrs"
              label="Attribute visibility"
              control={
                <SimpleSelect
                  id="set-erd-attrs"
                  value={settings.erdShowAttributes}
                  onValueChange={v => update({ erdShowAttributes: v as AppSettings['erdShowAttributes'] })}
                  options={[
                    { value: 'auto', label: 'Automatic' },
                    { value: 'always', label: 'Always show' },
                    { value: 'never', label: 'Entity overview only' },
                  ]}
                />
              }
            />
            <SettingRow
              id="set-erd-export-theme"
              label="SVG / PNG export theme"
              control={
                <SimpleSelect
                  id="set-erd-export-theme"
                  value={settings.erdExportTheme}
                  onValueChange={v => update({ erdExportTheme: v as AppSettings['erdExportTheme'] })}
                  options={[
                    { value: 'match', label: 'Match UI theme' },
                    { value: 'light', label: 'Light' },
                    { value: 'dark', label: 'Dark' },
                    { value: 'print', label: 'Print / Paper B&W' },
                  ]}
                />
              }
            />
            <SettingRow
              id="set-erd-png-scale"
              label="PNG export resolution"
              control={
                <SimpleSelect
                  id="set-erd-png-scale"
                  value={String(settings.erdPngScale)}
                  onValueChange={v => update({ erdPngScale: Number(v) === 3 ? 3 : 2 })}
                  options={[
                    { value: '2', label: '2× (Standard HiDPI)' },
                    { value: '3', label: '3× (Publication Print)' },
                  ]}
                />
              }
            />
          </div>
        );

      case 'ingestion':
        return (
          <div className="divide-y divide-gray-200">
            <SettingRow
              id="set-skip-preamble"
              label="Auto-skip spreadsheet title & banner rows"
              control={
                <Switch
                  id="set-skip-preamble"
                  checked={settings.skipPreambleRows}
                  onCheckedChange={v => update({ skipPreambleRows: v })}
                />
              }
            />
            <SettingRow
              id="set-merge-overlap"
              label="Merge overlapping CSV exports"
              control={
                <Switch
                  id="set-merge-overlap"
                  checked={settings.mergeOverlappingFiles}
                  onCheckedChange={v => update({ mergeOverlappingFiles: v })}
                />
              }
            />
            <SettingRow
              id="set-repair-anomalies"
              label="Repair typos, gaps and mixed formats"
              control={
                <Switch
                  id="set-repair-anomalies"
                  checked={settings.repairAnomalies}
                  onCheckedChange={v => update({ repairAnomalies: v })}
                />
              }
            />
            {settings.repairAnomalies && !isTauriMobile() && (
              <>
            <SettingRow
              id="set-ai-review"
              label="AI review of what the rules cannot settle"
              control={
                <SimpleSelect
                  id="set-ai-review"
                  value={settings.aiReview}
                  onValueChange={v => update({ aiReview: v as 'local' | 'claude' | 'off' })}
                  options={[
                    { value: 'local', label: 'Local model (Ollama, LM Studio)' },
                    { value: 'claude', label: 'Claude (sends table samples)' },
                    { value: 'off', label: 'Off' },
                  ]}
                />
              }
            />
            {settings.aiReview === 'local' && (
              <>
            <SettingRow
              id="set-ai-url"
              label="Model server address"
              control={
                <Input
                  key={settings.aiLocalUrl}
                  id="set-ai-url"
                  className="w-64 max-w-full"
                  spellCheck={false}
                  defaultValue={settings.aiLocalUrl}
                  placeholder="http://127.0.0.1:11434"
                  onBlur={e => e.target.value !== settings.aiLocalUrl && update({ aiLocalUrl: e.target.value })}
                />
              }
            />
            <SettingRow
              id="set-ai-local-model"
              label="Model name"
              control={
                <Input
                  key={settings.aiLocalModel}
                  id="set-ai-local-model"
                  className="w-64 max-w-full"
                  spellCheck={false}
                  defaultValue={settings.aiLocalModel}
                  placeholder="First installed model"
                  onBlur={e => e.target.value !== settings.aiLocalModel && update({ aiLocalModel: e.target.value })}
                />
              }
            />
              </>
            )}
            {settings.aiReview === 'claude' && (
              <>
            <SettingRow
              id="set-ai-claude-model"
              label="Claude model"
              control={
                <Input
                  key={settings.aiClaudeModel}
                  id="set-ai-claude-model"
                  className="w-64 max-w-full"
                  spellCheck={false}
                  defaultValue={settings.aiClaudeModel}
                  placeholder="claude-opus-5-6"
                  onBlur={e => e.target.value !== settings.aiClaudeModel && update({ aiClaudeModel: e.target.value })}
                />
              }
            />
                <p className="py-3 text-sm text-gray-700">
                  Sends column names, example values and suspicious values to the Claude API. Sign in with <code>ant auth login</code>, or set{' '}
                  <code>ANTHROPIC_API_KEY</code>, then restart the app.
                </p>
              </>
            )}
              </>
            )}
          </div>
        );

      case 'analysis':
        return (
          <div className="divide-y divide-gray-200">
            <SettingRow
              id="set-max-lhs"
              label="Max determinant size (LHS)"
              control={
                <NumberField id="set-max-lhs" min={1} max={6} value={settings.maxLhsSize} onValueChange={v => update({ maxLhsSize: v })} />
              }
            />
            <SettingRow
              id="set-fd-sample"
              label="FD sampling row count (0 = exact full scan)"
              control={
                <NumberField id="set-fd-sample" min={0} max={500000} step={1000} value={settings.fdSampleSize} onValueChange={v => update({ fdSampleSize: v })} />
              }
            />
            <SettingRow
              id="set-near-key"
              label="Near-key pruning ratio (1.00 = off)"
              control={
                <NumberField id="set-near-key" min={0.5} max={1} step={0.05} value={settings.nearKeyRatio} onValueChange={v => update({ nearKeyRatio: v })} />
              }
            />
            <SettingRow
              id="set-null-sem"
              label="NULL comparison semantics"
              control={
                <SimpleSelect
                  id="set-null-sem"
                  value={settings.fdNullSemantics}
                  onValueChange={v => update({ fdNullSemantics: v as 'equal' | 'distinct' })}
                  options={[
                    { value: 'equal', label: 'Equal (NULL = NULL)' },
                    { value: 'distinct', label: 'Distinct (SQL NULL ≠ NULL)' },
                  ]}
                />
              }
            />
            <SettingRow
              id="set-complete-det"
              label="Complete determinants only"
              control={
                <Switch
                  id="set-complete-det"
                  checked={settings.completeDeterminantsOnly}
                  onCheckedChange={v => update({ completeDeterminantsOnly: v })}
                />
              }
            />
            <SettingRow
              id="set-approx-fds"
              label="Use approximate FDs for schema synthesis"
              control={
                <Switch
                  id="set-approx-fds"
                  checked={settings.acceptApproximateFDs}
                  onCheckedChange={v => update({ acceptApproximateFDs: v })}
                />
              }
            />
            <SettingRow
              id="set-min-conf"
              label="Minimum approximate FD confidence"
              control={
                <NumberField id="set-min-conf" min={0.5} max={1} step={0.05} value={settings.minFdConfidence} onValueChange={v => update({ minFdConfidence: v })} />
              }
            />
            <SettingRow
              id="set-min-rows"
              label="Minimum rows for non-key determinants"
              control={
                <NumberField
                  id="set-min-rows"
                  min={0}
                  max={1000}
                  step={5}
                  value={settings.minRowsForNonKeyDeterminants}
                  onValueChange={v => update({ minRowsForNonKeyDeterminants: v })}
                />
              }
            />
            <SettingRow
              id="set-det-budget"
              label="Deterministic FD search budget"
              control={
                <Switch
                  id="set-det-budget"
                  checked={settings.deterministicFdBudget}
                  onCheckedChange={v => update({ deterministicFdBudget: v })}
                />
              }
            />
            {settings.deterministicFdBudget ? (
              <SettingRow
                id="set-max-combos"
                label="Max FD combinations evaluated"
                control={
                  <NumberField id="set-max-combos" min={10000} max={10000000} step={50000} value={settings.maxFdCombinations} onValueChange={v => update({ maxFdCombinations: v })} />
                }
              />
            ) : (
              <SettingRow
                id="set-fd-timeout"
                label="FD mining time budget (ms, 0 = unlimited)"
                control={
                  <NumberField id="set-fd-timeout" min={0} max={600000} step={5000} value={settings.timeoutMs} onValueChange={v => update({ timeoutMs: v })} />
                }
              />
            )}
            <SettingRow
              id="set-flag-spurious"
              label="Flag potentially coincidental FDs"
              control={
                <Switch
                  id="set-flag-spurious"
                  checked={settings.flagSpuriousFds}
                  onCheckedChange={v => update({ flagSpuriousFds: v })}
                />
              }
            />
          </div>
        );

      case 'normalization':
        return (
          <div className="divide-y divide-gray-200">
            <SettingRow
              id="set-naming-mode"
              label="Relation naming strategy"
              control={
                <SimpleSelect
                  id="set-naming-mode"
                  value={settings.namingMode}
                  onValueChange={v => update({ namingMode: v as 'model' | 'rules' })}
                  options={[
                    { value: 'model', label: 'On-device AI model' },
                    { value: 'rules', label: 'Instant key rules' },
                  ]}
                />
              }
            />
            <SettingRow
              id="set-mvd-cols"
              label="4NF MVD search max columns"
              control={
                <NumberField id="set-mvd-cols" min={6} max={36} value={settings.mvdMaxAttributes} onValueChange={v => update({ mvdMaxAttributes: v })} />
              }
            />
            <SettingRow
              id="set-mvd-timeout"
              label="4NF MVD time budget (ms)"
              control={
                <NumberField id="set-mvd-timeout" min={1000} max={120000} step={1000} value={settings.mvdTimeoutMs} onValueChange={v => update({ mvdTimeoutMs: v })} />
              }
            />
            <SettingRow
              id="set-lossless-rows"
              label="Lossless instance verification row limit"
              control={
                <NumberField id="set-lossless-rows" min={10000} max={10000000} step={100000} value={settings.losslessVerifyMaxRows} onValueChange={v => update({ losslessVerifyMaxRows: v })} />
              }
            />
            <SettingRow
              id="set-fk-cont"
              label="Cross-table FK minimum containment"
              control={
                <NumberField id="set-fk-cont" min={0.5} max={1} step={0.05} value={settings.fkMinContainment} onValueChange={v => update({ fkMinContainment: v })} />
              }
            />
            <SettingRow
              id="set-fk-score"
              label="Cross-table FK minimum confidence score"
              control={
                <NumberField id="set-fk-score" min={0.4} max={0.95} step={0.05} value={settings.fkMinScore} onValueChange={v => update({ fkMinScore: v })} />
              }
            />
          </div>
        );

      case 'sql':
        return (
          <div className="divide-y divide-gray-200">
            <SettingRow
              id="set-sql-dialect"
              label="SQL dialect"
              control={
                <SimpleSelect
                  id="set-sql-dialect"
                  value={settings.sqlDialect}
                  onValueChange={v => update({ sqlDialect: v as SqlDialectSetting })}
                  options={[...SQL_DIALECTS.map(d => ({ value: d.id, label: d.label })), { value: 'all', label: 'All dialects' }]}
                />
              }
            />
            <SettingRow
              id="set-sql-drop"
              label="Emit DROP TABLE IF EXISTS"
              control={
                <Switch
                  id="set-sql-drop"
                  checked={settings.sqlIncludeDropTable}
                  onCheckedChange={v => update({ sqlIncludeDropTable: v })}
                />
              }
            />
            <SettingRow
              id="set-sql-indexes"
              label="Generate foreign-key indexes"
              control={
                <Switch
                  id="set-sql-indexes"
                  checked={settings.sqlIncludeFkIndexes}
                  onCheckedChange={v => update({ sqlIncludeFkIndexes: v })}
                />
              }
            />
            <SettingRow
              id="set-sql-comments"
              label="Include descriptive SQL comments"
              control={
                <Switch
                  id="set-sql-comments"
                  checked={settings.sqlIncludeComments}
                  onCheckedChange={v => update({ sqlIncludeComments: v })}
                />
              }
            />
          </div>
        );

      case 'performance':
        return (
          <div className="divide-y divide-gray-200">
            <SettingRow
              id="set-low-mem"
              label="Low-memory mode"
              control={
                <Switch
                  id="set-low-mem"
                  checked={settings.lowMemoryMode}
                  onCheckedChange={v => update({ lowMemoryMode: v })}
                />
              }
            />
            <SettingRow
              id="set-parallel"
              label="Parallel multi-file processing"
              control={
                <Switch
                  id="set-parallel"
                  checked={settings.enableParallelProcessing}
                  onCheckedChange={v => update({ enableParallelProcessing: v })}
                />
              }
            />
            <SettingRow
              id="set-max-files"
              label="Max parallel files (0 = auto)"
              control={
                <NumberField id="set-max-files" min={0} max={32} value={settings.maxParallelFiles} onValueChange={v => update({ maxParallelFiles: v })} />
              }
            />
            <SettingRow
              id="set-mem-budget"
              label="Memory budget in MB (0 = auto)"
              control={
                <NumberField id="set-mem-budget" min={0} max={131072} step={512} value={settings.memoryBudgetMb} onValueChange={v => update({ memoryBudgetMb: v })} />
              }
            />
            <SettingRow
              id="set-keep-inter"
              label="Retain intermediate 2NF rows on large tables"
              control={
                <Switch
                  id="set-keep-inter"
                  checked={settings.keepIntermediateRows}
                  onCheckedChange={v => update({ keepIntermediateRows: v })}
                />
              }
            />
          </div>
        );

      case 'learning':
        return (
          <div className="divide-y divide-gray-200">
            <SettingRow
              id="set-teaching-mode"
              label="Student & Teaching mode"
              control={
                <Switch
                  id="set-teaching-mode"
                  checked={settings.teachingMode}
                  onCheckedChange={v => update({ teachingMode: v })}
                />
              }
            />
            <SettingRow
              id="set-theory-notes"
              label="Show relational theory notes"
              control={
                <Switch
                  id="set-theory-notes"
                  checked={settings.showTheoryExplanations}
                  onCheckedChange={v => update({ showTheoryExplanations: v })}
                />
              }
            />
          </div>
        );
    }
  };

  return (
    <div
      className="nf-shell nf-output-page"
      style={{ ['--nf-palette-width' as string]: '224px' }}
    >
      {/* Same header as the Results page: logo and Back on the left, the page title, and the page's icon actions. */}
      <header className="nf-header">
        <div className="grid w-full grid-cols-[1fr_auto_1fr] items-center gap-3 px-3 py-1.5">
          <div className="flex min-w-0 items-center gap-3">
            <img src="/icon.png" alt="DBE₂" className="h-7 w-7 shrink-0 object-contain" />
            <Button variant="ghost" onClick={onBack} aria-label="Back to the previous page" className="shrink-0">
              <ArrowLeft />
              <span className="hidden sm:inline">Back</span>
            </Button>
          </div>
          <h1 className="min-w-0 truncate text-sm font-medium text-gray-900">Settings</h1>
          <div className="flex items-center justify-end gap-1">
            <input
              ref={fileInputRef}
              type="file"
              accept="application/json,.json"
              className="hidden"
              aria-label="Import settings JSON"
              onChange={e => void handleImport(e.target.files?.[0])}
            />
            <IconButton label="Import settings from a JSON file" icon={<Upload />} onClick={() => fileInputRef.current?.click()} />
            <IconButton label="Export settings to a JSON file" icon={<Download />} onClick={handleExport} />
            <IconButton label="Reset all settings to defaults" icon={<RotateCcw />} onClick={handleReset} />
          </div>
        </div>
      </header>

      {/* Left category sidebar + right scrollable panels (direct grid children of .nf-shell) */}
      <aside className="nf-palette" aria-label="Settings categories">
        <nav className="flex h-full min-h-0 flex-col overflow-hidden rounded-[inherit]" aria-label="Settings sections">
          <div className="flex shrink-0 items-baseline gap-2 border-b border-gray-200 px-3 py-2.5">
            <h2 className="text-sm font-semibold text-gray-900">Sections</h2>
            <span className="text-xs tabular-nums text-gray-500">{CATEGORIES.length}</span>
          </div>
          <div className="relative shrink-0 px-2 pt-2">
            <Search className="pointer-events-none absolute left-4.5 top-1/2 mt-1 size-3.5 -translate-y-1/2 text-gray-500" aria-hidden />
            <Input
              type="search"
              value={search}
              onChange={e => setSearch(e.target.value)}
              placeholder="Search settings…"
              aria-label="Search settings"
              className="pl-8"
            />
          </div>
          <ul className="min-h-0 flex-1 space-y-0.5 overflow-y-auto overscroll-contain px-2 pb-2 pt-2">
            {CATEGORIES.map(cat => {
              const Icon = cat.icon;
              const selected = !search.trim() && activeCategory === cat.id;
              const matched = !search.trim() || matchingCategories.includes(cat);
              return (
                <li key={cat.id}>
                  <button
                    type="button"
                    onClick={() => {
                      setSearch('');
                      setActiveCategory(cat.id);
                    }}
                    aria-current={selected ? 'page' : undefined}
                    className={[
                      'group relative flex w-full items-center gap-2 rounded-lg px-2 py-1.5 text-left transition-colors',
                      'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-gray-400',
                      selected ? '' : 'hover:bg-gray-100',
                      matched ? '' : 'opacity-40',
                    ].join(' ')}
                  >
                    {selected && (
                      <motion.span
                        layoutId="nf-settings-active"
                        className="absolute inset-0 rounded-lg bg-gray-100"
                        transition={{ type: 'spring', stiffness: 500, damping: 40 }}
                        aria-hidden
                      />
                    )}
                    <span
                      className={`relative flex size-5 shrink-0 items-center justify-center [&_svg]:size-4 ${selected ? 'text-gray-900' : 'text-gray-500'}`}
                      aria-hidden
                    >
                      <Icon />
                    </span>
                    <span className={`relative min-w-0 flex-1 truncate text-sm ${selected ? 'font-medium text-gray-900' : 'text-gray-700'}`}>
                      {cat.label}
                    </span>
                  </button>
                </li>
              );
            })}
          </ul>
        </nav>
      </aside>

      <main className="nf-canvas-panel">
        <motion.div
          key={search.trim() ? 'search' : activeCategory}
          initial={{ opacity: 0, y: 6 }}
          animate={{ opacity: 1, y: 0 }}
          transition={{ duration: 0.22, ease: [0.16, 1, 0.3, 1] }}
          className="min-h-0 flex-1 overflow-y-auto p-6"
          role="region"
          aria-label="Settings options"
          tabIndex={0}
        >
          <div className="mx-auto max-w-3xl space-y-6">
            {/* Quick Role Presets */}
            <section aria-label="Role presets" className="overflow-hidden rounded-lg border border-gray-200 bg-white shadow-sm">
              <div className="flex items-center gap-2 border-b border-gray-200 bg-gray-50 px-5 py-3">
                <Sparkles className="size-4 text-teal-600" aria-hidden />
                <h2 className="text-sm font-semibold text-gray-900">Profiles</h2>
              </div>
              <div className="p-5">
              <div className="flex flex-wrap gap-2" role="group" aria-label="Settings presets">
                {SETTINGS_PRESETS.map(p => (
                  <Button
                    key={p.id}
                    size="sm"
                    variant={activePreset === p.id ? 'primary' : 'secondary'}
                    aria-pressed={activePreset === p.id}
                    onClick={() => handlePreset(p.id)}
                  >
                    {p.label}
                  </Button>
                ))}
              </div>
              </div>
            </section>

            {/* Category Cards */}
            {shownCategories.length === 0 ? (
              <div className="rounded-lg border border-gray-200 bg-white p-8 text-center text-sm text-gray-600 shadow-sm">
                No settings match “{search}”.
              </div>
            ) : (
              shownCategories.map(cat => {
                const Icon = cat.icon;
                return (
                  <section
                    key={cat.id}
                    aria-labelledby={`heading-${cat.id}`}
                    className="overflow-hidden rounded-lg border border-gray-200 bg-white shadow-sm"
                  >
                    <div className="flex items-center gap-2 border-b border-gray-200 bg-gray-50 px-5 py-3">
                      <Icon className="size-4 shrink-0 text-teal-600" aria-hidden />
                      <h2 id={`heading-${cat.id}`} className="text-sm font-semibold text-gray-900">
                        {cat.label}
                      </h2>
                    </div>
                    <div className="px-5 py-1">{renderCategory(cat)}</div>
                  </section>
                );
              })
            )}
          </div>
        </motion.div>
      </main>
    </div>
  );
}
