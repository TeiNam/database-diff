//! 두 버전 비교와 수동 rename 저장 (routes/diff.ts, 정찰 §1.1 #21–22)
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use axum::http::StatusCode;
use axum::response::Response;
use serde_json::Value;
use tdm_core::dialect::Dialect;
use tdm_core::diff::RenameMapping;
use tdm_core::dms_mapping::MAX_DMS_RULES;

use crate::app::{ApiError, AppContext, Req, Scope, json_reply};
use crate::auth::plugin::{Guard, require_login};
use crate::errors::AppError;
use crate::repos::renames::{kind_name, replace_renames};
use crate::schemas::rename_mapping_schema;
use crate::services::diff_service::{
    compute_diff, load_diff_inputs, rename_full_key, rename_key, retarget_dms,
};
use crate::validate::{Schema, array, coerce_number, object, parse};

const MAX_RENAMES: usize = 500;

fn version_id() -> Schema {
    coerce_number().int().positive()
}

fn diff_query() -> Schema {
    object([("base", version_id()), ("target", version_id())])
}

/// MAX_DMS_RULES 만큼 여유: DMS 에서 나온 rename 을 그대로 되돌려 보내는 클라이언트를 받아 준다
fn renames_body() -> Schema {
    diff_query().extend([(
        "renames",
        array(rename_mapping_schema()).max(MAX_RENAMES + MAX_DMS_RULES),
    )])
}

/// 통과한 zod 출력의 정수 필드
fn int(value: &Value, key: &str) -> i64 {
    value[key].as_i64().unwrap_or_default()
}

fn bad_request(message: impl Into<String>) -> ApiError {
    AppError::new(StatusCode::BAD_REQUEST, message).into()
}

/// `toManualRenames`: DMS 에서 온 rename(kind, table, from, to 가 모두 같은 것)은 수동 매핑으로 저장하지 않는다.
/// 수동 테이블 rename 으로 table 이 옮겨진 DMS 컬럼·인덱스 매핑(retarget_dms)도 DMS 에서 온 것으로 본다
fn to_manual_renames(
    submitted: Vec<RenameMapping>,
    dms: &[RenameMapping],
    dialect: Dialect,
) -> Result<Vec<RenameMapping>, ApiError> {
    let retargeted = retarget_dms(dms, &submitted);
    let dms_full: HashSet<String> = dms.iter().chain(&retargeted).map(rename_full_key).collect();
    let manual: Vec<RenameMapping> = submitted
        .into_iter()
        .filter(|r| !dms_full.contains(&rename_full_key(r)))
        .collect();
    if manual.len() > MAX_RENAMES {
        return Err(bad_request(format!(
            "rename 매핑은 최대 {MAX_RENAMES}개까지 저장할 수 있습니다"
        )));
    }
    let targets: HashSet<String> = manual.iter().map(rename_key).collect();
    if targets.len() != manual.len() {
        return Err(bad_request("같은 대상에 대한 매핑이 중복되었습니다"));
    }
    reject_shared_targets(&manual, &retarget_dms(dms, &manual), dialect)?;
    Ok(manual)
}

/// `rejectSharedTargets`: 같은 이름으로 가는 매핑이 둘 이상이면 diff 는 하나만 적용해, 뒤집은 역방향 매핑과 어긋난다.
/// 수동 매핑이 낀 경우 저장을 거부한다
fn reject_shared_targets(
    manual: &[RenameMapping],
    dms: &[RenameMapping],
    dialect: Dialect,
) -> Result<(), ApiError> {
    let manual_keys: HashSet<String> = manual.iter().map(rename_key).collect();
    let effective = dms
        .iter()
        .filter(|r| !manual_keys.contains(&rename_key(r)))
        .map(|r| (r, false))
        .chain(manual.iter().map(|r| (r, true)));
    // 목적지별 묶음. JS Map 처럼 목적지가 처음 나온 차례를 지킨다
    let mut slot_of: HashMap<String, usize> = HashMap::new();
    let mut groups: Vec<Vec<(&RenameMapping, bool)>> = Vec::new();
    // MySQL 컬럼·인덱스 이름은 대소문자를 구분하지 않으므로 목적지는 대소문자를 무시해 비교한다. PG 는 이름 그대로다 (diff 의 매핑 충돌 판정과 같다)
    let fold = |name: &str| match dialect {
        Dialect::Mysql => name.to_lowercase(),
        Dialect::Postgresql => name.to_owned(),
    };
    for entry in effective {
        let (r, _) = entry;
        let key = format!(
            "{}:{}:{}",
            kind_name(r.kind),
            fold(r.table.as_deref().unwrap_or_default()),
            fold(&r.to)
        );
        match slot_of.get(&key).and_then(|&at| groups.get_mut(at)) {
            Some(group) => group.push(entry),
            None => {
                slot_of.insert(key, groups.len());
                groups.push(vec![entry]);
            }
        }
    }
    let clash = groups
        .iter()
        .find(|group| group.len() > 1 && group.iter().any(|&(_, is_manual)| is_manual));
    let Some(clash) = clash else {
        return Ok(());
    };
    let pairs: Vec<String> = clash
        .iter()
        .map(|(r, _)| format!("{}→{}", r.from, r.to))
        .collect();
    let first = clash
        .first()
        .map(|(r, _)| r.to.as_str())
        .unwrap_or_default();
    Err(bad_request(format!(
        "같은 이름({first})으로 가는 매핑이 여러 개입니다: {}. 하나만 남기세요",
        pairs.join(", ")
    )))
}

/// routes/diff.ts `diffRoutes` (`/api/diff`)
pub fn routes(scope: &mut Scope<'_>) {
    // 본문을 읽기 전(onRequest)에 로그인을 확인한다. 익명 요청이 본문 파싱·검증까지 가지 않도록
    scope.require(Guard::Login);
    scope.get("/", diff);
    // viewer 는 읽기 전용이다. 권한도 본문을 읽기 전에 확인한다
    scope.put("/renames", save_renames).guard(Guard::Editor);
}

async fn diff(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let query = parse(&diff_query(), Some(&req.query))?;
    let (base, target) = (int(&query, "base"), int(&query, "target"));
    let conn = ctx.db.lock();
    let result = compute_diff(&conn, &ctx.cache, base, target, None)?;
    Ok(json_reply(result.to_json()?))
}

async fn save_renames(ctx: Arc<AppContext>, req: Req) -> Result<Response, ApiError> {
    let mut body = parse(&renames_body(), req.body.as_ref())?;
    let (base, target) = (int(&body, "base"), int(&body, "target"));
    let submitted = body.get_mut("renames").map(Value::take).unwrap_or_default();
    let renames: Vec<RenameMapping> = serde_json::from_value(submitted)?;
    if base == target && !renames.is_empty() {
        return Err(bad_request(
            "같은 버전끼리는 이름 변경을 저장할 수 없습니다",
        ));
    }
    let user_id = require_login(req.user.as_ref())?.id;
    // 읽기·판정·쓰기·다시 계산을 연결 하나로 한다 (판정 S9)
    let conn = ctx.db.lock();
    // 버전이 없으면 여기서 404
    let inputs = load_diff_inputs(&conn, &ctx.cache, base, target)?;
    let manual = to_manual_renames(renames, &inputs.dms, inputs.base.detail.version.dialect)?;
    replace_renames(&conn, base, target, &manual, user_id)?;
    let result = compute_diff(&conn, &ctx.cache, base, target, Some(inputs))?;
    Ok(json_reply(result.to_json()?))
}
