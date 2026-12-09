// 생성 DDL 문장 타입 (구현은 Rust core: crates/tdm-core/src/ddl.rs)
import type { Op } from './diff';
import type { StatementBody } from './ddl-alter';
import type { RoutineKind } from './model';

export interface Statement extends StatementBody {
  object: string;
  kind: 'table' | 'view' | RoutineKind | 'materialized_view' | 'sequence' | 'type' | 'extension'; // 뒤 넷은 PostgreSQL 만
  op: Op;
  // sql: ';' 없음(delimited=true 인 루틴 CREATE 는 DELIMITER 로 감싼 완결된 문장). comment=true(실행할 SQL 없는 안내 문장)면 '-- ' 주석 줄로만 이루어진다
  // notes: 문장 위에 '-- '로 붙는 안내 (MD 기반 미확인 속성 등). 한 줄짜리 문장으로, 렌더할 때 commentLine 으로 줄바꿈을 이스케이프한다
  // related: 한 문장이 여러 테이블을 함께 다룰 때(얽힌 테이블 rename) 그 테이블들의 TARGET 이름. object 도 포함한다
  related?: string[];
  // depends: 이 문장을 다른 테이블 문장과 함께 실행해야 할 때 그 묶음의 테이블들 (TARGET 이름, object 포함). 예: FK 로 묶인
  // 컬럼 타입 변경 — 부모 MODIFY 는 자식 FK 해제·재추가 없이 실행하면 실패한다. 객체 카드 복사는 objectStatements 로 묶음을 낸다
  depends?: string[];
  // fkDrops / fkAdds: 이 문장이 해제 / 추가하는 FK 가 참조하는 같은 스키마 테이블 (TARGET 이름). 객체 카드 복사 묶음 계산에 쓴다
  fkDrops?: string[];
  fkAdds?: string[];
  // frees: 이 테이블 rename 이 비우는 BASE 이름 (묶음 안에서 다시 차지하는 이름 제외). 그 이름을 차지하는 다른 객체의 카드 복사에 쓴다
  frees?: string[];
  // reads / calls: 뷰 생성 문장의 본문이 FROM/JOIN 으로 읽는 테이블·뷰 / 호출하는 함수 이름 (objectReferences — 뷰 생성 순서와
  // 같은 판정). 객체 카드 복사 묶음 계산에 쓴다. 함수 이름은 대소문자를 무시해 비교한다
  reads?: string[];
  calls?: string[];
  // keepsIncomingFks: 이 테이블 변경이 이 테이블을 참조하는 다른 테이블 FK 의 컬럼·키를 건드리지 않음 (카드에 자식 FK 해제를 넣지 않는다)
  keepsIncomingFks?: boolean;
  // evidenceHold: TARGET 이 완전한 덤프라는 증거가 없어 수동 확인으로 돌린 부재 기반 파괴 문장 (요약 탭이 수를 센다, 15회차)
  evidenceHold?: boolean;
  // staleHold: 예전 파서로 저장된 모델(stale-model)이 낀 diff 라 수동 확인으로 돌린 실행 문장 (holdAllStatements, 16회차 2)
  staleHold?: boolean;
}
