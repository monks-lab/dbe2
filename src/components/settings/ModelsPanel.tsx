import { useEffect, useId, useState } from 'react';
import { Check, Cpu, Download, KeyRound, Search, Trash2, X } from 'lucide-react';
import { ConfirmDialog } from '@/components/common/ConfirmDialog';
import { Button, IconButton } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { SimpleSelect } from '@/components/ui/select';
import { useModels } from '../../hooks/useModels';
import {
  cancelDownload,
  canRunModels,
  chooseGpu,
  deleteModel,
  downloadModel,
  fileSize,
  modelFiles,
  refreshModels,
  saveToken,
  searchModels,
  type Download as Progress,
  type FoundModel,
  type GpuBackend,
  type ModelKind,
} from '../../services/ai/models';
import type { AppSettings } from '../../services/appSettings';

interface Props {
  settings: AppSettings;
  update: (patch: Partial<AppSettings>) => void;
}

const row = 'flex flex-col justify-between gap-3 py-3 sm:flex-row sm:items-center';
const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

function ProgressBar({ id, progress }: { id: string; progress: Progress }) {
  const percent = progress.total ? Math.floor((progress.done / progress.total) * 100) : 0;
  return (
    <div className="flex items-center gap-2">
      <div className="w-44">
        <div
          className="h-1.5 overflow-hidden rounded-full bg-gray-200"
          role="progressbar"
          aria-label={`Downloading ${progress.label}`}
          aria-valuenow={percent}
          aria-valuemin={0}
          aria-valuemax={100}
        >
          <div className="h-full bg-teal-600" style={{ width: `${percent}%` }} />
        </div>
        <p className="mt-1 text-xs tabular-nums text-gray-600">
          {progress.total ? `${fileSize(progress.done)} of ${fileSize(progress.total)}` : 'Starting…'}
        </p>
      </div>
      <IconButton variant="ghost" size="icon-sm" label={`Pause ${progress.label}`} icon={<X />} onClick={() => cancelDownload(id)} />
    </div>
  );
}

/** The downloaded and suggested models of one kind. */
export function ModelList({ kind, chosen, onChoose }: { kind: ModelKind; chosen: string; onChoose: (id: string) => void }) {
  const { models, downloads } = useModels();
  const [doomed, setDoomed] = useState<string | null>(null);
  if (!models) return null;
  const installed = models.installed.filter(m => m.kind === kind);
  const recommended = models.recommended.filter(m => m.kind === kind);
  const others = installed.filter(m => !recommended.some(r => r.id === m.id));
  const inUse = installed.find(m => m.id === chosen)?.id ?? installed[0]?.id;
  const rows = [
    ...recommended.map(r => ({ id: r.id, repo: r.repo, file: r.file, size: r.size, label: r.label, detail: `${r.license}. ${r.note}` })),
    ...others.map(m => ({ id: m.id, repo: m.repo, file: m.file, size: m.size, label: m.file.replace(/\.gguf$/i, ''), detail: m.repo })),
  ];
  return (
    <ul className="divide-y divide-gray-200">
      {rows.map(m => {
        const have = installed.some(i => i.id === m.id);
        const progress = downloads[m.id];
        return (
          <li key={m.id} className={row}>
            <div className="min-w-0 pr-2">
              <p className="text-sm font-medium text-gray-900">
                {m.label} <span className="font-normal text-gray-600">· {fileSize(m.size)}</span>
              </p>
              <p className="text-xs text-gray-600 [overflow-wrap:anywhere]">{m.detail}</p>
            </div>
            <div className="flex shrink-0 items-center gap-1">
              {progress ? (
                <ProgressBar id={m.id} progress={progress} />
              ) : have ? (
                <>
                  {inUse === m.id ? (
                    <span className="flex items-center gap-1 px-2 text-sm text-teal-700">
                      <Check className="size-4" aria-hidden /> In use
                    </span>
                  ) : (
                    <Button size="sm" onClick={() => onChoose(m.id)} aria-label={`Use ${m.label}`}>Use</Button>
                  )}
                  <IconButton variant="ghost" size="icon-sm" label={`Delete ${m.label}`} icon={<Trash2 />} onClick={() => setDoomed(m.id)} />
                </>
              ) : (
                <Button size="sm" onClick={() => void downloadModel(m.repo, m.file, kind)} aria-label={`Download ${m.label}, ${fileSize(m.size)}`}>
                  <Download />
                  <span>Download</span>
                </Button>
              )}
            </div>
          </li>
        );
      })}
      {doomed && (
        <ConfirmDialog
          title="Delete this model?"
          message={`${rows.find(r => r.id === doomed)?.label ?? doomed} is removed from this computer. Using it again means downloading it again.`}
          confirmLabel="Delete model"
          tone="danger"
          onCancel={() => setDoomed(null)}
          onConfirm={() => {
            void deleteModel(doomed);
            setDoomed(null);
          }}
        />
      )}
    </ul>
  );
}

function HubSearch() {
  const { downloads, models } = useModels();
  const [kind, setKind] = useState<ModelKind>('llm');
  const [query, setQuery] = useState('');
  const [found, setFound] = useState<FoundModel[] | null>(null);
  const [open, setOpen] = useState<{ repo: string; files: Array<{ file: string; size: number }> } | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');

  const run = async (work: () => Promise<void>) => {
    setBusy(true);
    setError('');
    try {
      await work();
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="space-y-3 py-3">
      <form
        className="flex flex-wrap gap-2"
        onSubmit={e => {
          e.preventDefault();
          void run(async () => {
            setOpen(null);
            setFound(await searchModels(query, kind));
          });
        }}
      >
        <label htmlFor="set-hub-kind" className="sr-only">Kind of model</label>
        <SimpleSelect
          id="set-hub-kind"
          value={kind}
          onValueChange={v => {
            setKind(v as ModelKind);
            setFound(null);
            setOpen(null);
          }}
          options={[
            { value: 'llm', label: 'Language model' },
            { value: 'decision', label: 'Decision model' },
          ]}
        />
        <Input id="set-hub-search" className="min-w-0 flex-1" aria-label="Search Hugging Face" placeholder={`Search Hugging Face, for example ${kind === 'llm' ? 'qwen3' : 'vllm-d3'}`} value={query} onChange={e => setQuery(e.target.value)} />
        <Button type="submit" disabled={busy}>
          <Search />
          <span>{busy ? 'Searching…' : 'Search'}</span>
        </Button>
      </form>
      {kind === 'decision' && (
        <p className="text-xs text-gray-600">Many models called decision models need a program of their own. The ones published by ggml-org work here.</p>
      )}
      {error && <p role="alert" className="text-sm text-red-700">{error}</p>}
      {found && found.length === 0 && <p className="text-sm text-gray-600">No GGUF models match.</p>}
      {found && found.length > 0 && (
        <ul className="max-h-80 divide-y divide-gray-200 overflow-y-auto rounded-lg border border-gray-200 px-3">
          {found.map(f => (
            <li key={f.repo} className="py-2">
              <button
                type="button"
                aria-expanded={open?.repo === f.repo}
                className="w-full rounded text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-gray-400"
                onClick={() => (open?.repo === f.repo ? setOpen(null) : void run(async () => setOpen(await modelFiles(f.repo))))}
              >
                <span className="block text-sm font-medium text-gray-900 [overflow-wrap:anywhere]">{f.repo}</span>
                <span className="text-xs text-gray-600">
                  {f.downloads.toLocaleString()} downloads · {f.license ?? 'no licence stated'}
                  {f.gated && ' · needs a token with access'}
                </span>
              </button>
              {open?.repo === f.repo && (
                <ul className="mt-2 space-y-1">
                  {open.files.length === 0 && <li className="text-sm text-gray-600">No single-file GGUF model here.</li>}
                  {open.files.map(m => {
                    const id = `${open.repo}/${m.file}`;
                    const have = models?.installed.some(i => i.id === id);
                    return (
                      <li key={m.file} className="flex items-center justify-between gap-2 text-sm">
                        <span className="min-w-0 [overflow-wrap:anywhere]">{m.file}</span>
                        {downloads[id] ? (
                          <ProgressBar id={id} progress={downloads[id]} />
                        ) : (
                          <Button size="sm" className="shrink-0" disabled={have} aria-label={`Download ${m.file}`} onClick={() => void downloadModel(open.repo, m.file, kind)}>
                            {have ? 'Downloaded' : fileSize(m.size)}
                          </Button>
                        )}
                      </li>
                    );
                  })}
                </ul>
              )}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

export function TokenRow() {
  const { models } = useModels();
  const [value, setValue] = useState('');
  const [busy, setBusy] = useState(false);
  const id = useId();
  if (!models) return null;
  const { set, source } = models.token;
  const note =
    source === 'environment'
      ? 'Using HF_TOKEN from the environment.'
      : source === 'session'
        ? 'Kept until the app closes: this system has no credential store.'
        : set
          ? 'Saved in your system’s credential store.'
          : 'Optional. Lifts download limits and opens models that ask for access.';
  const save = async (v: string) => {
    setBusy(true);
    if (await saveToken(v)) setValue('');
    setBusy(false);
  };
  return (
    <form
      className={row}
      onSubmit={e => {
        e.preventDefault();
        void save(value);
      }}
    >
      <div className="min-w-0 pr-2">
        <label htmlFor={id} className="text-sm font-medium text-gray-900">Hugging Face token</label>
        <p className="text-xs text-gray-600">{note}</p>
      </div>
      <div className="flex shrink-0 items-center gap-2">
        {set && source !== 'environment' ? (
          <Button size="sm" disabled={busy} onClick={() => void save('')}>Remove token</Button>
        ) : (
          <>
            <Input id={id} type="password" autoComplete="off" spellCheck={false} className="w-52" placeholder="hf_…" value={value} onChange={e => setValue(e.target.value)} />
            <Button type="submit" disabled={busy || !value.trim()}>
              <KeyRound />
              <span>{busy ? 'Checking…' : 'Save'}</span>
            </Button>
          </>
        )}
      </div>
    </form>
  );
}

/** Shown only when a dedicated graphics card was found. */
export function GpuRow({ settings }: Pick<Props, 'settings'>) {
  const { models, downloads } = useModels();
  if (!models || models.gpus.length === 0) return null;
  const busy = Object.keys(downloads).find(k => k.startsWith('engine/'));
  const name = (b: string) => (b === 'cuda' ? 'CUDA (NVIDIA)' : 'Vulkan');
  return (
    <div className={row}>
      <div className="min-w-0 pr-2">
        <label htmlFor="set-ai-gpu" className="text-sm font-medium text-gray-900">Run models on</label>
        <p className="text-xs text-gray-600">
          Found {models.gpus.map(g => `${g.name} (${(g.memoryMb / 1024).toFixed(0)} GB)`).join(', ')}.
        </p>
      </div>
      {busy ? (
        <ProgressBar id={busy} progress={downloads[busy]} />
      ) : (
        <SimpleSelect
          id="set-ai-gpu"
          value={settings.aiGpu}
          onValueChange={v => void chooseGpu(v as 'off' | GpuBackend)}
          options={models.engines.map(e => ({
            value: e.backend === 'cpu' ? 'off' : e.backend,
            label: `${e.backend === 'cpu' ? 'Processor' : name(e.backend)}${e.installed ? '' : ` · ${fileSize(e.size)} download`}`,
          }))}
        />
      )}
    </div>
  );
}

/** The "AI models & GPU" section of Settings. */
export function ModelsPanel({ settings, update }: Props) {
  const { ai, checked, models } = useModels();
  useEffect(() => {
    void refreshModels();
  }, []);

  if (!canRunModels()) {
    return <p className="py-3 text-sm text-gray-700">Models run in the desktop app only, so data cleaning is off here.</p>;
  }
  const text = (key: 'aiLocalUrl' | 'aiLocalModel' | 'aiClaudeModel', id: string, label: string, placeholder: string) => (
    <div className={row}>
      <label htmlFor={id} className="text-sm font-medium text-gray-900">{label}</label>
      <Input
        key={settings[key]}
        id={id}
        className="w-64 max-w-full"
        spellCheck={false}
        defaultValue={settings[key]}
        placeholder={placeholder}
        onBlur={e => e.target.value !== settings[key] && update({ [key]: e.target.value })}
      />
    </div>
  );
  const local = settings.aiReview === 'models';
  return (
    <div className="divide-y divide-gray-200">
      <p className="flex items-start gap-2 py-3 text-sm text-gray-800" role="status">
        <Cpu className={`mt-0.5 size-4 shrink-0 ${ai.available ? 'text-teal-700' : 'text-gray-500'}`} aria-hidden />
        <span>
          {!checked
            ? 'Checking…'
            : ai.available
              ? `Ready: ${ai.model} cleans data and names tables.`
              : `Data cleaning is off: ${ai.reason}.`}
        </span>
      </p>
      <div className={row}>
        <label htmlFor="set-ai-review" className="text-sm font-medium text-gray-900">Language model from</label>
        <SimpleSelect
          id="set-ai-review"
          value={settings.aiReview}
          onValueChange={v => update({ aiReview: v as AppSettings['aiReview'] })}
          options={[
            { value: 'models', label: 'Hugging Face (runs on this computer)' },
            { value: 'server', label: 'Ollama or LM Studio' },
            { value: 'claude', label: 'Claude (sends table samples)' },
            { value: 'off', label: 'None' },
          ]}
        />
      </div>
      {settings.aiReview === 'server' && (
        <>
          {text('aiLocalUrl', 'set-ai-url', 'Model server address', 'http://127.0.0.1:11434')}
          {text('aiLocalModel', 'set-ai-local-model', 'Model name', 'First installed model')}
        </>
      )}
      {settings.aiReview === 'claude' && (
        <>
          {text('aiClaudeModel', 'set-ai-claude-model', 'Claude model', 'claude-opus-5-6')}
          <p className="py-3 text-sm text-gray-700">
            Sends column names, example values and suspicious values to the Claude API. Sign in with <code>ant auth login</code>, or set{' '}
            <code>ANTHROPIC_API_KEY</code>, then restart the app.
          </p>
        </>
      )}
      {!models && settings.aiReview !== 'off' && <p role="status" className="py-3 text-sm text-gray-600">Looking at what this computer can run…</p>}
      {models && !models.supported && settings.aiReview !== 'off' && (
        <p className="py-3 text-sm text-gray-700">Downloaded models cannot run on this kind of computer. A model server or Claude still works.</p>
      )}
      {models?.supported && settings.aiReview !== 'off' && (
        <>
          {local && (
            <section aria-label="Language models" className="py-3">
              <h3 className="text-sm font-semibold text-gray-900">Language model</h3>
              <p className="text-xs text-gray-600">Cleans your data step by step and names the tables.</p>
              <ModelList kind="llm" chosen={settings.aiLlm} onChoose={id => update({ aiLlm: id })} />
            </section>
          )}
          <section aria-label="Decision models" className="py-3">
            <h3 className="text-sm font-semibold text-gray-900">Decision model</h3>
            <p className="text-xs text-gray-600">Gives the language model a second opinion on which column rules are real. Optional.</p>
            <ModelList kind="decision" chosen={settings.aiDecision} onChoose={id => update({ aiDecision: id })} />
          </section>
          <GpuRow settings={settings} />
          <TokenRow />
          <section aria-label="Other models" className="py-3">
            <h3 className="text-sm font-semibold text-gray-900">Other models</h3>
            <p className="text-xs text-gray-600">Any GGUF model. A language model must support tool calls.</p>
            <HubSearch />
          </section>
        </>
      )}
    </div>
  );
}
