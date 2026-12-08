import { screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { ExportDialog, exportUrl } from '../src/features/transfer/ExportDialog';
import { mockApi, renderWithProviders } from './render';

const db = (id: number, name: string) => ({ id, name, description: null, createdAt: '2026-10-08T00:00:00.000Z', schemas: [] });
const TREE = [db(1, 'A'), db(2, 'B'), db(3, 'C')];

describe('ExportDialog', () => {
  it('exportUrl 은 ids 를 쉼표로 잇는다', () => {
    expect(exportUrl([1, 3])).toBe('/api/databases/export?ids=1,3');
  });

  it('이어진 미선택 Database 안내 → 함께 내보내기 → 링크 갱신, 모두 해제하면 비활성', async () => {
    mockApi({ '/api/tree': TREE, '/api/databases/links': [[1, 3]] });
    renderWithProviders(<ExportDialog initialIds={[1]} onClose={() => undefined} />);
    const user = userEvent.setup();
    expect(screen.getByRole('dialog', { name: 'Database 내보내기' })).toBeInTheDocument();
    expect(await screen.findByText(/와 매핑이 있습니다/)).toHaveTextContent('C 와 매핑이 있습니다');
    expect(screen.getByRole('link', { name: '내보내기 (1개)' })).toHaveAttribute('href', '/api/databases/export?ids=1');
    await user.click(screen.getByRole('button', { name: '함께 내보내기' }));
    const link = screen.getByRole('link', { name: '내보내기 (2개)' });
    expect(link).toHaveAttribute('href', '/api/databases/export?ids=1,3');
    expect(screen.queryByText(/와 매핑이 있습니다/)).not.toBeInTheDocument();
    await user.click(screen.getByRole('checkbox', { name: 'A' }));
    await user.click(screen.getByRole('checkbox', { name: 'C' }));
    const off = screen.getByText('내보내기 (0개)');
    expect(off).toHaveAttribute('aria-disabled', 'true');
    expect(off).not.toHaveAttribute('href');
  });
});
