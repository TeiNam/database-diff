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
import { ENCRYPTION_OVERHEAD_BYTES, PassphraseSchema, decryptBundleFile, encryptBundle } from '../services/transfer/crypto';
import { exportDatabases } from '../services/transfer/export';
import { ImportChoicesSchema, importBundle } from '../services/transfer/import';
import { assertWellFormed } from '../well-formed';

const MAX_EXPORT_IDS = 100;
const ExportBody = z.object({
  ids: z.array(z.number().int().positive()).min(1).max(MAX_EXPORT_IDS),
  passphrase: PassphraseSchema,
});
const TOO_LARGE = new AppError(413, '파일이 너무 큽니다');

// 업로드 본문을 임시 디렉터리의 upload.enc 로 흘려 받는다 (클라이언트 파일명은 경로에 쓰지 않는다)
async function receive(req: FastifyRequest, dir: string): Promise<{ path?: string; choicesRaw?: string; passphrase?: string }> {
  let path: string | undefined;
  let choicesRaw: string | undefined;
  let passphrase: string | undefined;
  try {
    for await (const part of req.parts({ limits: { fileSize: MAX_TRANSFER_BYTES, files: 1, fields: 2 } })) {
      if (part.type === 'file') {
        const target = join(dir, 'upload.enc');
        await pipeline(part.file, createWriteStream(target));
        if (part.file.truncated) throw TOO_LARGE;
        path = target;
      } else if (part.fieldname === 'choices') {
        choicesRaw = String(part.value);
      } else if (part.fieldname === 'passphrase') {
        passphrase = String(part.value);
      }
    }
  } catch (e) {
    const code = (e as { code?: string }).code;
    if (code === 'FST_REQ_FILE_TOO_LARGE') throw TOO_LARGE;
    if (code === 'FST_FILES_LIMIT') throw new AppError(400, '가져올 파일은 하나만 올릴 수 있습니다');
    throw e;
  }
  return { path, choicesRaw, passphrase };
}

function parseChoices(raw: string | undefined) {
  if (raw === undefined || raw === '') return {};
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    throw new AppError(400, '선택 정보가 올바른 JSON 이 아닙니다');
  }
  return ImportChoicesSchema.parse(assertWellFormed(parsed));
}

export function transferRoutes(app: FastifyInstance, ctx: AppContext): void {
  // 권한은 본문을 읽기 전(onRequest)에 확인한다
  // 암호는 본문으로만 받는다 (URL·로그에 남지 않게 GET 은 두지 않는다)
  app.post('/databases/export', { onRequest: requireEditor }, async (req, reply) => {
    const { ids, passphrase } = ExportBody.parse(req.body);
    const { filename, data: plain } = exportDatabases(ctx.db, ids);
    // 가져오기가 받을 수 없는 크기면 처음부터 내보내지 않는다. 암호문 크기는 미리 알 수 있으니 비싼 암호화 전에 거절한다
    if (plain.length + ENCRYPTION_OVERHEAD_BYTES > MAX_TRANSFER_BYTES) throw new AppError(413, '내보낼 파일이 가져오기 한도보다 큽니다 — Database 를 나눠서 내보내세요');
    const data = await encryptBundle(plain, passphrase);
    return reply.header('content-type', 'application/octet-stream').header('content-disposition', attachment(filename)).send(data);
  });

  app.get('/databases/links', { onRequest: requireEditor }, async () => databaseLinks(ctx.db));

  for (const [url, dryRun] of [['/databases/import/preview', true], ['/databases/import', false]] as const) {
    app.post(url, { onRequest: requireEditor }, async (req) => {
      if (!req.isMultipart()) throw new AppError(400, 'multipart/form-data 요청이어야 합니다');
      const dir = mkdtempSync(join(tmpdir(), 'tdm-import-'));
      try {
        const { path, choicesRaw, passphrase } = await receive(req, dir);
        if (!path) throw new AppError(400, '가져올 파일(.tdm)을 올리세요');
        if (!passphrase) throw new AppError(400, '파일 암호를 입력하세요');
        // 화면과 같은 규칙. 어긴 암호로는 키 생성 없이 바로 규칙 문구를 돌려준다
        const rule = PassphraseSchema.safeParse(passphrase);
        if (!rule.success) throw new AppError(400, rule.error.issues[0]!.message);
        const choices = parseChoices(choicesRaw);
        // 비싼 키 생성은 값싼 검사 뒤에 한다. 풀린 파일은 같은 임시 디렉터리에 두어 finally 가 함께 지운다
        const plainPath = join(dir, 'upload.tdm');
        await decryptBundleFile(path, plainPath, passphrase);
        const report = importBundle(ctx.db, plainPath, { choices, importerId: req.user!.id, dryRun });
        if (report.applied) ctx.cache.clear();
        return report;
      } finally {
        rmSync(dir, { recursive: true, force: true });
      }
    });
  }
}
