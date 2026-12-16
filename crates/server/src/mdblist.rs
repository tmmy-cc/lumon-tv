//! The MDBList account of the box: the device-code sign-in the settings start, the tokens kept in the settings file,
//! and the Rotten Tomatoes and Metacritic scores fetched with them when a details page opens (see `ratings::mdblist`).
//!
//! `GET /api/mdblist` says whether the app is set up (`LUMON_MDBLIST_CLIENT_ID`), signed in, and what a waiting sign-in
//! shows: the code, the address and the address with the code filled in. `GET /api/mdblist/qr.svg` is that address as
//! a QR code. The tokens and the device code never leave the server.

use crate::App;
use axum::{
    extract::State as AxumState,
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use ratings::mdblist::{Mdblist, Poll, Tokens, Unauthorized};
use serde::Serialize;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex, RwLock,
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The account of the box and a sign-in that waits for the user.
#[derive(Clone)]
pub struct State {
    /// The app as registered with MDBList; without it the settings offer no sign-in.
    pub client_id: Option<String>,
    /// Another address of the API than the public one (LUMON_MDBLIST_BASE), for tests.
    pub base: Option<String>,
    pub tokens: Arc<RwLock<Option<Tokens>>>,
    pub login: Arc<Mutex<Option<Login>>>,
    /// Counts the sign-ins started: a poll that belongs to an older one stops.
    generation: Arc<AtomicU64>,
}

impl State {
    pub fn new(client_id: Option<String>, base: Option<String>, tokens: Option<Tokens>) -> State {
        State { client_id, base, tokens: Arc::new(RwLock::new(tokens)), login: Arc::new(Mutex::new(None)), generation: Arc::new(AtomicU64::new(0)) }
    }

    fn client(&self) -> Option<Mdblist> {
        let id = self.client_id.as_deref()?;
        Some(match &self.base {
            Some(base) => Mdblist::with_base(base, id),
            None => Mdblist::new(id),
        })
    }
}

/// What the TV shows while a sign-in waits.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Login {
    pub user_code: String,
    pub verification_uri: String,
    pub verification_uri_complete: String,
    /// Why the sign-in ended without an account (the code ran out, the user refused).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    available: bool,
    connected: bool,
    login: Option<Login>,
}

fn status(app: &App) -> Status {
    let state = &app.mdblist;
    Status { available: state.client_id.is_some(), connected: state.tokens.read().unwrap().is_some(), login: state.login.lock().unwrap().clone() }
}

pub async fn get(AxumState(app): AxumState<App>) -> Json<Status> {
    Json(status(&app))
}

/// Starts a sign-in and waits for it in the background; a sign-in started before ends.
pub async fn login(AxumState(app): AxumState<App>) -> Result<Json<Status>, (StatusCode, Json<serde_json::Value>)> {
    let fail = |status: StatusCode, message: String| (status, Json(serde_json::json!({ "error": message })));
    let Some(client) = app.mdblist.client() else { return Err(fail(StatusCode::NOT_FOUND, "MDBList is not set up on this box".into())) };
    let code = tokio::task::spawn_blocking(move || client.start())
        .await
        .map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "internal error".into()))?
        .map_err(|e| fail(StatusCode::BAD_GATEWAY, e.to_string()))?;
    let generation = app.mdblist.generation.fetch_add(1, Ordering::SeqCst) + 1;
    *app.mdblist.login.lock().unwrap() = Some(Login {
        user_code: code.user_code.clone(),
        verification_uri: code.verification_uri.clone(),
        verification_uri_complete: code.verification_uri_complete.clone().unwrap_or_else(|| code.verification_uri.clone()),
        error: None,
    });
    let waiting = app.clone();
    tokio::spawn(async move { wait(waiting, generation, code.device_code, code.interval, code.expires_in).await });
    Ok(Json(status(&app)))
}

/// Asks MDBList every few seconds whether the user approved, until they did, the code ran out or another sign-in began.
async fn wait(app: App, generation: u64, device_code: String, interval: u64, expires_in: u64) {
    let current = |app: &App| app.mdblist.generation.load(Ordering::SeqCst) == generation;
    let end = |app: &App, message: &str| {
        if let Some(login) = app.mdblist.login.lock().unwrap().as_mut() {
            login.error = Some(message.to_string());
        }
    };
    let deadline = Instant::now() + Duration::from_secs(expires_in);
    let mut interval = interval.max(5);
    loop {
        tokio::time::sleep(Duration::from_secs(interval)).await;
        if !current(&app) {
            return;
        }
        if Instant::now() > deadline {
            end(&app, "the code ran out");
            return;
        }
        let Some(client) = app.mdblist.client() else { return };
        let code = device_code.clone();
        match tokio::task::spawn_blocking(move || client.poll(&code)).await {
            Ok(Ok(Poll::Pending)) => {}
            Ok(Ok(Poll::SlowDown)) => interval += 5,
            Ok(Ok(Poll::Done(tokens))) => {
                if !current(&app) {
                    return;
                }
                *app.mdblist.tokens.write().unwrap() = Some(tokens);
                *app.mdblist.login.lock().unwrap() = None;
                if let Err(error) = app.persist() {
                    eprintln!("mdblist: the settings file could not be written: {error}");
                }
                eprintln!("mdblist: signed in");
                return;
            }
            Ok(Ok(Poll::Ended(reason))) => {
                end(&app, &reason);
                return;
            }
            // a network hiccup: ask again next time
            Ok(Err(error)) => eprintln!("mdblist: {error}"),
            Err(_) => return,
        }
    }
}

/// Ends a waiting sign-in (the dialog was closed).
pub async fn cancel(AxumState(app): AxumState<App>) -> Json<Status> {
    app.mdblist.generation.fetch_add(1, Ordering::SeqCst);
    *app.mdblist.login.lock().unwrap() = None;
    Json(status(&app))
}

/// Signs out: MDBList is told to drop the token, and the box forgets it.
pub async fn logout(AxumState(app): AxumState<App>) -> Result<Json<Status>, StatusCode> {
    let tokens = app.mdblist.tokens.write().unwrap().take();
    if let (Some(tokens), Some(client)) = (tokens, app.mdblist.client()) {
        let _ = tokio::task::spawn_blocking(move || client.revoke(&tokens.access_token)).await;
    }
    app.persist().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(status(&app)))
}

/// The address of a waiting sign-in, with the code filled in, as a QR code.
pub async fn qr(AxumState(app): AxumState<App>) -> Response {
    let Some(login) = app.mdblist.login.lock().unwrap().clone() else { return StatusCode::NOT_FOUND.into_response() };
    match qrcode::QrCode::new(login.verification_uri_complete.as_bytes()) {
        Ok(code) => {
            let svg = code.render::<qrcode::render::svg::Color>().quiet_zone(true).min_dimensions(240, 240).dark_color(qrcode::render::svg::Color("#000000")).light_color(qrcode::render::svg::Color("#ffffff")).build();
            ([(header::CONTENT_TYPE, "image/svg+xml"), (header::CACHE_CONTROL, "no-store")], svg).into_response()
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// An access token that is good for a while yet; renewed when it ends soon or `force` says it was refused. A refresh
/// that MDBList refuses signs the box out.
fn access_token(app: &App, force: bool) -> Option<String> {
    let tokens = app.mdblist.tokens.read().unwrap().clone()?;
    if !force && !tokens.needs_refresh() {
        return Some(tokens.access_token);
    }
    let client = app.mdblist.client()?;
    match client.refresh(&tokens.refresh_token) {
        Ok(fresh) => {
            let access = fresh.access_token.clone();
            *app.mdblist.tokens.write().unwrap() = Some(fresh);
            let _ = app.persist();
            Some(access)
        }
        Err(error) => {
            eprintln!("mdblist: the sign-in could not be renewed ({error}); sign in again in the settings");
            if error.to_string().starts_with("MDBList:") {
                *app.mdblist.tokens.write().unwrap() = None;
                let _ = app.persist();
            }
            None
        }
    }
}

/// Asks MDBList for the scores of a movie or a show whose OMDb answer lacks Rotten Tomatoes or Metacritic, once a week
/// at most. Runs when a details page opens, on a blocking thread.
pub fn ensure_scores(app: &App, imdb_id: &str, show: bool) {
    if imdb_id.is_empty() || !app.ratings.read().unwrap().wants_mdblist(imdb_id) {
        return;
    }
    let (Some(client), Some(token)) = (app.mdblist.client(), access_token(app, false)) else { return };
    let mut answer = client.fetch(&token, show, imdb_id);
    if answer.as_ref().err().is_some_and(|e| e.is::<Unauthorized>()) {
        let Some(token) = access_token(app, true) else { return };
        answer = client.fetch(&token, show, imdb_id);
    }
    match answer {
        Ok(found) => {
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            // an unknown title is kept as an empty answer, so it is not asked again within the week
            let found = found.unwrap_or(ratings::Ratings { fetched: now, ..ratings::Ratings::default() });
            let mut cache = app.ratings.write().unwrap();
            cache.put_mdblist(imdb_id, &found);
            if let Some(path) = &app.ratings_path {
                let _ = cache.save(path);
            }
        }
        Err(error) => eprintln!("mdblist: {imdb_id}: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{fixture_app, get_json, post_json};
    use std::io::{Read, Write};

    /// A server that answers by the path of the request; returns the base URL and the request lines.
    fn mdblist(routes: Vec<(&'static str, &'static str, &'static str)>, count: usize) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for _ in 0..count {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap();
                let text = String::from_utf8_lossy(&buf[..n]).to_string();
                let line = text.lines().next().unwrap_or("").to_string();
                let (status, body) = routes.iter().find(|r| line.contains(r.0)).map(|r| (r.1, r.2)).unwrap_or(("404 Not Found", "{}"));
                let _ = stream.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
                seen.push(line);
            }
            seen
        });
        (url, handle)
    }

    #[tokio::test]
    async fn without_a_client_id_there_is_no_sign_in() {
        let app = crate::router(fixture_app(None), &std::env::temp_dir());
        let json = get_json(app.clone(), "/api/mdblist").await;
        assert_eq!((json["available"].as_bool(), json["connected"].as_bool()), (Some(false), Some(false)));
        let (status, _) = post_json(app, "/api/mdblist/login", "").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn a_sign_in_shows_the_code_and_a_qr_code_and_keeps_the_device_code_to_itself() {
        let (url, _) = mdblist(vec![("/oauth/device-authorization/", "200 OK", r#"{"verification_uri":"https://mdblist.com/oauth/device/","expires_in":1800,"user_code":"8O2JSJ0N","device_code":"secret-device","interval":5,"verification_uri_complete":"https://mdblist.com/oauth/device/?user_code=8O2JSJ0N"}"#)], 1);
        let mut state = fixture_app(None);
        state.mdblist = State::new(Some("app".into()), Some(url), None);
        let app = crate::router(state, &std::env::temp_dir());
        let (status, json) = post_json(app.clone(), "/api/mdblist/login", "").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["login"]["userCode"], "8O2JSJ0N");
        assert_eq!(json["login"]["verificationUriComplete"], "https://mdblist.com/oauth/device/?user_code=8O2JSJ0N");
        assert!(!json.to_string().contains("secret-device"));
        let response = tower::ServiceExt::oneshot(app.clone(), axum::http::Request::get("/api/mdblist/qr.svg").body(axum::body::Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "image/svg+xml");
        let (_, json) = post_json(app.clone(), "/api/mdblist/cancel", "").await;
        assert!(json["login"].is_null());
    }

    #[tokio::test]
    async fn the_scores_of_a_show_are_fetched_once_and_then_come_from_the_cache() {
        let (url, seen) = mdblist(
            vec![("/imdb/show/tt11280740", "200 OK", r#"{"ratings":[{"source":"tomatoes","value":96},{"source":"metacritic","value":83}]}"#)],
            1,
        );
        let mut state = fixture_app(None);
        let tokens = Tokens { access_token: "acc".into(), refresh_token: "ref".into(), expires_at: u64::MAX };
        state.mdblist = State::new(Some("app".into()), Some(url), Some(tokens));
        let worker = state.clone();
        tokio::task::spawn_blocking(move || ensure_scores(&worker, "tt11280740", true)).await.unwrap();
        let found = state.ratings.read().unwrap().get("tt11280740").unwrap();
        assert_eq!((found.rotten_tomatoes, found.metacritic), (Some(96), Some(83)));
        assert_eq!(seen.join().unwrap(), ["GET /imdb/show/tt11280740 HTTP/1.1"]);
        // within the week the cache answers
        let worker = state.clone();
        tokio::task::spawn_blocking(move || ensure_scores(&worker, "tt11280740", true)).await.unwrap();
    }

    #[tokio::test]
    async fn a_refused_token_is_renewed_once_and_the_request_repeated() {
        let (url, seen) = mdblist(
            vec![
                ("/oauth/token/", "200 OK", r#"{"access_token":"new","refresh_token":"ref2","expires_in":2592000}"#),
                ("/imdb/movie/tt1", "401 Unauthorized", r#"{"error":"invalid token"}"#),
            ],
            3,
        );
        let mut state = fixture_app(None);
        state.mdblist = State::new(Some("app".into()), Some(url), Some(Tokens { access_token: "old".into(), refresh_token: "ref".into(), expires_at: u64::MAX }));
        let worker = state.clone();
        tokio::task::spawn_blocking(move || ensure_scores(&worker, "tt1", false)).await.unwrap();
        assert_eq!(seen.join().unwrap(), ["GET /imdb/movie/tt1 HTTP/1.1", "POST /oauth/token/ HTTP/1.1", "GET /imdb/movie/tt1 HTTP/1.1"]);
        assert_eq!(state.mdblist.tokens.read().unwrap().as_ref().unwrap().access_token, "new");
    }
}
