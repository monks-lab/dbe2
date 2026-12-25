// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { RunStatus } from './RunStatus';

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe('RunStatus', () => {
  it('says what the run is doing and for how long, and stops it', () => {
    vi.useFakeTimers();
    const onStop = vi.fn();
    render(<RunStatus progress={{ phase: 'PREP', operation: 'data-cleaner', progress: 12.4, message: 'orders: the agent is looking at the table…' }} onStop={onStop} />);
    expect(screen.getByRole('status').textContent).toBe('orders: the agent is looking at the table…');
    expect(screen.getByRole('progressbar').getAttribute('aria-valuenow')).toBe('12');
    act(() => void vi.advanceTimersByTime(65_000));
    expect(screen.getByRole('timer').textContent).toBe('1:05');
    fireEvent.click(screen.getByRole('button', { name: 'Stop' }));
    expect(onStop).toHaveBeenCalledOnce();
  });

  it('shows something before the first message', () => {
    render(<RunStatus progress={null} onStop={() => {}} />);
    expect(screen.getByRole('status').textContent).toBe('Starting…');
  });
});
