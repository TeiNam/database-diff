import { useRef, useState } from 'react';
import { useDatabaseLinks, useTree } from '../../api/hooks';
import { Icon } from '../../components/Icon';
import { trapTab, useBackdropClose, useDialogFocus } from '../../hooks/useDialog';
import u from '../upload/UploadDialog.module.css';
import s from './transfer.module.css';

export const exportUrl = (ids: readonly number[]): string => `/api/databases/export?ids=${ids.join(',')}`;

// 선택한 Database 를 .tdm 파일로 내려받는다 (admin·dba 만 연다. 서버도 다시 확인한다)
export function ExportDialog({ initialIds, onClose }: { initialIds: number[]; onClose: () => void }) {
  const tree = useTree();
  const links = useDatabaseLinks();
  const [picked, setPicked] = useState<ReadonlySet<number>>(() => new Set(initialIds));
  const dialogRef = useRef<HTMLDivElement>(null);
  useDialogFocus(dialogRef, onClose);
  const backdrop = useBackdropClose(onClose);

  const list = tree.data ?? [];
  const nameOf = (id: number) => list.find((d) => d.id === id)?.name;
  const toggle = (id: number) => setPicked((prev) => {
    const next = new Set(prev);
    if (!next.delete(id)) next.add(id);
    return next;
  });
  // 체크된 쪽과 매핑으로 이어졌지만 체크되지 않은 Database
  const missing = [...new Set((links.data ?? []).flatMap(([a, b]) => (picked.has(a) && !picked.has(b) ? [b] : picked.has(b) && !picked.has(a) ? [a] : [])))]
    .filter((id) => nameOf(id) !== undefined);
  // 트리 순서로 정렬한 선택 id (트리에 없는 id 는 제외)
  const ids = list.filter((d) => picked.has(d.id)).map((d) => d.id);
  const label = `내보내기 (${ids.length}개)`;

  return (
    <div className={u.backdrop} role="presentation" {...backdrop}>
      <div ref={dialogRef} className={u.dialog} role="dialog" aria-modal="true" aria-labelledby="export-title" onClick={(e) => e.stopPropagation()} onKeyDown={trapTab}>
        <header className={u.head}>
          <h2 id="export-title">Database 내보내기</h2>
          <button type="button" className={u.iconBtn} aria-label="닫기" onClick={onClose}><Icon name="x" /></button>
        </header>
        {tree.error && <p role="alert" className={u.warn}>{tree.error.message}</p>}
        {links.error && <p role="alert" className={u.warn}>{links.error.message}</p>}
        <ul className={s.list} aria-label="Database 선택">
          {list.map((d) => (
            <li key={d.id}>
              <label className={s.item}>
                <input type="checkbox" checked={picked.has(d.id)} onChange={() => toggle(d.id)} />
                {d.name}
              </label>
            </li>
          ))}
        </ul>
        {missing.map((id) => (
          <p key={id} className={s.hint}>
            <span><code>{nameOf(id)}</code> 와 매핑이 있습니다</span>
            <button type="button" className={u.btn} onClick={() => toggle(id)}>함께 내보내기</button>
          </p>
        ))}
        <footer className={u.foot}>
          {ids.length === 0 && <span className={u.footHint}>내보낼 Database 를 1개 이상 고르세요</span>}
          <button type="button" className={u.btn} onClick={onClose}>닫기</button>
          {ids.length === 0
            ? <a className={s.link} aria-disabled="true">{label}</a>
            : <a className={s.link} href={exportUrl(ids)} download>{label}</a>}
        </footer>
      </div>
    </div>
  );
}
