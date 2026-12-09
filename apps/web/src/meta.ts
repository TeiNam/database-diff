// 제품 표기 정보 — 버전은 빌드 시 package.json 에서 주입된다(vite.config.ts 의 define)
export const APP_NAME = 'Database Diff';
export const APP_ENGINE = 'MySQL · PostgreSQL';
export const APP_VERSION: string = __APP_VERSION__;
export const AUTHOR = 'teinam';
export const HOME_URL = 'https://rastalion.dev';
export const REPO_URL = 'https://github.com/TeiNam/database-diff';
// 둘 중 하나를 골라 쓴다 (LICENSE·LICENSE-INTERNAL-USE)
export const LICENSE_NAME = 'PolyForm Noncommercial / Internal Use';
