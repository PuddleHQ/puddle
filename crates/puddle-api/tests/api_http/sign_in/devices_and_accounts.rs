// SPDX-License-Identifier: AGPL-3.0-or-later
//! Devices, password changes, invites, sign-in methods and plain users.

use super::*;

#[tokio::test]
async fn devices_are_listed_and_revoked_and_a_revoked_one_is_out_everywhere() {
    let site = site().await;
    let one = site.setup().await;
    let two = site.sign_in("Tijs", password()).await;
    let (access_one, access_two) = (access_token(&one), access_token(&two));
    let (refresh_one, _) = set_cookie(&one);
    let list = site
        .send("GET", "/api/devices", &Req::bearer(&access_two), None)
        .await;
    assert_eq!(list.status, 200, "{list:?}");
    let devices = list.json()["devices"].as_array().unwrap().clone();
    assert_eq!(devices.len(), 2);
    let current: Vec<&Value> = devices.iter().filter(|d| d["current"] == true).collect();
    assert_eq!(current.len(), 1);
    assert_eq!(current[0]["id"], two.json()["device"]["id"]);
    for device in &devices {
        let mut keys: Vec<&str> = device
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "created_at",
                "current",
                "expires_at",
                "id",
                "last_seen_at",
                "name"
            ]
        );
    }
    // Device two signs device one out.
    let id_one = one.json()["device"]["id"].as_i64().unwrap();
    let revoke = site
        .send(
            "DELETE",
            &format!("/api/devices/{id_one}"),
            &Req::bearer(&access_two),
            None,
        )
        .await;
    assert_eq!(revoke.status, 204, "{revoke:?}");
    let dead = site
        .send("GET", "/api/pending", &Req::bearer(&access_one), None)
        .await;
    assert_eq!(dead.status, 401, "{dead:?}");
    let refresh = site
        .send(
            "POST",
            "/api/auth/refresh",
            &Req::page().cookie(&format!("{COOKIE}={refresh_one}")),
            None,
        )
        .await;
    assert_eq!(refresh.status, 401);
    // Device two carries on, and a device that is gone answers as one that never was.
    let alive = site
        .send("GET", "/api/pending", &Req::bearer(&access_two), None)
        .await;
    assert_eq!(alive.status, 200);
    for id in [id_one.to_string(), "9999".to_owned()] {
        let missing = site
            .send(
                "DELETE",
                &format!("/api/devices/{id}"),
                &Req::bearer(&access_two),
                None,
            )
            .await;
        assert_eq!(missing.status, 404, "{id}: {missing:?}");
    }
    let not_a_number = site
        .send(
            "DELETE",
            "/api/devices/abc",
            &Req::bearer(&access_two),
            None,
        )
        .await;
    assert_eq!(not_a_number.status, 400);
    assert_eq!(
        not_a_number.json()["error"],
        "bad_request",
        "an error body, not axum's plain text: {not_a_number:?}"
    );
    site.running.shutdown().await;
}

/// An open event stream of a device ends when that device is revoked.
#[tokio::test]
async fn revoking_a_device_ends_its_open_event_stream() {
    let site = site().await;
    let one = site.setup().await;
    let two = site.sign_in("Tijs", password()).await;
    let request = head(
        "GET",
        "/api/events",
        &Req::bearer(&access_token(&one)),
        None,
    )
    .replace("Connection: close\r\n", "Accept: text/event-stream\r\n");
    let mut tcp = TcpStream::connect(site.addr).await.unwrap();
    tcp.write_all(request.as_bytes()).await.unwrap();
    let mut seen = String::new();
    let mut chunk = [0u8; 2048];
    tokio::time::timeout(STEP, async {
        while !seen.contains("\r\n\r\n") {
            let n = tcp.read(&mut chunk).await.unwrap();
            assert!(n > 0, "closed early: {seen}");
            seen.push_str(&String::from_utf8_lossy(&chunk[..n]));
        }
    })
    .await
    .unwrap();
    assert!(seen.starts_with("HTTP/1.1 200"), "{seen}");
    let id = one.json()["device"]["id"].as_i64().unwrap();
    let revoke = site
        .send(
            "DELETE",
            &format!("/api/devices/{id}"),
            &Req::bearer(&access_token(&two)),
            None,
        )
        .await;
    assert_eq!(revoke.status, 204);
    // The body ends with the last chunk (the connection itself is kept alive).
    let closed = tokio::time::timeout(STEP, async {
        while !seen.ends_with("0\r\n\r\n") {
            let n = tcp.read(&mut chunk).await.unwrap();
            if n == 0 {
                break;
            }
            seen.push_str(&String::from_utf8_lossy(&chunk[..n]));
        }
    })
    .await;
    assert!(
        closed.is_ok(),
        "the stream is still open after the revoke: {seen}"
    );
    site.running.shutdown().await;
}

#[tokio::test]
async fn signing_out_clears_the_cookie_and_revokes_the_device() {
    let site = site().await;
    let granted = site.setup().await;
    let (refresh, _) = set_cookie(&granted);
    let cookie = format!("{COOKIE}={refresh}");
    let out = site
        .send(
            "POST",
            "/api/auth/sign-out",
            &Req::page().cookie(&cookie),
            None,
        )
        .await;
    assert_eq!(out.status, 204, "{out:?}");
    assert!(out.header("set-cookie").unwrap().contains("Max-Age=0"));
    let after = site
        .send(
            "GET",
            "/api/pending",
            &Req::bearer(&access_token(&granted)),
            None,
        )
        .await;
    assert_eq!(after.status, 401);
    // Signing out when not signed in is fine.
    let again = site
        .send("POST", "/api/auth/sign-out", &Req::page(), None)
        .await;
    assert_eq!(again.status, 204);
    site.running.shutdown().await;
}

#[tokio::test]
async fn the_password_changes_with_the_current_one_and_not_from_the_desktop() {
    let site = site().await;
    let granted = site.setup().await;
    let other = site.sign_in("Tijs", password()).await;
    let access = access_token(&granted);
    let body = json!({"current": password(), "new": pw("a brand new password")});
    let host = site.loopback_host();
    let desktop = site
        .send(
            "PUT",
            "/api/auth/password",
            &Req::bearer(&site.install_token).on(&host),
            Some(&body),
        )
        .await;
    assert_eq!(desktop.status, 403, "{desktop:?}");
    let wrong = site
        .send(
            "PUT",
            "/api/auth/password",
            &Req::bearer(&access),
            Some(&json!({"current": pw("not the password!"), "new": pw("a brand new password")})),
        )
        .await;
    assert_eq!(wrong.status, 401, "{wrong:?}");
    let changed = site
        .send(
            "PUT",
            "/api/auth/password",
            &Req::bearer(&access),
            Some(&body),
        )
        .await;
    assert_eq!(changed.status, 204, "{changed:?}");
    let kept = site
        .send("GET", "/api/devices", &Req::bearer(&access), None)
        .await;
    assert_eq!(kept.status, 200);
    let gone = site
        .send(
            "GET",
            "/api/devices",
            &Req::bearer(&access_token(&other)),
            None,
        )
        .await;
    assert_eq!(gone.status, 401);
    assert_eq!(site.sign_in("Tijs", password()).await.status, 401);
    assert_eq!(
        site.sign_in("Tijs", pw("a brand new password"))
            .await
            .status,
        200
    );
    site.running.shutdown().await;
}

#[tokio::test]
async fn an_invite_from_the_server_sets_a_password_and_works_once() {
    let site = site().await;
    let granted = site.setup().await;
    let access = access_token(&granted);
    let invite = site.reset("tijs");

    // Everything signed in is out, though the server was never told.
    let out = site
        .send("GET", "/api/pending", &Req::bearer(&access), None)
        .await;
    assert_eq!(out.status, 401, "{out:?}");
    assert_eq!(site.sign_in("Tijs", password()).await.status, 401);
    let status = site
        .send("GET", "/api/auth/status", &Req::default(), None)
        .await;
    assert_eq!(
        status.json()["setup_open"],
        false,
        "a reset never reopens setup"
    );

    let body = json!({"secret": invite.secret.as_str(), "password": pw("brand new long password")});
    let no_origin = site
        .send("POST", "/api/auth/invite", &Req::default(), Some(&body))
        .await;
    assert_eq!(no_origin.status, 403);
    let used = site
        .send("POST", "/api/auth/invite", &Req::page(), Some(&body))
        .await;
    assert_eq!(used.status, 200, "{used:?}");
    assert!(used.header("set-cookie").is_some());
    let twice = site
        .send("POST", "/api/auth/invite", &Req::page(), Some(&body))
        .await;
    assert_eq!(twice.status, 401, "{twice:?}");
    assert_eq!(
        site.sign_in("Tijs", pw("brand new long password"))
            .await
            .status,
        200
    );
    site.running.shutdown().await;
}

#[tokio::test]
async fn the_owner_changes_the_sign_in_methods_and_the_last_one_stays_on() {
    let site = site().await;
    let granted = site.setup().await;
    let access = access_token(&granted);
    let read = site
        .send("GET", "/api/auth/methods", &Req::bearer(&access), None)
        .await;
    assert_eq!(
        read.json(),
        json!({"methods": [{"method": "password", "enabled": true}]})
    );
    let off = site
        .send(
            "PUT",
            "/api/auth/methods",
            &Req::bearer(&access),
            Some(&json!({"method": "password", "enabled": false})),
        )
        .await;
    assert_eq!(off.status, 422, "{off:?}");
    let missing = site
        .send(
            "PUT",
            "/api/auth/methods",
            &Req::bearer(&access),
            Some(&json!({"method": "passkey", "enabled": true})),
        )
        .await;
    assert_eq!(missing.status, 422);

    // With a second method, passwords can go off and nobody signs in with one.
    site.store
        .register_sign_in_method(puddle_store::SignInMethod::Passkey)
        .unwrap();
    let off = site
        .send(
            "PUT",
            "/api/auth/methods",
            &Req::bearer(&access),
            Some(&json!({"method": "password", "enabled": false})),
        )
        .await;
    assert_eq!(off.status, 200, "{off:?}");
    assert_eq!(
        site.send("GET", "/api/auth/status", &Req::default(), None)
            .await
            .json()["password_login"],
        false
    );
    let refused = site.sign_in("Tijs", password()).await;
    assert_eq!(refused.status, 403, "{refused:?}");
    site.running.shutdown().await;
}

#[tokio::test]
async fn a_plain_user_signs_in_when_several_users_are_on_and_is_not_the_owner() {
    let site = site_with(true).await;
    let owner = site.setup().await;
    site.store.add_user(&UserName::new("ann").unwrap()).unwrap();
    let invite = site.reset("ann");
    let joined = site
        .send(
            "POST",
            "/api/auth/invite",
            &Req::page(),
            Some(&json!({"secret": invite.secret.as_str(), "password": pw("ann's long password"), "device_name": "ann's phone"})),
        )
        .await;
    assert_eq!(joined.status, 200, "{joined:?}");
    assert_eq!(joined.json()["user"]["role"], "user");
    let ann = access_token(&joined);

    // Her devices are hers; the owner's are not hers to see or to revoke.
    let mine = site
        .send("GET", "/api/devices", &Req::bearer(&ann), None)
        .await;
    let devices = mine.json()["devices"].as_array().unwrap().clone();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0]["name"], "ann's phone");
    let owners_id = owner.json()["device"]["id"].as_i64().unwrap();
    let revoke = site
        .send(
            "DELETE",
            &format!("/api/devices/{owners_id}"),
            &Req::bearer(&ann),
            None,
        )
        .await;
    assert_eq!(revoke.status, 404, "{revoke:?}");
    assert_eq!(
        site.send(
            "GET",
            "/api/devices",
            &Req::bearer(&access_token(&owner)),
            None
        )
        .await
        .status,
        200
    );
    // And none of the install's own settings.
    for (method, path, body) in [
        ("GET", "/api/auth/methods", None),
        (
            "PUT",
            "/api/auth/methods",
            Some(json!({"method": "password", "enabled": true})),
        ),
        ("GET", "/api/settings", None),
        ("POST", "/api/backup", None),
        ("POST", "/api/logs/bundle", None),
        ("POST", "/api/restore/preview", None),
        (
            "POST",
            "/api/restore/apply",
            Some(json!({"staging_id": "0", "mode": "add"})),
        ),
        ("GET", "/api/restore/result", None),
        ("DELETE", "/api/restore/result", None),
        ("GET", "/api/safety-copies", None),
        ("DELETE", "/api/safety-copies/20231001T000000Z", None),
    ] {
        let reply = site
            .send(method, path, &Req::bearer(&ann), body.as_ref())
            .await;
        assert_eq!(reply.status, 403, "{method} {path}: {reply:?}");
        assert_eq!(reply.error(), "forbidden");
    }
    site.running.shutdown().await;
}
