// parseDmsMapping 을 Rust 로 부른다.
// 원문 JSON 안의 짝 없는 서로게이트 이스케이프는 DmsParseError('JSON 형식이 아닙니다') 다 (판정 7)
import type { DmsMapping, DmsWarning, ParseDmsOptions } from '../dms-mapping';
import { routed } from './runtime';

export const parseDmsMapping = routed<[text: string, opts?: ParseDmsOptions], { mapping: DmsMapping; warnings: DmsWarning[] }>('parseDmsMapping');
