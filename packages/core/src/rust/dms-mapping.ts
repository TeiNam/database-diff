// parseDmsMapping 을 Rust 로 부른다. TS 구현(../dms-mapping)은 그림자 모드 비교와 core 안의 호출에 남는다.
// 원문 JSON 안의 짝 없는 서로게이트 이스케이프는 양쪽 다 DmsParseError('JSON 형식이 아닙니다') 다 (판정 7)
import { parseDmsMapping as tsParseDmsMapping } from '../dms-mapping';
import { routed } from './shadow';

export const parseDmsMapping = routed('parseDmsMapping', tsParseDmsMapping);
