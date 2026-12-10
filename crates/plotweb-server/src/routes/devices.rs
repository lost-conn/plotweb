//! `GET /api/devices` / `DELETE /api/devices/{device_id}` — the devices the signed-in
//! account syncs from (phase P, P0). Recorded by [`crate::client::track`].
//!
//! Session auth only, and only ever the caller's own rows.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use plotweb_common::client::{DeviceInfo, DevicesResponse, CLIENT_SCHEMA};
use serde_json::json;
use sqlx::Row;
use tower_sessions::Session;

use crate::auth::AuthSession;
use crate::client::{legacy_device_id, session_key, Client, LEGACY_PREFIX};
use crate::AppState;

pub async fn list(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Client(client): Client,
    session: Session,
) -> Response {
    // Device writes run off the request path; let the ones in flight (this request's
    // own, typically) land first, so the list says what was just seen.
    state.devices.settle().await;
    let rows = sqlx::query(
        "SELECT device_id, platform, client_version, schema, user_agent, first_seen, last_seen \
         FROM client_devices WHERE user_id = ? ORDER BY last_seen DESC, device_id",
    )
    .bind(&user_id)
    .fetch_all(&state.db)
    .await;
    let rows = match rows {
        Ok(rows) => rows,
        Err(e) => {
            eprintln!("[devices] list {user_id}: {e}");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "could not list devices" })),
            )
                .into_response();
        }
    };

    // Which row is the one asking: its own id, or — for an older client — its session's
    // legacy row.
    let this = client
        .device
        .clone()
        .or_else(|| session_key(&session).map(|k| legacy_device_id(&k)));

    let devices = rows
        .into_iter()
        .map(|row| {
            let device_id: String = row.get("device_id");
            let schema = row.get::<i64, _>("schema").max(0) as u32;
            DeviceInfo {
                legacy: device_id.starts_with(LEGACY_PREFIX),
                this_device: this.as_deref() == Some(device_id.as_str()),
                needs_update: schema < CLIENT_SCHEMA,
                platform: row.get("platform"),
                client_version: row.get("client_version"),
                schema,
                user_agent: row.get("user_agent"),
                first_seen: row.get("first_seen"),
                last_seen: row.get("last_seen"),
                device_id,
            }
        })
        .collect();

    Json(DevicesResponse {
        current_schema: CLIENT_SCHEMA,
        devices,
    })
    .into_response()
}

/// Forget a device (one that is gone for good). If it is still in use its next request
/// records it again, so this can hide nothing for long.
pub async fn forget(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(device_id): Path<String>,
) -> Response {
    // A write still in flight would otherwise re-add the row just after it is deleted.
    state.devices.settle().await;
    let result = sqlx::query("DELETE FROM client_devices WHERE user_id = ? AND device_id = ?")
        .bind(&user_id)
        .bind(&device_id)
        .execute(&state.db)
        .await;
    match result {
        Ok(done) if done.rows_affected() > 0 => {
            state.devices.forget(&user_id, &device_id);
            Json(json!({ "ok": true })).into_response()
        }
        Ok(_) => (StatusCode::NOT_FOUND, Json(json!({ "error": "no such device" }))).into_response(),
        Err(e) => {
            eprintln!("[devices] forget {device_id}: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "could not forget the device" })),
            )
                .into_response()
        }
    }
}
