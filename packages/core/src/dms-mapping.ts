// AWS DMS table-mapping JSON → 전환 매핑. 모든 object-locator 는 As-Is 이름 기준이고, 이름 비교는 대소문자를 무시한다
export const MAX_DMS_RULES = 20_000;

// conflict: 서로 다른 원본이 같은 목적지로 가는 rename (17회차 2 — DMS 에서도 데이터가 한 대상에 합쳐진다)
export type DmsWarningCode = 'unsupported' | 'duplicate' | 'invalid' | 'conflict';

export interface DmsWarning {
  ruleId: string;
  code: DmsWarningCode;
  message: string;
}

export interface DmsTableRename {
  ruleId: string;
  from: string; // As-Is 테이블 (locator 원문)
  to: string; // To-Be 테이블
}

export interface DmsColumnRename {
  ruleId: string;
  table: string; // As-Is 테이블
  from: string; // As-Is 컬럼
  to: string; // To-Be 컬럼
}

export interface DmsRemovedColumn {
  ruleId: string;
  table: string; // As-Is 테이블
  column: string; // As-Is 컬럼
}

export interface DmsMapping {
  fromSchema: string;
  toSchema?: string;
  selection: { include: string[]; exclude: string[] }; // table-name 패턴 (% 와일드카드)
  tables: DmsTableRename[];
  columns: DmsColumnRename[];
  removedColumns: DmsRemovedColumn[];
  ruleCount: number;
}

// 업로드 자체를 거부해야 하는 오류 (JSON 아님, rules 없음, 룰 수 초과)
export class DmsParseError extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'DmsParseError';
  }
}

interface Rule {
  id: string;
  type: string;
  target?: string;
  action: string;
  schema: string;
  table?: string;
  column?: string;
  value?: string;
}

const str = (v: unknown): string | undefined => (typeof v === 'string' ? v : undefined);
const isObject = (v: unknown): v is Record<string, unknown> => typeof v === 'object' && v !== null && !Array.isArray(v);
const lower = (v: string) => v.toLowerCase();
const hasWildcard = (v: string | undefined) => v !== undefined && v.includes('%');

export const MAX_PATTERN_LENGTH = 256;

// '%' 만 와일드카드로 본다 (DMS 와 같다). '_' 는 테이블명에 흔해서 글자 그대로 비교한다. 연속된 % 는 빈 세그먼트로 건너뛴다
// 정규식 없이 선형으로 비교한다 (사용자 패턴이라 역추적 폭주를 피한다). 세그먼트는 소문자로 한 번만 만든다
type Matcher = (name: string) => boolean;

function compileLike(pattern: string): Matcher {
  const parts = pattern.toLowerCase().split('%');
  const first = parts[0];
  const last = parts[parts.length - 1];
  const middle = parts.slice(1, -1).filter((p) => p !== '');
  if (parts.length === 1) return (name) => name.toLowerCase() === first;
  return (raw) => {
    const name = raw.toLowerCase();
    if (name.length < first.length + last.length || !name.startsWith(first) || !name.endsWith(last)) return false;
    let pos = first.length;
    const end = name.length - last.length;
    for (const seg of middle) {
      const at = name.indexOf(seg, pos);
      if (at < 0 || at + seg.length > end) return false;
      pos = at + seg.length;
    }
    return true;
  };
}

export const likeMatch = (pattern: string, name: string): boolean => compileLike(pattern)(name);

// 패턴을 한 번만 컴파일해 두는 판정 함수. selection 룰이 없으면 전부 대상, exclude 가 include 보다 우선
export function compileSelection(mapping: DmsMapping): (table: string) => boolean {
  const include = mapping.selection.include.map(compileLike);
  const exclude = mapping.selection.exclude.map(compileLike);
  return (table) => (include.length === 0 || include.some((m) => m(table))) && !exclude.some((m) => m(table));
}

export interface ParseDmsOptions {
  // As-Is 스키마 이름(BASE Schema). 지정하면 그 스키마(대소문자 무시)의 룰만 쓴다
  fromSchema?: string;
}

export function parseDmsMapping(text: string, opts: ParseDmsOptions = {}): { mapping: DmsMapping; warnings: DmsWarning[] } {
  const rules = readRules(text);
  const warnings: DmsWarning[] = [];
  // 길이 검사를 통과한 룰만 남긴다. 그래야 거대한 schema-name 이 fromSchema 로 뽑혀 매 룰 비교에 쓰이지 않는다
  const parsed = rules.map((raw, i) => toRule(raw, i, warnings)).filter((r): r is Rule => r !== undefined);
  const fromSchema = resolveFromSchema(parsed, opts.fromSchema);
  const builder = new MappingBuilder(fromSchema, warnings);
  for (const rule of parsed) {
    if (!likeMatch(rule.schema, fromSchema)) {
      warnings.push({ ruleId: rule.id, code: 'invalid', message: `다른 스키마(${clip(rule.schema)})의 룰은 반영하지 않습니다` });
      continue;
    }
    builder.add(rule);
  }
  return { mapping: builder.build(rules.length), warnings };
}

const nonWildcardSchemas = (rules: Rule[]) => rules.map((r) => r.schema).filter((s) => !hasWildcard(s));

// 지정 이름이 없으면 첫 non-wildcard schema-name(모두 와일드카드면 %).
// 지정 이름이 있으면 그 스키마에 맞는 룰의 표기를 쓰고, 맞는 룰이 없을 때 파일의 스키마가 하나뿐이면 그 스키마로 본다(Schema 이름을 바꿔 올리는 경우)
function resolveFromSchema(rules: Rule[], wanted: string | undefined): string {
  const named = nonWildcardSchemas(rules);
  if (wanted === undefined) return named[0] ?? '%';
  const exact = named.find((s) => lower(s) === lower(wanted));
  if (exact !== undefined) return exact;
  if (rules.some((r) => likeMatch(r.schema, wanted))) return wanted;
  const distinct = new Set(named.map(lower));
  if (distinct.size === 1) return named[0];
  throw new DmsParseError(`매핑에 '${clip(wanted)}' 스키마 룰이 없습니다`);
}

// 경고 메시지에 넣는 사용자 값은 이 길이로 자른다 (경고 응답이 커지지 않도록)
const MAX_SHOWN_LENGTH = 64;
const clip = (v: string) => (v.length > MAX_SHOWN_LENGTH ? `${v.slice(0, MAX_SHOWN_LENGTH)}…` : v);
const tooLong = (...v: Array<string | undefined>) => v.some((x) => x !== undefined && x.length > MAX_PATTERN_LENGTH);

// u 플래그에서 \p{Surrogate} 는 짝을 이룬 서로게이트(이모지 등)에는 맞지 않고 짝 없는 것에만 맞는다
const LONE_SURROGATE = /\p{Surrogate}/u;

// 판정 7: Rust core 의 JSON 파서(serde_json)처럼 짝 없는 서로게이트 이스케이프(키·문자열 값)를 받지 않는다. 던지면 readRules 가 JSON 형식 오류로 바꾼다
function rejectLoneSurrogate(key: string, value: unknown): unknown {
  if (LONE_SURROGATE.test(key) || (typeof value === 'string' && LONE_SURROGATE.test(value))) throw new SyntaxError('짝 없는 서로게이트');
  return value;
}

function readRules(text: string): unknown[] {
  let json: unknown;
  try {
    json = JSON.parse(text.replace(/^\uFEFF/, ''), rejectLoneSurrogate);
  } catch {
    throw new DmsParseError('JSON 형식이 아닙니다');
  }
  const rules = isObject(json) ? json.rules : undefined;
  if (!Array.isArray(rules)) throw new DmsParseError('rules 배열이 없습니다');
  if (rules.length > MAX_DMS_RULES) throw new DmsParseError(`룰은 최대 ${MAX_DMS_RULES.toLocaleString('en-US')}개까지 올릴 수 있습니다 (현재 ${rules.length.toLocaleString('en-US')}개)`);
  return rules;
}

function toRule(raw: unknown, index: number, warnings: DmsWarning[]): Rule | undefined {
  const r = isObject(raw) ? raw : {};
  const rawId = r['rule-id'];
  const id = typeof rawId === 'number' ? String(rawId) : str(rawId) ?? `#${index + 1}`;
  const locator = isObject(r['object-locator']) ? r['object-locator'] : undefined;
  const type = str(r['rule-type']);
  const action = str(r['rule-action']);
  const schema = str(locator?.['schema-name']);
  const ruleId = clip(id);
  if (!type || !action || !schema) {
    warnings.push({ ruleId, code: 'invalid', message: 'rule-type·rule-action·object-locator.schema-name 이 필요합니다' });
    return undefined;
  }
  const rule: Rule = {
    id, type, action, schema,
    target: str(r['rule-target']),
    table: str(locator?.['table-name']),
    column: str(locator?.['column-name']),
    value: str(r.value),
  };
  if (tooLong(rule.id, rule.type, rule.action, rule.target, rule.schema, rule.table, rule.column, rule.value)) {
    warnings.push({ ruleId, code: 'invalid', message: `이름·값은 ${MAX_PATTERN_LENGTH}자까지만 지원합니다` });
    return undefined;
  }
  return rule;
}

// AWS DMS 는 같은 객체에 룰이 여럿이면 rule-id 가 낮은 쪽을 적용한다 (숫자로 비교할 수 없으면 문자열 비교)
function takesPrecedence(a: string, b: string): boolean {
  const x = Number(a);
  const y = Number(b);
  return Number.isFinite(x) && Number.isFinite(y) ? x < y : a < b;
}

// 컬럼 대상 transformation (rename·remove-column). AWS DMS 는 같은 컬럼에 여러 transformation 이 있으면 action 과 상관없이
// rule-id 가 낮은 하나만 적용하므로 한 맵에서 겨룬다
type ColumnRule = { ruleId: string; rename: DmsColumnRename } | { ruleId: string; removed: DmsRemovedColumn };

class MappingBuilder {
  private readonly include: string[] = [];
  private readonly exclude: string[] = [];
  private readonly schema = new Map<string, { ruleId: string; value: string }>();
  private readonly tables = new Map<string, DmsTableRename>();
  private readonly columns = new Map<string, ColumnRule>();

  constructor(private readonly fromSchema: string, private readonly warnings: DmsWarning[]) {}

  add(rule: Rule): void {
    if (rule.type === 'selection') return this.addSelection(rule);
    if (rule.type !== 'transformation') return this.unsupported(rule, `rule-type '${rule.type}'`);
    const kind = `${rule.target ?? ''}/${rule.action}`;
    if (kind === 'schema/rename') return this.addSchemaRename(rule);
    if (kind === 'table/rename') return this.addTableRename(rule);
    if (kind === 'column/rename') return this.addColumnRename(rule);
    if (kind === 'column/remove-column') return this.addRemovedColumn(rule);
    this.unsupported(rule, `${rule.target ?? '(target 없음)'} / ${rule.action}`);
  }

  build(ruleCount: number): DmsMapping {
    const columns = [...this.columns.values()].flatMap((c) => ('rename' in c ? [c.rename] : []));
    this.conflicts([...this.tables.values()], (r) => lower(r.to), (r) => r.from);
    this.conflicts(columns, (r) => `${lower(r.table)}.${lower(r.to)}`, (r) => `${r.table}.${r.from}`);
    return {
      fromSchema: this.fromSchema,
      ...(this.schema.has('') ? { toSchema: this.schema.get('')!.value } : {}),
      selection: { include: [...this.include], exclude: [...this.exclude] },
      tables: [...this.tables.values()],
      columns,
      removedColumns: [...this.columns.values()].flatMap((c) => ('removed' in c ? [c.removed] : [])),
      ruleCount,
    };
  }

  private addSelection(rule: Rule): void {
    const pattern = rule.table ?? '%';
    if (rule.action === 'include') this.include.push(pattern);
    else if (rule.action === 'exclude') this.exclude.push(pattern);
    else this.unsupported(rule, `selection / ${rule.action}`);
  }

  private addSchemaRename(rule: Rule): void {
    if (!rule.value) return this.invalid(rule, 'value(새 이름)가 없습니다');
    this.keep(this.schema, '', { ruleId: rule.id, value: rule.value });
  }

  private addTableRename(rule: Rule): void {
    if (!rule.table || hasWildcard(rule.table)) return this.wildcard(rule);
    if (!rule.value) return this.invalid(rule, 'value(새 이름)가 없습니다');
    this.keep(this.tables, lower(rule.table), { ruleId: rule.id, from: rule.table, to: rule.value });
  }

  private addColumnRename(rule: Rule): void {
    if (!rule.table || !rule.column || hasWildcard(rule.table) || hasWildcard(rule.column)) return this.wildcard(rule);
    if (!rule.value) return this.invalid(rule, 'value(새 이름)가 없습니다');
    const key = `${lower(rule.table)}.${lower(rule.column)}`;
    this.keep(this.columns, key, { ruleId: rule.id, rename: { ruleId: rule.id, table: rule.table, from: rule.column, to: rule.value } });
  }

  private addRemovedColumn(rule: Rule): void {
    if (!rule.table || !rule.column || hasWildcard(rule.table) || hasWildcard(rule.column)) return this.wildcard(rule);
    const key = `${lower(rule.table)}.${lower(rule.column)}`;
    this.keep(this.columns, key, { ruleId: rule.id, removed: { ruleId: rule.id, table: rule.table, column: rule.column } });
  }

  // 같은 대상의 룰이 또 나오면 rule-id 가 낮은 쪽을 남기고, 진 쪽을 경고로 남긴다
  private keep<T extends { ruleId: string }>(map: Map<string, T>, key: string, next: T): void {
    const prev = map.get(key);
    if (!prev) {
      map.set(key, next);
      return;
    }
    const [winner, loser] = takesPrecedence(next.ruleId, prev.ruleId) ? [next, prev] : [prev, next];
    map.set(key, winner);
    this.warnings.push({ ruleId: loser.ruleId, code: 'duplicate', message: `같은 대상의 룰이 겹쳐 rule-id 가 낮은 rule ${winner.ruleId} 만 적용합니다` });
  }

  // 서로 다른 원본이 같은 목적지(대소문자 무시)로 가는 rename 은 rule-id 로 하나를 고를 수 없다 — DMS 는 두 원본을 모두 그 대상으로
  // 옮겨 데이터가 합쳐진다. 룰마다 경고를 남기고(전환 표 '충돌'), diff 는 어느 것도 적용하지 않고 관련 문장을 수동 확인으로 돌린다
  private conflicts<T extends { ruleId: string; to: string }>(renames: T[], targetKey: (r: T) => string, source: (r: T) => string): void {
    const byTarget = new Map<string, T[]>();
    for (const r of renames) byTarget.set(targetKey(r), [...(byTarget.get(targetKey(r)) ?? []), r]);
    for (const group of byTarget.values()) {
      if (group.length < 2) continue;
      const sources = group.map((r) => clip(source(r))).join(', ');
      for (const r of group) {
        this.warnings.push({ ruleId: r.ruleId, code: 'conflict', message: `서로 다른 원본(${sources})이 같은 이름(${clip(r.to)})으로 갑니다 — 두 원본의 데이터가 한 대상에 합쳐지므로 관련 문장을 수동 확인으로 돌립니다` });
      }
    }
  }

  private unsupported(rule: Rule, what: string): void {
    this.warnings.push({ ruleId: rule.id, code: 'unsupported', message: `${what} 룰은 반영하지 않습니다` });
  }

  private wildcard(rule: Rule): void {
    this.warnings.push({ ruleId: rule.id, code: 'unsupported', message: 'transformation 의 와일드카드(%)나 빈 이름은 반영하지 않습니다' });
  }

  private invalid(rule: Rule, message: string): void {
    this.warnings.push({ ruleId: rule.id, code: 'invalid', message });
  }
}
