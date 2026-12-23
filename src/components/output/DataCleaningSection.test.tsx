// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { DataCleaningSection } from './DataCleaningSection';
import type { DataCleaning } from '../../types';

afterEach(cleanup);

const cleaning: DataCleaning = {
  keptOriginals: ['old'],
  review: { provider: 'local', model: null, connected: false, tables: 0, asked: 1, error: 'no server' },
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
  it('shows repairs, open issues, ignored coincidences and why the AI review did not run', () => {
    render(<DataCleaningSection cleaning={cleaning} />);
    for (const text of [/Dhka/, /far off/, /price → product/, /no local model server/]) expect(screen.getByText(text)).toBeTruthy();
    expect(screen.queryByRole('checkbox')).toBeNull();
  });

  it('runs again with the originals of the ticked repairs, keeping earlier choices', () => {
    const undo = vi.fn();
    render(<DataCleaningSection cleaning={cleaning} onKeepOriginals={undo} />);
    fireEvent.click(screen.getByRole('checkbox'));
    fireEvent.click(screen.getByRole('button', { name: /Undo 1 repair/ }));
    expect(undo).toHaveBeenCalledWith(['old', 'a']);
  });

  it('shows nothing when there was nothing to clean', () => {
    expect(render(<DataCleaningSection cleaning={null} />).container.innerHTML).toBe('');
  });
});
