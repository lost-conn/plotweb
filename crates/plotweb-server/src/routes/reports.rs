//! `/api/reports`: send a problem or an idea, and read one's own; `/api/reports/inbox`: all
//! of them, for the accounts `PLOTWEB_INBOX_ACCOUNTS` names. Session auth only. See
//! [`crate::reports`].

use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::request::Parts;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use plotweb_common::reports::{
    CreateReportRequest, ReportKind, ReportStatus, ReportsSummary, SeenReport, UpdateReportRequest,
};
use serde::Deserialize;
use serde_json::json;

use crate::auth::AuthSession;
use crate::client::Client;
use crate::reports::{self, Refused};
use crate::AppState;

/// Largest request body: the longest text, every character escaped.
pub const MAX_BODY: usize = 64 * 1024;

fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

fn store_error(what: &str, e: &sqlx::Error) -> Response {
    eprintln!("[reports] {what}: {e}");
    error(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong, please try again")
}

fn refused(what: &str, why: Refused) -> Response {
    match &why {
        Refused::Invalid(_) => error(StatusCode::BAD_REQUEST, &why.message()),
        Refused::TooMany => error(StatusCode::TOO_MANY_REQUESTS, &why.message()),
        Refused::NotFound => error(StatusCode::NOT_FOUND, "not found"),
        Refused::Store(e) => store_error(what, e),
    }
}

/// A signed-in inbox account. Anyone else signed in gets the 404 of a report that does not
/// exist, before the path, the query or the body is looked at.
pub struct InboxSession;

impl FromRequestParts<AppState> for InboxSession {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Response> {
        let AuthSession(user_id) = AuthSession::from_request_parts(parts, state)
            .await
            .map_err(IntoResponse::into_response)?;
        if state.inbox.contains(&user_id) {
            Ok(Self)
        } else {
            Err(refused("inbox", Refused::NotFound))
        }
    }
}

pub async fn create(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Client(client): Client,
    Json(req): Json<CreateReportRequest>,
) -> Response {
    match reports::create(&state.db, &user_id, req.kind, &req.text, &client).await {
        Ok(report) => (StatusCode::CREATED, Json(report)).into_response(),
        Err(why) => refused("create", why),
    }
}

pub async fn mine(State(state): State<AppState>, AuthSession(user_id): AuthSession) -> Response {
    match reports::mine(&state.db, &user_id).await {
        Ok(list) => Json(list).into_response(),
        Err(e) => store_error("list", &e),
    }
}

pub async fn seen(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Json(seen): Json<Vec<SeenReport>>,
) -> Response {
    match reports::mark_seen(&state.db, &user_id, &seen).await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => store_error("seen", &e),
    }
}

pub async fn summary(State(state): State<AppState>, AuthSession(user_id): AuthSession) -> Response {
    let read = async {
        let changed = reports::changed_count(&state.db, &user_id).await?;
        let inbox_new = if state.inbox.contains(&user_id) {
            Some(reports::new_count(&state.db).await?)
        } else {
            None
        };
        Ok::<_, sqlx::Error>(ReportsSummary { changed, inbox_new })
    };
    match read.await {
        Ok(summary) => Json(summary).into_response(),
        Err(e) => store_error("summary", &e),
    }
}

#[derive(Deserialize)]
pub struct InboxQuery {
    status: Option<ReportStatus>,
    kind: Option<ReportKind>,
    #[serde(default)]
    offset: i64,
}

pub async fn inbox(State(state): State<AppState>, _: InboxSession, Query(q): Query<InboxQuery>) -> Response {
    match reports::inbox(&state, q.status, q.kind, q.offset, reports::PAGE_MAX).await {
        Ok(page) => Json(page).into_response(),
        Err(e) => store_error("inbox", &e),
    }
}

pub async fn update(
    State(state): State<AppState>,
    _: InboxSession,
    Path(id): Path<String>,
    Json(req): Json<UpdateReportRequest>,
) -> Response {
    match reports::update(&state, &id, req.status, req.reply.as_deref()).await {
        Ok(report) => Json(report).into_response(),
        Err(why) => refused("update", why),
    }
}
