import { useState } from 'react';
import { Bot, Eye, Link2Off, RotateCcw, Sparkles, Wrench } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { useCleaningBlocked } from '../../hooks/useModels';
import type { CleaningRepair, DataCleaning } from '../../types';

const plural = (n: number, one: string, many = `${one}s`) => `${n.toLocaleString()} ${n === 1 ? one : many}`;
const SHOWN = 100;

function Heading({ icon, children }: { icon: React.ReactNode; children: React.ReactNode }) {
  return (
    <h4 className="flex items-center gap-2 text-xs font-semibold uppercase tracking-wider text-gray-600">
      {icon}
      {children}
    </h4>
  );
}

const value = (v: string) => (v ? <span className="font-mono">{v}</span> : <em className="text-gray-600">empty</em>);

function RepairText({ r }: { r: CleaningRepair }) {
  if (r.kind === 'duplicate') return <>{r.reason}</>;
  return (
    <>
      <span className="font-mono font-semibold">{r.column}</span>: {value(r.from)} → {value(r.to)}
      <span className="text-gray-600"> · {plural(r.cells, 'cell')} · {r.reason}</span>
    </>
  );
}

function reviewText(review: DataCleaning['review']): string | null {
  if (!review?.connected) return null;
  const rated = review.rated ? ` The decision model rated ${plural(review.rated, 'question')} first.` : '';
  const done = `Cleaned by ${review.model} (${review.tables} of ${plural(review.asked, 'table')}).${rated}`;
  return review.error ? `${done} ${review.error}` : done;
}

/** What the agent did, step by step. */
function AgentLog({ log }: { log: NonNullable<NonNullable<DataCleaning['review']>['log']> }) {
  return (
    <details className="rounded-lg border border-gray-200 px-3 py-2">
      <summary className="cursor-pointer font-medium text-gray-900">What the agent did</summary>
      {log.map(t => (
        <div key={t.table} className="mt-2">
          <p className="font-mono font-semibold">{t.table}</p>
          <ol className="mt-1 space-y-0.5">
            {t.steps.map((s, i) => (
              <li key={i} className={s.ok ? '' : 'text-gray-600'}>
                {s.ok ? '' : 'Refused by the engine: '}
                {s.text}
              </li>
            ))}
          </ol>
        </div>
      ))}
    </details>
  );
}

interface Props {
  cleaning?: DataCleaning | null;
  onKeepOriginals?: (ids: string[]) => void;
  /** Opens the AI model settings. */
  onGetModel?: () => void;
}

/**
 * Everything the cleaning step changed, left open or ignored. A repair that is wrong can be ticked, and the pipeline
 * runs again with the original values.
 */
export function DataCleaningSection({ cleaning, onKeepOriginals, onGetModel }: Props) {
  const blocked = useCleaningBlocked();
  const [ticked, setTicked] = useState<string[]>([]);
  const tables = cleaning?.tables ?? [];
  const review = reviewText(cleaning?.review);
  // Grayed out: nothing was cleaned, because no language model was there to do it.
  const why = cleaning?.review && !cleaning.review.connected ? (cleaning.review.error ?? 'no language model is available') : blocked;
  if (why && !tables.length) {
    return (
      <section aria-labelledby="data-cleaning-title" className="flex flex-wrap items-center gap-x-4 gap-y-2 rounded-lg border border-dashed border-gray-300 bg-gray-50 px-5 py-3" data-disabled>
        <Sparkles className="size-4 text-gray-400" aria-hidden />
        <div className="min-w-0 flex-1">
          <h3 id="data-cleaning-title" className="text-sm font-semibold text-gray-500">Data cleaning</h3>
          <p className="text-sm text-gray-600 [overflow-wrap:anywhere]">Not done: {why}. The data was used as it is.</p>
        </div>
        {onGetModel && <Button size="sm" onClick={onGetModel}>Get a model</Button>}
      </section>
    );
  }
  if (!cleaning || (!tables.length && !review)) return null;
  const toggle = (id: string) => setTicked(t => (t.includes(id) ? t.filter(x => x !== id) : [...t, id]));

  return (
    <section aria-labelledby="data-cleaning-title" className="overflow-hidden rounded-lg border border-gray-200 bg-white shadow-sm">
      <div className="flex items-center gap-2 border-b border-gray-200 px-5 py-3">
        <Sparkles className="size-4 text-teal-700" aria-hidden />
        <h3 id="data-cleaning-title" className="text-sm font-semibold text-gray-900">Data cleaning</h3>
      </div>
      <div className="space-y-5 px-5 py-4 text-sm text-gray-800 [overflow-wrap:anywhere]">
        {review && (
          <p className="flex items-start gap-2">
            <Bot className="mt-0.5 size-4 shrink-0 text-gray-600" aria-hidden />
            <span>{review}</span>
          </p>
        )}
        {!!cleaning.review?.log?.length && <AgentLog log={cleaning.review.log} />}
        {tables.map(t => (
          <div key={t.table} className="space-y-3">
            <p>
              <span className="font-mono font-semibold">{t.table}</span>: {plural(t.cellsChanged, 'cell')} repaired, {plural(t.rowsRemoved, 'repeated row')} removed.
            </p>
            {t.repairs.length > 0 && (
              <div>
                <Heading icon={<Wrench className="size-3.5 text-teal-700" aria-hidden />}>Repaired · {t.repairs.length}</Heading>
                <ul className="mt-1.5 space-y-1">
                  {t.repairs.slice(0, SHOWN).map(r => (
                    <li key={r.id}>
                      <label className="flex items-start gap-2">
                        {onKeepOriginals && (
                          <input
                            type="checkbox"
                            className="mt-1 shrink-0"
                            checked={ticked.includes(r.id)}
                            onChange={() => toggle(r.id)}
                            aria-label={`Undo: ${r.column || 'repeated rows'} ${r.from} to ${r.to}`}
                          />
                        )}
                        <span>
                          <RepairText r={r} />
                          {r.source === 'model' && <span className="ml-1.5 rounded bg-gray-100 px-1.5 text-xs font-medium text-gray-700">AI</span>}
                        </span>
                      </label>
                    </li>
                  ))}
                </ul>
                {t.repairs.length > SHOWN && <p className="mt-1 text-gray-600">and {t.repairs.length - SHOWN} more</p>}
              </div>
            )}
            {t.issues.length > 0 && (
              <div>
                <Heading icon={<Eye className="size-3.5 text-amber-700" aria-hidden />}>Worth checking, not changed · {t.issues.length}</Heading>
                <ul className="mt-1.5 space-y-1">
                  {t.issues.slice(0, SHOWN).map((i, k) => (
                    <li key={k}>{i.column && <><span className="font-mono font-semibold">{i.column}</span>: </>}{i.message}.</li>
                  ))}
                </ul>
                {t.issues.length > SHOWN && <p className="mt-1 text-gray-600">and {t.issues.length - SHOWN} more</p>}
              </div>
            )}
            {t.ignoredDependencies.length > 0 && (
              <div>
                <Heading icon={<Link2Off className="size-3.5 text-gray-600" aria-hidden />}>Coincidences left out of the ER diagram · {t.ignoredDependencies.length}</Heading>
                <ul className="mt-1.5 space-y-1">
                  {t.ignoredDependencies.map((d, k) => (
                    <li key={k}><span className="font-mono">{d.determinant.join(', ')} → {d.dependent}</span><span className="text-gray-600"> · {d.reason}</span></li>
                  ))}
                </ul>
              </div>
            )}
          </div>
        ))}
        {onKeepOriginals && ticked.length > 0 && (
          <Button onClick={() => onKeepOriginals([...(cleaning.keptOriginals ?? []), ...ticked])}>
            <RotateCcw />
            <span>Undo {plural(ticked.length, 'repair')} and run again</span>
          </Button>
        )}
      </div>
    </section>
  );
}
