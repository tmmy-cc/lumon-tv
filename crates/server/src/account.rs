//! The Jellyfin account: sign in with a user name and password (which creates an access token) or with an
//! access token made in the Jellyfin dashboard. The token is kept in the settings file; the password is
//! sent to the Jellyfin server once and kept nowhere. Nothing here logs a password or a token.

use crate::settings::Credentials;
use crate::App;
use axum::{extract::State, http::StatusCode, Json};
use jellyfin::{Library, Session};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
pub struct Login {
    pub url: String,
    pub username: String,
    pub password: String,
}

#[derive(Deserialize)]
pub struct TokenLogin {
    pub url: String,
    pub token: String,
    /// For an API key, which user it acts as.
    #[serde(default)]
    pub username: Option<String>,
}

fn view(app: &App) -> Value {
    let credentials = app.credentials.read().unwrap();
    json!({
        "signedIn": app.client.read().unwrap().is_some(),
        "url": credentials.as_ref().map(|c| c.url.clone()),
        "user": credentials.as_ref().map(|c| c.user_name.clone()),
    })
}

pub async fn status(State(app): State<App>) -> Json<Value> {
    Json(view(&app))
}

/// Makes the session the account of this box: the client is replaced, the library of an earlier account is
/// dropped and the sync loop wakes up.
fn adopt(app: &App, url: &str, session: Session) -> Result<(), StatusCode> {
    let url = jellyfin::normalize_url(url);
    let changed = app.credentials.read().unwrap().as_ref().map(|c| (c.url.as_str(), c.user_id.as_str()) != (url.as_str(), session.user_id.as_str())).unwrap_or(true);
    let credentials = Credentials { url, token: session.token, user_id: session.user_id, user_name: session.user_name, token_user: Some(session.token_user) };
    *app.client.write().unwrap() = Some(credentials.client());
    *app.credentials.write().unwrap() = Some(credentials);
    if changed {
        *app.library.write().unwrap() = Library::from_items(Vec::new());
    }
    app.persist().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    app.resync.notify_one();
    Ok(())
}

fn failure(error: jellyfin::Error) -> (StatusCode, Json<Value>) {
    let message = error.to_string();
    let status = if message.contains("refused") { StatusCode::UNAUTHORIZED } else { StatusCode::BAD_GATEWAY };
    (status, Json(json!({ "error": message })))
}

pub async fn login(State(app): State<App>, Json(login): Json<Login>) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let url = login.url.clone();
    let session = tokio::task::spawn_blocking(move || jellyfin::authenticate(&login.url, &login.username, &login.password))
        .await
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "internal error" }))))?
        .map_err(failure)?;
    adopt(&app, &url, session).map_err(|s| (s, Json(json!({ "error": "the settings file could not be written" }))))?;
    Ok(Json(view(&app)))
}

pub async fn token(State(app): State<App>, Json(login): Json<TokenLogin>) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let url = login.url.clone();
    let session = tokio::task::spawn_blocking(move || jellyfin::identify(&login.url, &login.token, login.username.as_deref()))
        .await
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "internal error" }))))?
        .map_err(failure)?;
    adopt(&app, &url, session).map_err(|s| (s, Json(json!({ "error": "the settings file could not be written" }))))?;
    Ok(Json(view(&app)))
}

pub async fn logout(State(app): State<App>) -> Result<Json<Value>, StatusCode> {
    *app.client.write().unwrap() = None;
    *app.credentials.write().unwrap() = None;
    app.persist().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(view(&app)))
}

#[cfg(test)]
mod tests {
    use crate::tests::{fixture_app, get_json, post_json};
    use crate::{router, settings::Stored};
    use axum::http::StatusCode;
    use std::io::{Read, Write};

    /// A Jellyfin that answers `count` requests with the same status and body.
    fn jellyfin(count: usize, status: &'static str, body: &'static str) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for _ in 0..count {
                let (mut stream, _) = listener.accept().unwrap();
                let mut received = Vec::new();
                let mut buf = [0u8; 4096];
                loop {
                    let n = stream.read(&mut buf).unwrap();
                    received.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&received).to_string();
                    if let Some(end) = text.find("\r\n\r\n") {
                        let length = text[..end].to_lowercase().lines().find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap())).unwrap_or(0);
                        if received.len() >= end + 4 + length || n == 0 {
                            break;
                        }
                    }
                }
                let _ = stream.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
            }
        });
        url
    }

    fn temp_file(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("lumon-{name}-{}.json", std::process::id()))
    }

    #[tokio::test]
    async fn signing_in_stores_the_token_in_the_settings_file_and_never_returns_it() {
        let url = jellyfin(1, "200 OK", r#"{"AccessToken":"TOKEN-1","User":{"Id":"u1","Name":"thomas"}}"#);
        let path = temp_file("account");
        let mut state = fixture_app(None);
        state.settings_path = Some(path.clone());
        let app = router(state.clone(), &std::env::temp_dir());
        assert_eq!(get_json(app.clone(), "/api/jellyfin").await["signedIn"], false);

        let body = format!(r#"{{"url":"{url}","username":"thomas","password":"hunter2"}}"#);
        let (status, json) = post_json(app.clone(), "/api/jellyfin/login", &body).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!((json["signedIn"].clone(), json["user"].clone()), (true.into(), "thomas".into()));
        assert!(!json.to_string().contains("TOKEN-1") && !json.to_string().contains("hunter2"));
        assert!(!get_json(app.clone(), "/api/jellyfin").await.to_string().contains("TOKEN-1"));
        assert!(!get_json(app.clone(), "/api/settings").await.to_string().contains("TOKEN-1"), "the settings API does not carry the token");

        let stored = Stored::load(&path);
        let account = stored.jellyfin.expect("the account is in the file");
        assert_eq!((account.token.as_str(), account.user_id.as_str(), account.url.as_str()), ("TOKEN-1", "u1", url.as_str()));
        assert!(!std::fs::read_to_string(&path).unwrap().contains("hunter2"), "the password is not stored");
        assert!(state.client.read().unwrap().is_some(), "the sync and playback use the new account");
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn a_wrong_password_is_unauthorized_and_changes_nothing() {
        let url = jellyfin(1, "401 Unauthorized", "{}");
        let state = fixture_app(None);
        let app = router(state.clone(), &std::env::temp_dir());
        let body = format!(r#"{{"url":"{url}","username":"thomas","password":"nope"}}"#);
        let (status, json) = post_json(app, "/api/jellyfin/login", &body).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(json["error"].as_str().unwrap().contains("refused") && !json.to_string().contains("nope"));
        assert!(state.client.read().unwrap().is_none() && state.credentials.read().unwrap().is_none());
    }

    #[tokio::test]
    async fn an_access_token_is_checked_and_kept_and_signing_out_forgets_it() {
        let url = jellyfin(1, "200 OK", r#"{"Id":"u7","Name":"api"}"#);
        let path = temp_file("token");
        let mut state = fixture_app(None);
        state.settings_path = Some(path.clone());
        let app = router(state, &std::env::temp_dir());
        let (status, json) = post_json(app.clone(), "/api/jellyfin/token", &format!(r#"{{"url":"{url}","token":"KEY"}}"#)).await;
        assert_eq!((status, json["user"].clone()), (StatusCode::OK, "api".into()));
        assert_eq!(Stored::load(&path).jellyfin.unwrap().token, "KEY");
        let (_, out) = post_json(app, "/api/jellyfin/logout", "").await;
        assert_eq!(out["signedIn"], false);
        assert!(Stored::load(&path).jellyfin.is_none());
        let _ = std::fs::remove_file(path);
    }
}
