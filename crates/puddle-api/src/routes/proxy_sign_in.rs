// SPDX-License-Identifier: AGPL-3.0-or-later
//! The proxy sign-ins: a user name and password for a company proxy that asks for Basic. The
//! password goes in and never comes out; the list names proxies and users only. Also the user's
//! answers to signing in with their own account to a proxy the network announced.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use puddle_upstream::ProxyAddr;

use crate::extract::Path;
use crate::routes::AppState;
use puddle_services::error::ApiErrorBody;
use puddle_services::error::{ApiError, blocking};
use puddle_services::wire::{
    ProxySignInAnswerRequest, ProxySignInAnswerView, ProxySignInList, ProxySignInQuestions,
    ProxySignInRequest,
};
use puddle_settings::{ProxySignInAnswer, UnixMillis};
use puddle_types::{Event, EventSink as _};

use crate::routes::settings::load_global;

fn proxy_addr(text: &str) -> Result<ProxyAddr, ApiError> {
    ProxyAddr::parse(text).map_err(|_| {
        ApiError::invalid("the proxy must be a host name and port such as proxy.example.com:8080")
    })
}

/// The proxies Puddle holds a sign-in for, with the user name of each. Never a password.
#[utoipa::path(
    get,
    path = "/api/proxy-sign-ins",
    tag = "network",
    responses((status = OK, description = "the stored sign-ins", body = ProxySignInList))
)]
pub(crate) async fn list_proxy_sign_ins(
    State(state): State<AppState>,
) -> Result<Json<ProxySignInList>, ApiError> {
    let sign_ins = blocking(move || Ok(state.proxy_sign_ins.list())).await?;
    Ok(Json(ProxySignInList { sign_ins }))
}

/// Stores a user name and password for a proxy, replacing an earlier one. The password is kept in
/// the operating system's credential store under Puddle's own name; the next connection that
/// asks for Basic uses it, after the Windows sign-in.
#[utoipa::path(
    put,
    path = "/api/proxy-sign-ins",
    tag = "network",
    request_body = ProxySignInRequest,
    responses(
        (status = OK, description = "stored; the sign-ins now", body = ProxySignInList),
        (status = UNPROCESSABLE_ENTITY, description = "the proxy, user name or password is not usable", body = ApiErrorBody),
        (status = SERVICE_UNAVAILABLE, description = "the credential store did not answer, or this build has no proxy sign-in", body = ApiErrorBody)
    )
)]
pub(crate) async fn put_proxy_sign_in(
    State(state): State<AppState>,
    crate::extract::SecretJson(body): crate::extract::SecretJson<ProxySignInRequest>,
) -> Result<Json<ProxySignInList>, ApiError> {
    let proxy = proxy_addr(&body.proxy)?;
    blocking(move || {
        state
            .proxy_sign_ins
            .set(&proxy, &body.user, body.password.0.expose())?;
        Ok(ProxySignInList {
            sign_ins: state.proxy_sign_ins.list(),
        })
    })
    .await
    .map(Json)
}

/// Forgets the sign-in for a proxy. One that is not stored is fine.
#[utoipa::path(
    delete,
    path = "/api/proxy-sign-ins/{proxy}",
    tag = "network",
    params(("proxy" = String, Path, description = "the proxy as host:port")),
    responses(
        (status = NO_CONTENT, description = "no sign-in is stored for the proxy now"),
        (status = UNPROCESSABLE_ENTITY, description = "not a proxy address", body = ApiErrorBody),
        (status = SERVICE_UNAVAILABLE, description = "the credential store did not answer", body = ApiErrorBody)
    )
)]
pub(crate) async fn delete_proxy_sign_in(
    State(state): State<AppState>,
    Path(proxy): Path<String>,
) -> Result<StatusCode, ApiError> {
    let proxy = proxy_addr(&proxy)?;
    blocking(move || Ok(state.proxy_sign_ins.remove(&proxy)?)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The proxy host in a path: `host` or `host:port` (the port is dropped, an answer covers every
/// port of the host), lower case.
fn proxy_host(text: &str) -> Result<String, ApiError> {
    ProxyAddr::parse(text)
        .map(|proxy| proxy.host().to_owned())
        .map_err(|_| ApiError::invalid("the proxy must be a host name such as proxy.example.com"))
}

/// The questions and the answers kept, for the replies of the three routes.
async fn questions(state: AppState) -> Result<ProxySignInQuestions, ApiError> {
    let _lock = state.settings.lock().await;
    blocking(move || {
        let global = load_global(state.settings.as_ref())?;
        let answers = global
            .settings
            .consents
            .proxy_sign_in
            .iter()
            .map(|(host, answer)| ProxySignInAnswerView {
                host: host.clone(),
                allow: answer.allow,
                at: answer.at.0,
            })
            .collect();
        Ok(ProxySignInQuestions {
            waiting: state.proxy_sign_ins.questions(),
            answers,
        })
    })
    .await
}

/// Changes the answer kept for `host` in the settings with `change`, then hands the chain the
/// same change with `apply` and tells the event streams.
async fn change_answer(
    state: &AppState,
    host: String,
    change: impl FnOnce(&mut std::collections::BTreeMap<String, ProxySignInAnswer>, String)
    + Send
    + 'static,
    apply: impl FnOnce(&dyn puddle_services::proxy_sign_in::ProxySignInService) + Send + 'static,
) -> Result<(), ApiError> {
    let lock = state.settings.lock().await;
    let inner = state.clone();
    blocking(move || {
        let repo = inner.settings.as_ref();
        let mut loaded = load_global(repo)?;
        change(&mut loaded.settings.consents.proxy_sign_in, host);
        repo.save_global(loaded.settings.to_document()?)?;
        // Only once the answer is kept: a save that failed leaves the chain as it was.
        apply(inner.proxy_sign_ins.as_ref());
        Ok(())
    })
    .await?;
    drop(lock);
    state.events.emit(Event::ProxySignInAnswersChanged {});
    Ok(())
}

/// The proxies the network announced (WPAD) that asked for a sign-in and wait for the user's
/// answer, and the answers kept. Until a proxy is allowed nothing identifying the user is sent to
/// it, and a connection through it is refused (`502`, `x-puddle-blocked-by: upstream-auth`). A
/// proxy named by the settings or policy, or inside the machine's own DNS suffix, is never asked
/// about.
#[utoipa::path(
    get,
    path = "/api/proxy-sign-in-questions",
    tag = "network",
    responses(
        (status = OK, description = "the waiting proxies and the answers", body = ProxySignInQuestions),
        (status = CONFLICT, description = "written by a newer Puddle (newer_settings), or damaged (settings_unreadable)", body = ApiErrorBody)
    )
)]
pub(crate) async fn list_proxy_sign_in_questions(
    State(state): State<AppState>,
) -> Result<Json<ProxySignInQuestions>, ApiError> {
    questions(state).await.map(Json)
}

/// Answers "sign in to the proxy `host` with your Windows account?" for every port of the host.
/// The answer is kept in the settings and used at once: allowed, the next connection signs in;
/// denied, connections through it stay refused and it is not asked about again.
#[utoipa::path(
    put,
    path = "/api/proxy-sign-in-questions/{host}",
    tag = "network",
    params(("host" = String, Path, description = "the proxy host (a port is ignored)")),
    request_body = ProxySignInAnswerRequest,
    responses(
        (status = OK, description = "kept; the questions and answers now", body = ProxySignInQuestions),
        (status = CONFLICT, description = "written by a newer Puddle (newer_settings), or damaged (settings_unreadable)", body = ApiErrorBody),
        (status = UNPROCESSABLE_ENTITY, description = "not a proxy host", body = ApiErrorBody)
    )
)]
pub(crate) async fn answer_proxy_sign_in(
    State(state): State<AppState>,
    Path(host): Path<String>,
    crate::extract::Json(body): crate::extract::Json<ProxySignInAnswerRequest>,
) -> Result<Json<ProxySignInQuestions>, ApiError> {
    let host = proxy_host(&host)?;
    let at = UnixMillis(state.clock.now_ms());
    let allow = body.allow;
    tracing::info!(%host, allow, "proxy sign-in answered");
    let apply_host = host.clone();
    change_answer(
        &state,
        host,
        move |answers, host| {
            answers.insert(host, ProxySignInAnswer { allow, at });
        },
        move |service| service.answer(&apply_host, allow),
    )
    .await?;
    questions(state).await.map(Json)
}

/// Removes the answer for the proxy host `host`: its next sign-in asks again. One with no answer
/// is fine.
#[utoipa::path(
    delete,
    path = "/api/proxy-sign-in-questions/{host}",
    tag = "network",
    params(("host" = String, Path, description = "the proxy host (a port is ignored)")),
    responses(
        (status = OK, description = "removed; the questions and answers now", body = ProxySignInQuestions),
        (status = CONFLICT, description = "written by a newer Puddle (newer_settings), or damaged (settings_unreadable)", body = ApiErrorBody),
        (status = UNPROCESSABLE_ENTITY, description = "not a proxy host", body = ApiErrorBody)
    )
)]
pub(crate) async fn forget_proxy_sign_in(
    State(state): State<AppState>,
    Path(host): Path<String>,
) -> Result<Json<ProxySignInQuestions>, ApiError> {
    let host = proxy_host(&host)?;
    tracing::info!(%host, "proxy sign-in answer removed");
    let apply_host = host.clone();
    change_answer(
        &state,
        host,
        |answers, host| {
            answers.remove(&host);
        },
        move |service| service.forget(&apply_host),
    )
    .await?;
    questions(state).await.map(Json)
}
