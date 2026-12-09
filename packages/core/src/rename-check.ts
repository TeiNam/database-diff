// 적용되지 않은 rename 매핑과 그 이유 (구현은 Rust core: crates/tdm-core/src/rename_check.rs)
import type { RenameMapping } from './diff';

export interface IgnoredRename {
  mapping: RenameMapping;
  reason: string;
}

// 매핑 충돌 (17회차 2): 같은 범위(종류·TARGET 테이블)에서 서로 다른 원본이 같은 목적지로 가거나(다대일) 한 원본이 여러 목적지로
// 가는(일대다) 매핑. 하나만 고르면 다른 원본이 소리 없이 DROP 되거나 뒤집은 역방향 매핑과 어긋난다 — AWS DMS 에서도 서로 다른
// 원본 두 개가 한 대상으로 가면 데이터가 합쳐지는 충돌이다 (같은 원본에 룰이 여럿이면 rule-id 로 하나를 고르는 것과 다르다).
// 이름은 대소문자를 무시해 비교한다 (MySQL 컬럼·인덱스 이름은 대소문자를 구분하지 않는다). 똑같은 매핑의 반복은 충돌이 아니다
export const MAPPING_CONFLICT = '매핑 충돌';
