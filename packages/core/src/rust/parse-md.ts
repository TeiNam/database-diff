// parseMdDump 을 Rust 로 부른다. TS 구현(../parse-md)은 그림자 모드 비교와 core 안의 호출에 남는다
import { parseMdDump as tsParseMdDump } from '../parse-md';
import { routed } from './shadow';

export const parseMdDump = routed('parseMdDump', tsParseMdDump);
