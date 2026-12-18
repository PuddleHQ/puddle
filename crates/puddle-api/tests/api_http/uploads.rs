// SPDX-License-Identifier: AGPL-3.0-or-later
//! `POST /api/workspaces/{id}/uploads/{name}` over real HTTP: the file lands, a taken name is
//! numbered, a bad name or a stopped workspace is refused, and no token is a 401.

use puddle_types::WorkspaceId;
use serde_json::json;

use crate::common::{Api, raw, start};

const REPO: &str = "https://github.com/acme/api.git";

async fn workspace(api: &Api, name: &str) {
    let reply = api
        .send(
            "POST",
            "/api/workspaces",
            Some(&json!({"name": name, "repositories": [{"url": REPO}]})),
        )
        .await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    api.workspaces.idle().await;
}

#[tokio::test]
async fn a_file_lands_in_the_default_folder_and_a_taken_name_is_numbered() {
    let api = start().await;
    workspace(&api, "shop").await;
    let first = api
        .send_file("POST", "/api/workspaces/shop/uploads/notes.txt", b"one")
        .await;
    assert_eq!(first.status, 201, "{}", first.body);
    assert_eq!(first.json()["path"], "/workspace/uploads/notes.txt");
    let second = api
        .send_file("POST", "/api/workspaces/shop/uploads/notes.txt", b"two")
        .await;
    assert_eq!(second.status, 201, "{}", second.body);
    assert_eq!(second.json()["path"], "/workspace/uploads/notes (1).txt");
    let files = api.uploads.files();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].2, b"one");
    assert_eq!(files[1].2, b"two");
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_folder_in_the_query_and_a_name_with_spaces_work() {
    let api = start().await;
    workspace(&api, "shop").await;
    let reply = api
        .send_file(
            "POST",
            "/api/workspaces/shop/uploads/my%20file.png?folder=/workspace/shop/assets",
            b"png",
        )
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    assert_eq!(reply.json()["path"], "/workspace/shop/assets/my file.png");
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_name_that_is_a_path_is_refused_and_nothing_is_stored() {
    let api = start().await;
    workspace(&api, "shop").await;
    let reply = api
        .send_file("POST", "/api/workspaces/shop/uploads/..%2Fetc", b"x")
        .await;
    assert_eq!(reply.status, 422, "{}", reply.body);
    assert_eq!(reply.error(), "invalid");
    assert_eq!(api.uploads.files().len(), 0);
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_stopped_workspace_refuses_with_a_409() {
    let api = start().await;
    workspace(&api, "shop").await;
    api.uploads.stop(&WorkspaceId::new("shop").unwrap());
    let reply = api
        .send_file("POST", "/api/workspaces/shop/uploads/a.txt", b"x")
        .await;
    assert_eq!(reply.status, 409, "{}", reply.body);
    assert_eq!(reply.error(), "conflict");
    api.running.shutdown().await;
}

#[tokio::test]
async fn an_unknown_workspace_is_a_404() {
    let api = start().await;
    let reply = api
        .send_file("POST", "/api/workspaces/nobody/uploads/a.txt", b"x")
        .await;
    assert_eq!(reply.status, 404, "{}", reply.body);
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_request_without_the_token_is_a_401_and_one_without_a_length_a_411() {
    let api = start().await;
    workspace(&api, "shop").await;
    let head = format!(
        "POST /api/workspaces/shop/uploads/a.txt HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nContent-Length: 1\r\n\r\nx",
        api.host()
    );
    assert_eq!(raw(api.addr, head.as_bytes()).await.status, 401);
    let chunked = format!(
        "POST /api/workspaces/shop/uploads/a.txt HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nConnection: close\r\nTransfer-Encoding: chunked\r\n\r\n1\r\nx\r\n0\r\n\r\n",
        api.host(),
        api.token
    );
    assert_eq!(raw(api.addr, chunked.as_bytes()).await.status, 411);
    assert_eq!(api.uploads.files().len(), 0);
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_body_far_above_the_usual_limit_goes_through() {
    let api = start().await;
    workspace(&api, "shop").await;
    let body = vec![7u8; 3 * 1024 * 1024];
    let reply = api
        .send_file("POST", "/api/workspaces/shop/uploads/big.bin", &body)
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    assert_eq!(api.uploads.files()[0].2.len(), body.len());
    api.running.shutdown().await;
}

#[tokio::test]
async fn an_upload_that_stops_arriving_is_a_408_and_stores_nothing() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let api = start().await;
    workspace(&api, "shop").await;
    let head = format!(
        "POST /api/workspaces/shop/uploads/slow.bin HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nConnection: close\r\nContent-Length: 10\r\n\r\nabc",
        api.host(),
        api.token
    );
    let mut stream = tokio::net::TcpStream::connect(api.addr).await.unwrap();
    stream.write_all(head.as_bytes()).await.unwrap();
    // The handler has read the three bytes and waits for the rest.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    tokio::time::pause();
    // Past the minute an upload may go silent for.
    tokio::time::advance(std::time::Duration::from_secs(61)).await;
    tokio::time::resume();
    let mut bytes = Vec::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(20),
        stream.read_to_end(&mut bytes),
    )
    .await
    .expect("a reply")
    .unwrap();
    let reply = crate::common::parse(&bytes);
    assert_eq!(reply.status, 408, "{}", reply.body);
    assert_eq!(reply.error(), "unavailable");
    assert_eq!(api.uploads.files().len(), 0);
    api.running.shutdown().await;
}
