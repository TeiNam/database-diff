//! 경로 찾기 (find-my-way 9: `caseSensitive: true`, `ignoreTrailingSlash: false`, `maxParamLength: 100`, 정찰 §2.9·판정 S7).
//! 메서드마다 고정 경로 표와 `:이름` 매개변수 패턴 목록을 둔다. 매개변수는 조각(`/` 사이) 하나 전체다.
//! 갈림길마다 고정 조각이 매개변수보다 먼저다: find-my-way 의 깊이 우선 탐색(고정 자식 먼저, 매개변수는 형제 스택)과 같은 결과다
use std::collections::HashMap;

use axum::http::Method;
use tdm_core::js::utf16_len;

use super::uri::safe_decode_uri_component;
use crate::json_body::{Json, js_key_order};

/// find-my-way `maxParamLength`: 디코딩한 값의 UTF-16 길이
const MAX_PARAM_LENGTH: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment {
    Static(String),
    Param(String),
}

impl Segment {
    fn is_param(&self) -> bool {
        matches!(self, Segment::Param(_))
    }
}

/// 메서드 하나의 경로들
struct Tree<T> {
    exact: HashMap<String, T>,
    patterns: Vec<(Vec<Segment>, T)>,
}

impl<T> Default for Tree<T> {
    fn default() -> Self {
        Self {
            exact: HashMap::new(),
            patterns: Vec::new(),
        }
    }
}

/// 메서드별 경로 표
pub(crate) struct Table<T> {
    trees: HashMap<Method, Tree<T>>,
}

impl<T> Default for Table<T> {
    fn default() -> Self {
        Self {
            trees: HashMap::new(),
        }
    }
}

/// [`Table::find`] 의 결과
pub(crate) enum Lookup<'a, T> {
    /// 찾은 값과 경로 매개변수 객체
    Route(&'a T, Json),
    NotFound,
    /// 맞는 경로가 없고, 맞춰 보다 100자를 넘는 매개변수를 만났다 (414)
    TooLong,
}

/// 지금까지 맞은 패턴 가운데 먼저인 것
struct Candidate<'a, T> {
    segments: &'a [Segment],
    value: &'a T,
    params: Vec<(String, String)>,
}

/// 패턴 하나와 맞춰 본 결과
enum Match {
    Yes(Vec<(String, String)>),
    No,
    TooLong,
}

impl<T> Table<T> {
    /// API 라우트: `:이름` 조각은 매개변수다
    pub(crate) fn insert(&mut self, method: &Method, path: &str, value: T) -> Result<(), String> {
        let segments = split(path)
            .map(|part| match part.strip_prefix(':') {
                Some(name) => Segment::Param(name.to_owned()),
                None => Segment::Static(part.to_owned()),
            })
            .collect();
        self.add(method, path, segments, value)
    }

    /// 정적 파일: 이름의 `:` 도 글자 그대로 본다
    pub(crate) fn insert_literal(
        &mut self,
        method: &Method,
        path: &str,
        value: T,
    ) -> Result<(), String> {
        let segments = split(path)
            .map(|part| Segment::Static(part.to_owned()))
            .collect();
        self.add(method, path, segments, value)
    }

    /// 같은 모양(매개변수 이름은 보지 않는다)이 이미 있으면 Fastify FST_ERR_DUPLICATED_ROUTE 로 기동을 멈춘다
    fn add(
        &mut self,
        method: &Method,
        path: &str,
        segments: Vec<Segment>,
        value: T,
    ) -> Result<(), String> {
        let tree = self.trees.entry(method.clone()).or_default();
        let has_param = segments.iter().any(Segment::is_param);
        let duplicate = if has_param {
            tree.patterns
                .iter()
                .any(|(existing, _)| same_shape(existing, &segments))
        } else {
            tree.exact.contains_key(path)
        };
        if duplicate {
            return Err(format!(
                "Method '{method}' already declared for route '{path}'"
            ));
        }
        if has_param {
            tree.patterns.push((segments, value));
        } else {
            tree.exact.insert(path.to_owned(), value);
        }
        Ok(())
    }

    /// 디코딩한 경로로 찾는다. HEAD 는 GET 경로를 쓴다(exposeHeadRoutes). `should_decode` 면 매개변수 값을 한 번 더 디코딩한다
    pub(crate) fn find(&self, method: &Method, path: &str, should_decode: bool) -> Lookup<'_, T> {
        let tree = if *method == Method::HEAD {
            self.trees.get(&Method::GET)
        } else {
            self.trees.get(method)
        };
        let Some(tree) = tree else {
            return Lookup::NotFound;
        };
        if let Some(value) = tree.exact.get(path) {
            return Lookup::Route(value, Json::Object(Vec::new()));
        }
        let parts: Vec<&str> = split(path).collect();
        let mut too_long = false;
        let mut best: Option<Candidate<'_, T>> = None;
        for (segments, value) in &tree.patterns {
            match match_pattern(segments, &parts, should_decode) {
                Match::Yes(params)
                    if best.as_ref().is_none_or(|b| precedes(segments, b.segments)) =>
                {
                    best = Some(Candidate {
                        segments,
                        value,
                        params,
                    });
                }
                Match::TooLong => too_long = true,
                Match::Yes(_) | Match::No => {}
            }
        }
        match best {
            Some(best) => Lookup::Route(best.value, params_object(best.params)),
            None if too_long => Lookup::TooLong,
            None => Lookup::NotFound,
        }
    }
}

/// `/a/b` → `a`, `b` (`/` 는 빈 조각 하나). `/` 로 시작하지 않으면(`*`) 통째로 한 조각이다
fn split(path: &str) -> std::str::Split<'_, char> {
    path.strip_prefix('/').unwrap_or(path).split('/')
}

fn same_shape(a: &[Segment], b: &[Segment]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|pair| match pair {
            (Segment::Static(x), Segment::Static(y)) => x == y,
            (Segment::Param(_), Segment::Param(_)) => true,
            _ => false,
        })
}

/// 처음 갈리는 조각에서 고정 조각인 쪽이 먼저다
fn precedes(a: &[Segment], b: &[Segment]) -> bool {
    a.iter()
        .map(Segment::is_param)
        .lt(b.iter().map(Segment::is_param))
}

/// 앞 조각부터 맞춘다. 매개변수에 닿으면 길이를 보고, 넘으면 그 갈래는 414 후보다
fn match_pattern(segments: &[Segment], parts: &[&str], should_decode: bool) -> Match {
    let mut params = Vec::new();
    for (segment, part) in segments.iter().zip(parts) {
        match segment {
            Segment::Static(text) if text == part => {}
            Segment::Static(_) => return Match::No,
            Segment::Param(name) => {
                let value = if should_decode {
                    safe_decode_uri_component(part)
                } else {
                    (*part).to_owned()
                };
                if utf16_len(&value) > MAX_PARAM_LENGTH {
                    return Match::TooLong;
                }
                params.push((name.clone(), value));
            }
        }
    }
    if segments.len() == parts.len() {
        Match::Yes(params)
    } else {
        Match::No
    }
}

/// `_createParamsObject`: 라우트에 적힌 순서(JS 키 순서)의 객체
fn params_object(params: Vec<(String, String)>) -> Json {
    let entries = params
        .into_iter()
        .map(|(name, value)| (name, Json::String(value)))
        .collect();
    Json::Object(js_key_order(entries))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> Table<&'static str> {
        let mut table = Table::default();
        for (path, name) in [
            ("/a/fixed", "fixed"),
            ("/a/:id", "param"),
            ("/a/:id/tail", "tail"),
            ("/a/fixed/:x", "fixed-x"),
            ("/b/:x/c", "b"),
        ] {
            table.insert(&Method::GET, path, name).unwrap();
        }
        table
    }

    fn name(table: &Table<&'static str>, method: Method, path: &str) -> Option<&'static str> {
        match table.find(&method, path, false) {
            Lookup::Route(name, _) => Some(*name),
            Lookup::NotFound => None,
            Lookup::TooLong => Some("414"),
        }
    }

    /// 고정 경로가 먼저이고, 고정 갈래가 막히면 매개변수 갈래로 돌아간다. HEAD 는 GET 을 쓴다
    #[test]
    fn static_first_then_backtracks_to_params() {
        let t = table();
        assert_eq!(name(&t, Method::GET, "/a/fixed"), Some("fixed"));
        assert_eq!(name(&t, Method::GET, "/a/fixedx"), Some("param"));
        assert_eq!(name(&t, Method::GET, "/a/fixed/tail"), Some("fixed-x"));
        assert_eq!(name(&t, Method::GET, "/a/1/tail"), Some("tail"));
        assert_eq!(name(&t, Method::HEAD, "/a/1"), Some("param"));
        assert_eq!(name(&t, Method::GET, "/a/1/"), None);
        assert_eq!(name(&t, Method::POST, "/a/1"), None);
    }

    /// 100자를 넘는 매개변수는 다른 경로가 맞지 않을 때만 414 다
    #[test]
    fn long_param_is_414_only_without_a_match() {
        let t = table();
        let long = "1".repeat(101);
        assert_eq!(name(&t, Method::GET, &format!("/a/{long}")), Some("414"));
        assert_eq!(name(&t, Method::GET, &format!("/b/{long}/d")), Some("414"));
        assert_eq!(
            name(&t, Method::GET, &format!("/a/fixed/{}", "1".repeat(100))),
            Some("fixed-x")
        );
        assert_eq!(name(&t, Method::GET, &format!("/c/{long}")), None);
    }

    #[test]
    fn duplicate_shape_fails_like_fastify() {
        let mut t = table();
        assert_eq!(
            t.insert(&Method::GET, "/a/:other", "dup"),
            Err("Method 'GET' already declared for route '/a/:other'".to_owned())
        );
        assert!(t.insert_literal(&Method::GET, "/a/fixed", "dup").is_err());
        assert!(t.insert(&Method::POST, "/a/:id", "post").is_ok());
    }
}
