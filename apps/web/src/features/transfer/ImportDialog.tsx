import { useRef, useState } from 'react';
import { ApiError } from '../../api/client';
import { useImportDatabases, useImportPreview } from '../../api/hooks';
import type { DatabaseImportReport, ImportChoice, ImportReport } from '../../api/types';
import { Icon } from '../../components/Icon';
import { trapTab, useBackdropClose, useDialogFocus } from '../../hooks/useDialog';
import u from '../upload/UploadDialog.module.css';
import s from './transfer.module.css';

type Choices = Record<string, ImportChoice>;

const addedCount = (d: DatabaseImportReport) => d.schemas.reduce((n, sc) => n + sc.addedVersions.length, 0);

const schemaLine = (sc: DatabaseImportReport['schemas'][number]): string => {
  switch (sc.status) {
    case 'appended': return `${sc.schemaName}: ${sc.addedVersions.map((v) => `v${v}`).join(', ')} 추가`;
    case 'up-to-date': return `${sc.schemaName}: 최신`;
    case 'rejected': return `${sc.schemaName}: 거부`; // 사유는 Database 경고에 나온다
    default: return `${sc.schemaName}: 새 Schema`;
  }
};

// Database 하나의 요약 줄들. 이어 붙이기는 Schema 마다 한 줄, 나머지는 한 줄
// 보고서의 mode 로만 그린다 — 선택과 어긋난 옛 보고서에서 지워질 개수를 지어내지 않는다
function summaryLines(d: DatabaseImportReport, chosenName: string): string[] {
  if (d.targetName === null) return [`새 Database \`${chosenName}\` (Schema ${d.schemas.length}개, 버전 ${addedCount(d)}개)`];
  if (d.mode === 'overwrite') return d.removed ? [`Schema ${d.removed.schemas}개 · 버전 ${d.removed.versions}개가 지워집니다`] : [];
  return d.schemas.map(schemaLine);
}

// 파일의 Database 를 미리보기로 확인한 뒤 가져온다 (admin·dba 만 연다. 서버도 다시 확인한다)
export function ImportDialog({ onClose }: { onClose: () => void }) {
  const preview = useImportPreview();
  const apply = useImportDatabases();
  const [file, setFile] = useState<File>();
  const [choices, setChoices] = useState<Choices>({});
  const [confirms, setConfirms] = useState<Record<string, string>>({}); // 확인용 이름은 적용 요청에만 싣는다
  const [report, setReport] = useState<ImportReport>();
  const [result, setResult] = useState<ImportReport>();
  const [error, setError] = useState<ApiError>();
  const [isFromApply, setIsFromApply] = useState(false); // 적용 409 가 돌려준 보고서인가
  const seq = useRef(0); // 늦게 도착한 옛 미리보기 응답을 버린다
  const dialogRef = useRef<HTMLDivElement>(null);
  useDialogFocus(dialogRef, onClose);
  const backdrop = useBackdropClose(onClose);

  const runPreview = (f: File, next: Choices) => {
    const id = ++seq.current;
    setError(undefined);
    setIsFromApply(false);
    preview.mutateAsync({ file: f, choices: next }).then(
      (r) => { if (id === seq.current) setReport(r); },
      (e: ApiError) => { if (id === seq.current) setError(e); },
    );
  };
  const choose = (next: Choices) => {
    setChoices(next);
    if (file) runPreview(file, next);
  };
  const onFile = (f: File | undefined) => {
    if (!f) return;
    setFile(f);
    setChoices({});
    setConfirms({});
    setReport(undefined);
    setResult(undefined);
    runPreview(f, {});
  };
  const onConfirm = (uid: string, value: string) => {
    setConfirms({ ...confirms, [uid]: value });
    if (isFromApply && file) runPreview(file, choices); // 409 로 거부된 표시를 걷어 낸다
  };
  const onApply = () => {
    if (!file || !report) return;
    const sent = Object.fromEntries(report.databases.flatMap((d) => {
      const mode = choices[d.uid]?.mode ?? d.mode;
      const choice = { ...choices[d.uid], mode, ...(mode === 'overwrite' ? { confirmName: confirms[d.uid] ?? '' } : {}) };
      return Object.keys(choices).includes(d.uid) || mode === 'overwrite' ? [[d.uid, choice]] : [];
    }));
    setError(undefined);
    apply.mutateAsync({ file, choices: sent }).then(setResult, (e: ApiError) => {
      setError(e);
      const details = e.details as Partial<ImportReport> | undefined;
      if (Array.isArray(details?.databases)) { setReport(details as ImportReport); setIsFromApply(true); }
    });
  };

  const modeOf = (d: DatabaseImportReport) => choices[d.uid]?.mode ?? d.mode;
  const nameOf = (d: DatabaseImportReport) => choices[d.uid]?.name ?? d.name;
  const dbs = report?.databases ?? [];
  const isBusy = preview.isPending || apply.isPending;
  // 미리보기가 실패했거나 보고서 mode 가 선택과 다르면(재미리보기 전) 적용하지 않는다
  const canApply = !!report && !isBusy && !error
    && dbs.every((d) => d.mode === modeOf(d) && d.status !== 'rejected' && d.status !== 'needs-name' && (modeOf(d) !== 'overwrite' || confirms[d.uid] === d.targetName))
    && (dbs.some((d) => d.status === 'ok') || report.addedRefs > 0);

  const renderDatabase = (d: DatabaseImportReport) => {
    const mode = modeOf(d);
    const hasName = d.status === 'needs-name' || choices[d.uid]?.name !== undefined;
    return (
      <fieldset key={d.uid} role="group" aria-label={d.name} className={s.group}>
        <legend>{d.name}</legend>
        {d.targetName !== null && (
          <div className={s.radios}>
            <label className={s.item}>
              <input type="radio" name={`mode-${d.uid}`} checked={mode === 'append'} onChange={() => choose({ ...choices, [d.uid]: { mode: 'append' } })} />이어 붙이기
            </label>
            <label className={s.item}>
              <input type="radio" name={`mode-${d.uid}`} checked={mode === 'overwrite'} onChange={() => choose({ ...choices, [d.uid]: { mode: 'overwrite' } })} />덮어쓰기
            </label>
          </div>
        )}
        {d.status === 'rejected' && <p role="alert" className={u.warn}>{d.reason}</p>}
        {d.status === 'needs-name' && d.reason && <p className={u.warn}>{d.reason}</p>}
        {hasName && (
          <label className={s.field}>새 이름
            <input key={choices[d.uid]?.name ?? ''} defaultValue={choices[d.uid]?.name ?? ''}
              onBlur={(e) => {
                const name = e.target.value.trim();
                if (name && name !== choices[d.uid]?.name) choose({ ...choices, [d.uid]: { mode: d.mode, name } });
              }} />
          </label>
        )}
        {d.mode === mode && <ul className={s.lines}>{summaryLines(d, nameOf(d)).map((line) => <li key={line}>{line}</li>)}</ul>}
        {mode === 'overwrite' && (
          <>
            <label className={s.field}>확인할 이름
              <input value={confirms[d.uid] ?? ''} onChange={(e) => onConfirm(d.uid, e.target.value)} />
            </label>
            <span className={s.hint}>`{d.targetName}` 을(를) 입력하세요</span>
          </>
        )}
      </fieldset>
    );
  };

  const list = (title: string, items: string[]) => items.length > 0 && (
    <section><h3>{title}</h3><ul className={s.lines}>{items.map((x) => <li key={x}>{x}</li>)}</ul></section>
  );

  return (
    <div className={u.backdrop} role="presentation" {...backdrop}>
      <div ref={dialogRef} className={u.dialog} role="dialog" aria-modal="true" aria-labelledby="import-title" onClick={(e) => e.stopPropagation()} onKeyDown={trapTab}>
        <header className={u.head}>
          <h2 id="import-title">Database 가져오기</h2>
          <button type="button" className={u.iconBtn} aria-label="닫기" onClick={onClose}><Icon name="x" /></button>
        </header>
        {result ? (
          <>
            <p>가져왔습니다</p>
            <ul className={s.lines}>
              {result.databases.map((d) => (
                <li key={d.uid}>{d.targetName ?? nameOf(d)}: {summaryLines(d, nameOf(d)).join(' / ')}</li>
              ))}
            </ul>
            {list('경고', result.warnings)}
          </>
        ) : (
          <>
            <label className={s.field}>파일 선택
              <input type="file" accept=".tdm" onChange={(e) => onFile(e.target.files?.[0])} />
            </label>
            {dbs.map(renderDatabase)}
            {report && list('빠지는 매핑', report.dropped)}
            {report && list('경고', report.warnings)}
            {error && <p role="alert" className={u.warn}>{error.message}</p>}
          </>
        )}
        <footer className={u.foot}>
          {result
            ? <button type="button" className={u.btn} onClick={onClose}>닫기</button>
            : <button type="button" className={u.btn} disabled={!canApply} onClick={onApply}>가져오기</button>}
        </footer>
      </div>
    </div>
  );
}
