import { describe, expect, it } from 'vitest';
import { all, openDb, run } from '../src/db/connection';
import { migrate } from '../src/db/connection';
import { createDatabase, ensureDatabase } from '../src/repos/catalog';
import { DatabaseSync } from 'node:sqlite';

const UID = /^[0-9a-f]{32}$/;
const uids = (db: ReturnType<typeof openDb>) => all<{ uid: string }>(db, 'SELECT uid FROM databases ORDER BY id').map((r) => r.uid);

describe('Database uid', () => {
  it('마이그레이션 010 이 기존 Database 에 서로 다른 uid 를 채운다', () => {
    const db = new DatabaseSync(':memory:');
    migrate(db, 9);
    run(db, "INSERT INTO databases (name, created_at) VALUES ('a', 'x'), ('b', 'x')");
    migrate(db);
    const [a, b] = uids(db);
    expect(a).toMatch(UID);
    expect(b).toMatch(UID);
    expect(a).not.toBe(b);
  });

  it('createDatabase·ensureDatabase 는 uid 를 만든다', () => {
    const db = openDb(':memory:');
    createDatabase(db, { name: 'a' });
    ensureDatabase(db, 'b');
    const [a, b] = uids(db);
    expect(a).toMatch(UID);
    expect(b).toMatch(UID);
    expect(a).not.toBe(b);
  });

  it('uid 는 UNIQUE 다', () => {
    const db = openDb(':memory:');
    createDatabase(db, { name: 'a' });
    createDatabase(db, { name: 'b' });
    const [a] = uids(db);
    expect(() => run(db, 'UPDATE databases SET uid = ? WHERE name = ?', a, 'b')).toThrow();
  });
});
