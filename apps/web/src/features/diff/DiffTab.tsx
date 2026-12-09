import { objectStatementsMany, routineNameKey } from '@tdm/core';
import { useEffect, useMemo } from 'react';
import { useFreshDiff, useVersion } from '../../api/hooks';
import type { AnyDiffResponse } from '../../api/types';
import { useSchemaContext } from '../../hooks/useSchemaContext';
import { changedEntries, objectAnchor, objectEntry, pickStatements } from '../../lib/object-diff';
import { isPgResponse } from '../../lib/pg-object-diff';
import { ObjectCard } from './ObjectCard';
import s from './ObjectCard.module.css';

// 이력 객체 키: 루틴은 이름 대소문자를 구분하지 않는다 (서버 객체는 처음 표기, diff 는 TARGET 표기 — Tax→TAX)
const historyKey = (kind: string, name: string, isPg: boolean) => `${kind}:${!isPg && (kind === 'function' || kind === 'procedure') ? routineNameKey(name) : name}`;

// ponytail: 가상 스크롤 대신 51번째 카드부터 본문을 접어 렌더링 비용을 줄인다. 수천 개 객체가 흔해지면 가상화로 바꾼다
const EAGER_CARDS = 50;
// 변경 없는 객체 카드에는 복사할 문장이 없다 (objectStatements([], …) 와 같다)
const NO_STATEMENTS = { statements: [], dependencies: [] };

function Segmented<T extends string>({ label, value, options, onChange }: { label: string; value: T; options: [T, string][]; onChange: (v: T) => void }) {
  return (
    <div className={s.seg} role="radiogroup" aria-label={label}>
      {options.map(([v, text]) => (
        <button key={v} type="button" role="radio" aria-checked={value === v} className={value === v ? s.on : undefined} onClick={() => onChange(v)}>{text}</button>
      ))}
    </div>
  );
}

export function DiffTab({ data }: { data: AnyDiffResponse }) {
  const ctx = useSchemaContext();
  const version = useVersion(data.target.id);
  const refresh = useFreshDiff(data.base.id, data.target.id);
  const entries = useMemo(() => changedEntries(data), [data]);
  // 카드마다 복사할 문장 묶음: 문장 배열을 WASM 경계로 한 번만 넘긴다 (카드마다 부르면 카드 × 문장 — 1,000 카드 첫 마운트 1.4 초)
  const bundles = useMemo(() => (isPgResponse(data)
    ? entries.map((e) => pickStatements(data.statements, e))
    : objectStatementsMany(data.statements, entries.map(({ kind, name }) => ({ kind, name })))), [data, entries]);
  const isPg = isPgResponse(data);
  const resetKey = `${data.base.id}:${data.target.id}`;
  const selected = ctx.obj ? objectEntry(ctx.objKind, ctx.obj, data.baseModel, data.targetModel, data.diff) : undefined;
  const objectIds = new Map((version.data?.objects ?? []).map((o) => [historyKey(o.kind, o.name, isPg), o.objectId]));
  const historyHref = (kind: string, name: string) => {
    const id = objectIds.get(historyKey(kind, name, isPg));
    return id ? `/objects/${id}` : undefined;
  };

  useEffect(() => {
    if (ctx.obj) document.getElementById(objectAnchor(ctx.objKind, ctx.obj))?.scrollIntoView?.({ block: 'start' });
  }, [ctx.obj, ctx.objKind]);

  return (
    <section aria-label="객체 diff">
      <div className={s.toolbar}>
        <Segmented label="보기 방식" value={ctx.mode} options={[['sql', 'SQL'], ['grid', '표']]} onChange={(mode) => ctx.set({ mode: mode === 'sql' ? undefined : mode })} />
        {ctx.mode === 'sql' && <Segmented label="레이아웃" value={ctx.layout} options={[['split', 'Split'], ['unified', 'Unified']]} onChange={(layout) => ctx.set({ layout: layout === 'split' ? undefined : layout })} />}
        <span className={s.hint}>변경 객체 {entries.length}개</span>
      </div>
      {selected?.op === 'same' && (
        <ObjectCard key={selected.key} entry={selected} resetKey={resetKey} selected mode={ctx.mode} layout={ctx.layout} defaultOpen own={NO_STATEMENTS} refresh={refresh} historyHref={historyHref(selected.kind, selected.name)} />
      )}
      {entries.length === 0 && <p className={s.empty}>두 버전 사이에 변경 사항이 없습니다</p>}
      {entries.map((entry, i) => (
        <ObjectCard key={entry.key} entry={entry} mode={ctx.mode} layout={ctx.layout} defaultOpen={i < EAGER_CARDS} selected={ctx.obj === entry.name && ctx.objKind === entry.kind} resetKey={resetKey}
          own={bundles[i]} refresh={refresh} historyHref={historyHref(entry.kind, entry.name)} />
      ))}
    </section>
  );
}
