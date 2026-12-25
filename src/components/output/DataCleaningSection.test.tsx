// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { DataCleaningSection } from './DataCleaningSection';
import type { DataCleaning } from '../../types';

let blocked: string | null = null;
vi.mock('../../hooks/useModels', () => ({ useCleaningBlocked: () => blocked }));

afterEach(() => {
  cleanup();
  blocked = null;
});

const cleaning: DataCleaning = {
  keptOriginals: ['old'],
  review: {
    provider: 'models',
    model: 'Qwen',
    connected: true,
    tables: 1,
    asked: 1,
    log: [{ table: 'orders', steps: [{ tool: 'replace_value', text: 'Set Paris', ok: false }] }],
    error: null,
  },
  tables: [
    {
      table: 'orders',
      cellsChanged: 1,
      rowsRemoved: 0,
      repairs: [{ id: 'a', kind: 'typo', column: 'city', from: 'Dhka', to: 'Dhaka', cells: 1, source: 'rule', reason: 'Misspelling' }],
      issues: [{ kind: 'outlier', column: 'quantity', message: '1 value is far off', cells: 1 }],
      ignoredDependencies: [{ determinant: ['price'], dependent: 'product', real: false, reason: 'By chance' }],
    },
  ],
};

describe('DataCleaningSection', () => {
  it('shows repairs, open issues, ignored coincidences and what the agent did', () => {
    render(<DataCleaningSection cleaning={cleaning} />);
    for (const text of [/Dhka/, /far off/, /price → product/, /Cleaned by Qwen/, /Refused by the engine/]) expect(screen.getByText(text)).toBeTruthy();
    expect(screen.queryByRole('checkbox')).toBeNull();
  });

  it('runs again with the originals of the ticked repairs, keeping earlier choices', () => {
    const undo = vi.fn();
    render(<DataCleaningSection cleaning={cleaning} onKeepOriginals={undo} />);
    fireEvent.click(screen.getByRole('checkbox'));
    fireEvent.click(screen.getByRole('button', { name: /Undo 1 repair/ }));
    expect(undo).toHaveBeenCalledWith(['old', 'a']);
  });

  it('is grayed out with the reason and a way to get a model when none was available', () => {
    const get = vi.fn();
    const review = { provider: 'models', model: null, connected: false, tables: 0, asked: 1, error: 'no language model is downloaded' };
    const { container } = render(<DataCleaningSection cleaning={{ tables: [], review }} onGetModel={get} />);
    expect(container.querySelector('[data-disabled]')?.textContent).toMatch(/Not done: no language model is downloaded/);
    fireEvent.click(screen.getByRole('button', { name: 'Get a model' }));
    expect(get).toHaveBeenCalled();
  });

  it('shows nothing when there was nothing to clean', () => {
    expect(render(<DataCleaningSection cleaning={null} />).container.innerHTML).toBe('');
    blocked = 'no language model is downloaded';
    expect(render(<DataCleaningSection cleaning={null} />).container.textContent).toMatch(/Not done/);
  });
});
