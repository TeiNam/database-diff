import { useRef, useState } from 'react';
import { apiDownload } from '../../api/client';
import { useDatabaseLinks, useTree } from '../../api/hooks';
import { Icon } from '../../components/Icon';
import { trapTab, useBackdropClose, useDialogFocus } from '../../hooks/useDialog';
import { downloadBlob } from '../../lib/download';
import u from '../upload/UploadDialog.module.css';
import { MAX_PASSPHRASE_LENGTH, MIN_PASSPHRASE_LENGTH, PASSPHRASE_CHARSET_HINT, PASSPHRASE_NOTICE, PASSPHRASE_PATTERN } from './passphrase';
import s from './transfer.module.css';

// 암호 입력의 검증 안내. 비어 있으면 아직 건드리지 않은 것이라 안내하지 않는다
function passphraseHint(passphrase: string): string | null {
  if (passphrase === '') return null;
  if (!PASSPHRASE_PATTERN.test(passphrase)) return PASSPHRASE_CHARSET_HINT;
  return passphrase.length < MIN_PASSPHRASE_LENGTH ? `암호는 ${MIN_PASSPHRASE_LENGTH}자 이상이어야 합니다` : null;
}

// 선택한 Database 를 .tdm 파일로 내려받는다 (admin·dba 만 연다. 서버도 다시 확인한다)
export function ExportDialog({ initialIds, onClose }: { initialIds: number[]; onClose: () => void }) {
  const tree = useTree();
  const links = useDatabaseLinks();
  const [picked, setPicked] = useState<ReadonlySet<number>>(() => new Set(initialIds));
  const [passphrase, setPassphrase] = useState('');
  const [confirm, setConfirm] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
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
  const passHint = passphraseHint(passphrase);
  const confirmHint = confirm !== '' && confirm !== passphrase ? '암호가 서로 다릅니다' : null;
  const canExport = ids.length > 0 && passphrase !== '' && passHint === null && confirm === passphrase && !busy;

  // 암호는 이 컴포넌트 상태에만 둔다 (URL·저장소·쿼리 키에 넣지 않는다)
  const onExport = async () => {
    setError(null);
    setBusy(true);
    try {
      const { blob, filename } = await apiDownload('/databases/export', { ids, passphrase });
      downloadBlob(filename, blob);
      onClose();
    } catch (e) {
      setError(e instanceof Error ? e.message : '내보내지 못했습니다');
      setBusy(false);
    }
  };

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
        <div className={s.group}>
          <label className={s.field}>
            암호
            <input type="password" autoComplete="new-password" maxLength={MAX_PASSPHRASE_LENGTH} value={passphrase} aria-describedby={passHint ? 'export-pass-hint export-pass-notice' : 'export-pass-notice'} onChange={(e) => setPassphrase(e.target.value)} />
          </label>
          {passHint && <p id="export-pass-hint" className={u.warn}>{passHint}</p>}
          <label className={s.field}>
            암호 확인
            <input type="password" autoComplete="new-password" maxLength={MAX_PASSPHRASE_LENGTH} value={confirm} aria-describedby={confirmHint ? 'export-confirm-hint' : undefined} onChange={(e) => setConfirm(e.target.value)} />
          </label>
          {confirmHint && <p id="export-confirm-hint" className={u.warn}>{confirmHint}</p>}
          <p id="export-pass-notice" className={s.hint}>{PASSPHRASE_NOTICE}</p>
        </div>
        {error && <p role="alert" className={u.warn}>{error}</p>}
        <footer className={u.foot}>
          {ids.length === 0 && <span className={u.footHint}>내보낼 Database 를 1개 이상 고르세요</span>}
          <button type="button" className={u.btn} onClick={onClose}>닫기</button>
          <button type="button" className={u.btn} disabled={!canExport} onClick={onExport}>{label}</button>
        </footer>
      </div>
    </div>
  );
}
