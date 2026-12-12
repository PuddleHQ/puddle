// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

use puddle_agent_proto::editor::MicrosoftOptions;
use serde_json::Value;

fn code_server(dir: &Path) -> EditorServer {
    EditorServer::new(dir.to_str().unwrap(), "/workspace", 300)
}

fn settings(file: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap()
}

#[test]
fn a_first_start_keeps_puddles_folder_out_of_code_servers_search() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("user-data")).unwrap();
    let server = code_server(dir.path());
    let file = dir.path().join("user-data/Machine/settings.json");

    let made = merge(&server).unwrap();

    assert_eq!(
        made,
        vec![file.parent().unwrap().to_path_buf(), file.clone()]
    );
    assert_eq!(
        settings(&file),
        serde_json::json!({
            "search.exclude": {".puddle": true},
            "files.watcherExclude": {"**/.puddle/**": true}
        })
    );
    assert_eq!(merge(&server).unwrap(), Vec::<PathBuf>::new());
}

#[test]
fn the_users_own_machine_settings_and_exclusions_stay() {
    let dir = tempfile::tempdir().unwrap();
    let server = code_server(dir.path());
    let file = path(&server);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let own =
        "{\n  // mine\n  \"search.exclude\": {\"**/dist\": true},\n  \"editor.tabSize\": 2,\n}\n";
    std::fs::write(&file, own).unwrap();

    assert_eq!(
        merge(&server).unwrap(),
        Vec::<PathBuf>::new(),
        "nothing made"
    );

    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("// mine"), "{text}");
    assert!(text.contains("\"editor.tabSize\": 2"), "{text}");
    assert!(text.contains("\"**/dist\": true"), "{text}");
    assert!(text.contains("\".puddle\": true"), "{text}");
    assert!(text.contains("\"**/.puddle/**\": true"), "{text}");
    merge(&server).unwrap();
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        text,
        "a second start changes nothing"
    );
}

#[test]
fn a_file_that_does_not_parse_is_left_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let server = code_server(dir.path());
    let file = path(&server);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "{ not json").unwrap();

    assert_eq!(merge(&server).unwrap(), Vec::<PathBuf>::new());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ not json");
}

#[cfg(unix)]
#[test]
fn a_settings_file_that_cannot_be_read_fails_the_merge_with_that_error() {
    let dir = tempfile::tempdir().unwrap();
    let server = code_server(dir.path());
    std::fs::create_dir_all(path(&server)).unwrap();

    let err = merge(&server).unwrap_err();

    assert_eq!(err.kind(), io::ErrorKind::IsADirectory, "{err}");
    assert!(path(&server).is_dir(), "the folder in its place stays");
}

#[test]
fn microsofts_server_reads_them_below_its_server_data() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("vscode-server");
    std::fs::create_dir_all(data.join("server-data")).unwrap();
    let server = EditorServer::microsoft(
        data.to_str().unwrap(),
        "/workspace",
        300,
        MicrosoftOptions {
            telemetry: false,
            auto_update: false,
        },
    );
    let file = data.join("server-data/data/Machine/settings.json");

    let made = merge(&server).unwrap();

    assert_eq!(
        made,
        vec![
            data.join("server-data/data"),
            data.join("server-data/data/Machine"),
            file.clone()
        ]
    );
    assert_eq!(
        settings(&file),
        serde_json::json!({
            "search.exclude": {".puddle": true},
            "files.watcherExclude": {"**/.puddle/**": true}
        })
    );
}
