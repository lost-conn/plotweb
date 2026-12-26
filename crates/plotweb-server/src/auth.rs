use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use password_hash::SaltString;
use rand_core::{OsRng, RngCore};
use serde_json::json;
use sha2::{Digest, Sha256};
use tower_sessions::Session;

use crate::session_renewal::{Lease, LEASE_KEY};

pub(crate) const USER_ID_KEY: &str = "user_id";

pub fn hash_password(password: &str) -> Result<String, argon2::password_hash::Error> {
    let salt = SaltString::generate(&mut OsRng);
    let argon2 = Argon2::default();
    let hash = argon2.hash_password(password.as_bytes(), &salt)?;
    Ok(hash.to_string())
}

/// Generate a high-entropy password-reset token: 32 random bytes (256 bits) from
/// the OS CSPRNG, hex-encoded to a URL-safe 64-char string. This raw token is
/// only ever emailed — never stored (see [`hash_token`]).
pub fn generate_token() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// Deterministic SHA-256 (hex) of a reset token, for storage and lookup. The DB
/// holds only this hash, so a store leak can't be turned into a valid token.
pub fn hash_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    let parsed = match PasswordHash::new(hash) {
        Ok(h) => h,
        Err(_) => return false,
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

/// Sign `user_id` in on `session` (login, register). The session gets a new id first:
/// an id from before the sign-in (another account's, one an attacker planted, or the one a
/// sign-out still on its way names) never carries the account signed in now, and a late
/// sign-out for the session before cannot end this one. `remembered`: it is to outlive the
/// browser, and is renewed as such ([`crate::session_renewal`]).
pub async fn set_session_user(session: &Session, user_id: &str, remembered: bool) {
    if !remembered {
        session.set_expiry(Some(tower_sessions::Expiry::OnSessionEnd));
    }
    session.cycle_id().await.ok();
    session
        .insert(USER_ID_KEY, user_id.to_string())
        .await
        .ok();
    session.insert(LEASE_KEY, Lease::new(remembered)).await.ok();
}

/// End the session, if there is one. Returns whether a signed-in session was ended (the
/// sign-out's answer may then remove the browser's cookie: [`keep_session_cookie`]).
pub async fn clear_session(session: &Session) -> bool {
    let existed = session.get::<String>(USER_ID_KEY).await.ok().flatten().is_some();
    session.flush().await.ok();
    existed
}

/// On a response: this request ended the session its cookie named, so the cookie's
/// removal stands ([`keep_session_cookie`]).
#[derive(Clone, Copy, Debug)]
pub struct SessionEnded;

/// The session cookie's name (tower-sessions' default).
pub(crate) const SESSION_COOKIE: &str = "id";

/// Outside the session layer: an answer removes the browser's session cookie only if its
/// request ended a session ([`SessionEnded`], a sign-out).
///
/// tower-sessions removes the cookie from any answer whose request named a session that
/// does not exist (expired, deleted, or replaced at a sign-in: [`set_session_user`]). But
/// a request can be answered after the browser has signed in again: one on the wire in
/// another tab, a sign-out retried late. Its removal would then delete the *new* session's
/// cookie and sign that account out. A cookie naming no session is harmless (it reads as
/// signed out, and the next sign-in replaces it), so such a removal is dropped.
pub async fn keep_session_cookie(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let mut res = next.run(req).await;
    if res.extensions().get::<SessionEnded>().is_some() {
        return res;
    }
    let set_cookie = axum::http::header::SET_COOKIE;
    let all: Vec<_> = res.headers().get_all(&set_cookie).iter().cloned().collect();
    let kept: Vec<_> = all
        .iter()
        .filter(|v| !v.to_str().is_ok_and(removes_session_cookie))
        .cloned()
        .collect();
    if kept.len() != all.len() {
        res.headers_mut().remove(&set_cookie);
        for value in kept {
            res.headers_mut().append(&set_cookie, value);
        }
    }
    res
}

/// Whether a `Set-Cookie` value removes the session cookie.
fn removes_session_cookie(value: &str) -> bool {
    let Ok(cookie) = tower_sessions::cookie::Cookie::parse(value) else {
        return false;
    };
    cookie.name() == SESSION_COOKIE
        && (cookie.value().is_empty()
            || cookie.max_age().is_some_and(|age| age.is_zero() || age.is_negative()))
}

/// Extractor that requires an authenticated user, returning their user_id.
pub struct AuthSession(pub String);

impl IntoResponse for AuthError {
    fn into_response(self) -> Response {
        let body = json!({ "error": "unauthorized" });
        (StatusCode::UNAUTHORIZED, axum::Json(body)).into_response()
    }
}

pub struct AuthError;

impl<S: Send + Sync> FromRequestParts<S> for AuthSession {
    type Rejection = AuthError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let session = parts.extensions.get::<Session>().ok_or(AuthError)?;
        let user_id: String = session.get(USER_ID_KEY).await.ok().flatten().ok_or(AuthError)?;
        Ok(AuthSession(user_id))
    }
}

#[cfg(test)]
mod session_cookie_tests {
    use super::removes_session_cookie;

    #[test]
    fn only_the_session_cookies_removal_is_one() {
        assert!(removes_session_cookie("id=; Path=/; Max-Age=0; Expires=Thu, 01 Jan 1970 00:00:00 GMT"));
        assert!(!removes_session_cookie("id=abc; Path=/; Max-Age=2592000; SameSite=Lax"));
        assert!(!removes_session_cookie("other=; Max-Age=0"));
        assert!(!removes_session_cookie("garbage"));
    }
}
