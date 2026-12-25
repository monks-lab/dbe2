import { useEffect, useState } from 'react';
import { Loader2 } from 'lucide-react';
import { Button } from '@/components/ui/button';
import type { ProcessingState } from '../../services/api/databaseService';

function clock(seconds: number): string {
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')}`;
}

/** What a run is doing, for how long, and a way to stop it. A language model can take minutes, so silence looks broken. */
export function RunStatus({ progress, onStop }: { progress: ProcessingState | null; onStop: () => void }) {
  const [seconds, setSeconds] = useState(0);
  useEffect(() => {
    const start = Date.now();
    const timer = setInterval(() => setSeconds(Math.floor((Date.now() - start) / 1000)), 1000);
    return () => clearInterval(timer);
  }, []);
  const percent = Math.round(Math.min(100, Math.max(0, progress?.progress ?? 0)));
  const message = progress?.message || 'Starting…';
  return (
    <div className="absolute bottom-4 left-1/2 z-20 w-[min(560px,calc(100%-2rem))] -translate-x-1/2 overflow-hidden rounded-xl border border-gray-200 bg-white shadow-lg">
      <div className="flex items-center gap-3 px-3 py-2">
        <Loader2 className="size-4 shrink-0 animate-spin text-teal-700" aria-hidden />
        <p role="status" className="min-w-0 flex-1 text-sm text-gray-900 [overflow-wrap:anywhere]">{message}</p>
        <span className="shrink-0 text-sm tabular-nums text-gray-600" aria-label={`Running for ${seconds} seconds`} role="timer">{clock(seconds)}</span>
        <Button size="sm" variant="secondary" onClick={onStop}>Stop</Button>
      </div>
      <div role="progressbar" aria-label="Pipeline progress" aria-valuemin={0} aria-valuemax={100} aria-valuenow={percent} className="h-1 bg-gray-200">
        <div className="h-full bg-teal-600 transition-[width] duration-300" style={{ width: `${percent}%` }} />
      </div>
    </div>
  );
}
