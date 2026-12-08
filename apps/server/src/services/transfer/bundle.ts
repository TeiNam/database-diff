// 받은 .tdm 파일을 연다. 파일은 신뢰할 수 없는 입력이므로 열 때 형식·버전·일관성·ref 를 모두 검증한다
import { existsSync } from 'node:fs';
import { DatabaseSync } from 'node:sqlite';
import { all, latestMigrationVersion, migrate, one, type Db } from '../../db/connection';
import { AppError } from '../../errors';
import { MappingRefSchema, TRANSFER_APP_ID, TRANSFER_FORMAT, type MappingRef } from './format';

export interface Bundle { db: Db; refs: MappingRef[] }

const NOT_TDM = '내보내기 파일(.tdm)이 아닙니다';
const bad = (message: string) => new AppError(400, message);

// 호출자가 bundle.db.close() 한다. 실패하면 여기서 닫고 AppError(400) 를 던진다
export function openBundle(path: string): Bundle {
  // DatabaseSync 는 없는 경로를 새 파일로 만들어 버리므로 먼저 확인한다
  if (!existsSync(path)) throw bad(NOT_TDM);
  let db: Db | undefined;
  try {
    db = new DatabaseSync(path);
    return { db, refs: verify(db) };
  } catch (e) {
    db?.close();
    throw e instanceof AppError ? e : bad(`${NOT_TDM} (${e instanceof Error ? e.message : String(e)})`);
  }
}

function verify(db: Db): MappingRef[] {
  // 파일 안의 뷰·트리거·생성 열이 실행되지 않게 하고, 지원하면 스키마 손상 쓰기도 막는다
  db.exec('PRAGMA trusted_schema = OFF');
  // Node 에 따라 없을 수 있다 (feature-detect)
  (db as { enableDefensive?: (on: boolean) => void }).enableDefensive?.(true);

  if (one<{ application_id: number }>(db, 'PRAGMA application_id')?.application_id !== TRANSFER_APP_ID) throw bad(NOT_TDM);
  if (one<{ integrity_check: string }>(db, 'PRAGMA integrity_check')?.integrity_check !== 'ok') throw bad('내보내기 파일이 손상되었습니다');

  const version = one<{ user_version: number }>(db, 'PRAGMA user_version')?.user_version ?? 0;
  if (version > latestMigrationVersion()) throw bad('이 파일은 더 새 버전의 앱에서 내보냈습니다 — 앱을 새 버전으로 올리세요');

  db.exec('PRAGMA foreign_keys = ON');
  migrate(db); // 옛 버전 파일은 앱 스키마로 올린다 (backfillEvidence 는 대상에 붙인 뒤 가져오기에서)
  const format = one<{ value: string }>(db, "SELECT value FROM transfer_meta WHERE key = 'format'")?.value;
  if (format !== String(TRANSFER_FORMAT)) throw bad(`지원하지 않는 내보내기 형식입니다 (${format ?? '없음'})`);

  if (one<{ n: number }>(db, 'SELECT count(*) AS n FROM databases')!.n === 0) throw bad('내보내기 파일에 Database 가 없습니다');
  if (all(db, 'PRAGMA foreign_key_check').length > 0) throw bad('내보내기 파일의 데이터 관계가 올바르지 않습니다');

  return all<{ payload: string }>(db, 'SELECT payload FROM transfer_refs ORDER BY id').map(({ payload }) => {
    try {
      return MappingRefSchema.parse(JSON.parse(payload));
    } catch {
      throw bad('내보내기 파일의 매핑 정보가 올바르지 않습니다');
    }
  });
}
