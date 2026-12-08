import { createWriteStream, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pipeline } from 'node:stream/promises';
import type { FastifyInstance, FastifyRequest } from 'fastify';
import { z } from 'zod';
import type { AppContext } from '../app';
import { requireEditor } from '../auth/plugin';
import { AppError } from '../errors';
import { attachment } from '../http';
import { MAX_TRANSFER_BYTES } from '../limits';
import { databaseLinks } from '../repos/catalog';
import { exportDatabases } from '../services/transfer/export';
import { ImportChoicesSchema, importBundle } from '../services/transfer/import';

const MAX_EXPORT_IDS = 100;
const ExportQuery = z.object({
  ids: z.string().transform((s) => s.split(',').map(Number)).pipe(z.array(z.number().int().positive()).min(1).max(MAX_EXPORT_IDS)),
});
const TOO_LARGE = new AppError(413, '파일이 너무 큽니다');

// 업로드 본문을 임시 디렉터리의 upload.tdm 으로 흘려 받는다 (클라이언트 파일명은 경로에 쓰지 않는다)
async function receive(req: FastifyRequest, dir: string): Promise<{ path?: string; choicesRaw?: string }> {
  let path: string | undefined;
  let choicesRaw: string | undefined;
  try {
    for await (const part of req.parts({ limits: { fileSize: MAX_TRANSFER_BYTES, files: 1, fields: 1 } })) {
      if (part.type === 'file') {
        const target = join(dir, 'upload.tdm');
        await pipeline(part.file, createWriteStream(target));
        if (part.file.truncated) throw TOO_LARGE;
        path = target;
      } else if (part.fieldname === 'choices') {
        choicesRaw = String(part.value);
      }
    }
  } catch (e) {
    const code = (e as { code?: string }).code;
    if (code === 'FST_REQ_FILE_TOO_LARGE') throw TOO_LARGE;
    if (code === 'FST_FILES_LIMIT') throw new AppError(400, '가져올 파일은 하나만 올릴 수 있습니다');
    throw e;
  }
  return { path, choicesRaw };
}

function parseChoices(raw: string | undefined) {
  if (raw === undefined || raw === '') return {};
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    throw new AppError(400, '선택 정보가 올바른 JSON 이 아닙니다');
  }
  return ImportChoicesSchema.parse(parsed);
}

export function transferRoutes(app: FastifyInstance, ctx: AppContext): void {
  // 권한은 본문을 읽기 전(onRequest)에 확인한다
  app.get('/databases/export', { onRequest: requireEditor }, async (req, reply) => {
    const { filename, data } = exportDatabases(ctx.db, ExportQuery.parse(req.query).ids);
    return reply.header('content-type', 'application/octet-stream').header('content-disposition', attachment(filename)).send(data);
  });

  app.get('/databases/links', { onRequest: requireEditor }, async () => databaseLinks(ctx.db));

  for (const [url, dryRun] of [['/databases/import/preview', true], ['/databases/import', false]] as const) {
    app.post(url, { onRequest: requireEditor }, async (req) => {
      if (!req.isMultipart()) throw new AppError(400, 'multipart/form-data 요청이어야 합니다');
      const dir = mkdtempSync(join(tmpdir(), 'tdm-import-'));
      try {
        const { path, choicesRaw } = await receive(req, dir);
        if (!path) throw new AppError(400, '가져올 파일(.tdm)을 올리세요');
        const choices = parseChoices(choicesRaw);
        const report = importBundle(ctx.db, path, { choices, importerId: req.user!.id, dryRun });
        if (report.applied) ctx.cache.clear();
        return report;
      } finally {
        rmSync(dir, { recursive: true, force: true });
      }
    });
  }
}
