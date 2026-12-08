// 고른 Database 들의 전체 이력을 .tdm 파일 하나로 내보낸다
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { backupDb } from '../../cli/backup';
import { run, tx, type Db } from '../../db/connection';
import { AppError } from '../../errors';
import { getDatabase, type DatabaseRow } from '../../repos/catalog';
import { REF_TABLES, TRANSFER_APP_ID, TRANSFER_FORMAT, type MappingRef } from './format';
import { collectMappingRefs } from './refs';

const pad = (n: number) => String(n).padStart(2, '0');
// 서버 로컬 시각 YYYYMMDD-HHmm
const stamp = (d: Date) => `${d.getFullYear()}${pad(d.getMonth() + 1)}${pad(d.getDate())}-${pad(d.getHours())}${pad(d.getMinutes())}`;

function filenameOf(databases: readonly DatabaseRow[], now: Date): string {
  const head = databases.length === 1 ? databases[0].name : `tdm-${databases.length}db`;
  return `${head}-${stamp(now)}.tdm`;
}

// 사본에서 매핑 표(논리 키 ref 로 옮긴다)·고르지 않은 Database·세션·업로더가 아닌 계정을 지우고 파일 전용 표를 채운다
function pruneCopy(path: string, ids: readonly number[], refs: readonly MappingRef[], now: Date): void {
  const copy = new DatabaseSync(path);
  try {
    copy.exec('PRAGMA foreign_keys = ON');
    tx(copy, () => {
      for (const table of REF_TABLES) copy.exec(`DELETE FROM ${table}`);
      run(copy, 'DELETE FROM databases WHERE id NOT IN (SELECT value FROM json_each(?))', JSON.stringify(ids));
      copy.exec('DELETE FROM sessions');
      copy.exec('DELETE FROM users WHERE id NOT IN (SELECT uploaded_by FROM schema_versions)');
      copy.exec("UPDATE users SET password_hash = '', role = 'viewer'");
      copy.exec(`CREATE TABLE transfer_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT;
                 CREATE TABLE transfer_refs (id INTEGER PRIMARY KEY, payload TEXT NOT NULL) STRICT;`);
      run(copy, 'INSERT INTO transfer_meta (key, value) VALUES (?, ?), (?, ?)', 'format', String(TRANSFER_FORMAT), 'exportedAt', now.toISOString());
      for (const ref of refs) run(copy, 'INSERT INTO transfer_refs (payload) VALUES (?)', JSON.stringify(ref));
    });
    copy.exec(`PRAGMA application_id = ${TRANSFER_APP_ID}`);
    // 지운 행(비밀번호 해시·세션·다른 Database)이 빈 페이지에 남지 않게 파일을 다시 쓴다
    copy.exec('VACUUM');
  } finally {
    copy.close();
  }
}

export function exportDatabases(db: Db, databaseIds: readonly number[], now = new Date()): { filename: string; data: Buffer } {
  const ids = [...new Set(databaseIds)];
  if (ids.length === 0) throw new AppError(400, '내보낼 Database 를 고르세요');
  const databases = ids.map((id) => getDatabase(db, id));
  const refs = collectMappingRefs(db, ids);
  const dir = mkdtempSync(join(tmpdir(), 'tdm-transfer-'));
  try {
    const path = join(dir, 'export.tdm');
    backupDb(db, path);
    pruneCopy(path, ids, refs, now);
    return { filename: filenameOf(databases, now), data: readFileSync(path) };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}
