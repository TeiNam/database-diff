// commentLine 을 Rust 로 부른다. TS 구현(../comment-text)은 그림자 모드 비교와 core 안의 호출에 남는다
import { commentLine as tsCommentLine } from '../comment-text';
import { routed } from './shadow';

export const commentLine = routed('commentLine', tsCommentLine);
