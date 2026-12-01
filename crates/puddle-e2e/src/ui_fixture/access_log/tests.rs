// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

#[derive(Debug)]
struct One;

impl UiAssets for One {
    fn get(&self, path: &str) -> Option<UiFile> {
        (path == "index.html").then(|| UiFile::new(&b"<html>"[..], "text/html"))
    }
}

#[test]
fn every_lookup_is_one_line_with_its_path_and_whether_it_was_found() {
    let dir = tempfile::tempdir().unwrap();
    let log = AccessLog::open(dir.path()).unwrap();
    let assets = log.wrap(Arc::new(One));
    assert!(assets.get("index.html").is_some());
    assert!(assets.get("admin").is_none());
    log.note("api bound");
    let text = fs::read_to_string(
        dir.path()
            .join(format!("fixture-{}.log", std::process::id())),
    )
    .unwrap();
    let lines: Vec<_> = text
        .lines()
        .map(|line| line.split_once(' ').unwrap().1)
        .collect();
    assert_eq!(
        lines,
        ["GET /index.html found", "GET /admin missing", "api bound"]
    );
    assert!(
        text.lines()
            .all(|line| line.split(' ').next().unwrap().parse::<u64>().is_ok())
    );
}
