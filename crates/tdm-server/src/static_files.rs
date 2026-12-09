//! 빌드된 웹 서빙 (static.ts → @fastify/static 10 `wildcard: false, index: ['index.html']`, 정찰 §2.10·판정 S8).
//! 기동할 때 root 아래 파일 목록으로 파일마다 GET·HEAD 경로를 만든다(glob `**/**`: 점 파일 제외, 링크는 따라감).
//! 기동 뒤 더한 파일은 서빙하지 않고, 지운 파일은 404 처리기(SPA)로 간다
mod send;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub(crate) use send::{Sent, serve};

/// index 파일 이름
const INDEX: &str = "index.html";

/// 웹 경로 목록과 SPA 폴백 파일
pub(crate) struct Web {
    /// 경로(`/assets/app.js`) → 파일
    pub(crate) routes: Vec<(String, PathBuf)>,
    /// SPA 폴백 (`reply.sendFile('index.html')`)
    pub(crate) index: PathBuf,
}

/// registerWeb: webDist 가 없거나 그 안에 index.html 이 없으면 None (API 만 서빙)
pub(crate) fn scan(root: Option<&Path>) -> Result<Option<Web>, String> {
    let Some(root) = root.filter(|root| root.join(INDEX).exists()) else {
        return Ok(None);
    };
    let mut files = Vec::new();
    walk(root, &mut Vec::new(), &mut Vec::new(), &mut files)
        .map_err(|e| format!("웹 폴더를 읽지 못했습니다 ({}): {e}", root.display()))?;
    let mut routes: Vec<(String, PathBuf)> = files
        .iter()
        .map(|rel| (format!("/{rel}"), root.join(rel)))
        .collect();
    // indexDirs: index.html 이 있는 폴더마다 `폴더/` 경로가 그 index.html 을 준다
    for rel in &files {
        let (dir, name) = rel.rsplit_once('/').unwrap_or(("", rel));
        if name == INDEX {
            let route = if dir.is_empty() {
                "/".to_owned()
            } else {
                format!("/{dir}/")
            };
            routes.push((route, root.join(rel)));
        }
    }
    Ok(Some(Web {
        routes,
        index: root.join(INDEX),
    }))
}

/// glob `**/**` (`follow: true, nodir: true, dot: false`). `rel` 은 root 기준 조각들이고, `ancestors` 는 링크 고리를 끊는다.
/// 점으로 시작하는 이름과 UTF-8 이 아닌 이름, 깨진 링크는 건너뛴다
fn walk(
    dir: &Path,
    rel: &mut Vec<String>,
    ancestors: &mut Vec<PathBuf>,
    files: &mut Vec<String>,
) -> io::Result<()> {
    let canonical = fs::canonicalize(dir)?;
    if ancestors.contains(&canonical) {
        return Ok(());
    }
    ancestors.push(canonical);
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let meta = match fs::metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        rel.push(name);
        if meta.is_dir() {
            walk(&path, rel, ancestors, files)?;
        } else if meta.is_file() {
            files.push(rel.join("/"));
        }
        rel.pop();
    }
    ancestors.pop();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn routes(web: &Web) -> Vec<&str> {
        let mut routes: Vec<&str> = web.routes.iter().map(|(route, _)| route.as_str()).collect();
        routes.sort_unstable();
        routes
    }

    /// 파일마다 경로, index.html 이 있는 폴더는 `폴더/`. 점 파일·점 폴더는 없다
    #[test]
    fn scan_lists_files_and_index_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for file in [
            "index.html",
            "a/x.js",
            "docs/index.html",
            ".env",
            ".git/config",
            "a/.hidden",
        ] {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x").unwrap();
        }
        let web = scan(Some(root)).unwrap().expect("웹");
        assert_eq!(
            routes(&web),
            ["/", "/a/x.js", "/docs/", "/docs/index.html", "/index.html"]
        );
        assert_eq!(web.index, root.join("index.html"));
    }

    /// index.html 이 없으면 웹을 서빙하지 않는다
    #[test]
    fn scan_without_index_is_none() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("app.js"), "x").unwrap();
        assert!(scan(Some(dir.path())).unwrap().is_none());
        assert!(scan(None).unwrap().is_none());
    }

    /// 링크를 따라가되 자기 자신을 가리키는 고리는 한 번만 본다
    #[cfg(unix)]
    #[test]
    fn scan_follows_links_without_cycles() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("index.html"), "x").unwrap();
        fs::create_dir(root.join("a")).unwrap();
        fs::write(root.join("a/x.js"), "x").unwrap();
        std::os::unix::fs::symlink(root.join("a"), root.join("b")).unwrap();
        std::os::unix::fs::symlink(root, root.join("a/up")).unwrap();
        std::os::unix::fs::symlink(root.join("nope"), root.join("broken")).unwrap();
        let web = scan(Some(root)).unwrap().expect("웹");
        assert_eq!(routes(&web), ["/", "/a/x.js", "/b/x.js", "/index.html"]);
    }
}
