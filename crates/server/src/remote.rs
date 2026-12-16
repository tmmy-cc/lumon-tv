//! The phone remote: a page under `/remote/` that sends keys and text, and the state of the text entry it follows.
//!
//! The page of the box reports which text entry has focus (`POST /api/ui`); the remote streams that state
//! (`GET /api/remote`) and opens its own text field while an entry is open. Text typed on the phone goes to the
//! entry as a whole (`POST /api/text`), so autocorrection, paste and dictation work. Keys use `POST /api/key`.
//!
//! `LUMON_REMOTE_BIND` opens a second listener that serves only these routes, so the rest of the API (settings, the
//! Jellyfin account, playback) is not reachable from the network.

use crate::App;
use axum::{
    extract::State,
    http::StatusCode,
    response::{sse, Redirect},
    routing::{get, post},
    Json, Router,
};
use std::{convert::Infallible, path::Path};
use tokio_stream::{wrappers::WatchStream, Stream, StreamExt};
use tower_http::services::ServeDir;

/// The state while no text entry is open.
pub const IDLE: &str = r#"{"kb":null}"#;

/// Prefix of a message on the input channel that carries a whole text instead of a key.
const TEXT: &str = "text:";

/// Longest text one request may set.
const MAX_TEXT: usize = 512;

/// Largest state the page may report.
const MAX_STATE: usize = 2048;

/// A message of the input channel as a server-sent event: keys are unnamed, a text is `text`, volume is `volume`.
pub fn event_of(message: String) -> sse::Event {
    if let Some(json) = message.strip_prefix(TEXT) {
        sse::Event::default().event("text").data(json)
    } else if let Some(json) = message.strip_prefix(crate::cec::VOLUME_PREFIX) {
        sse::Event::default().event("volume").data(json)
    } else {
        sse::Event::default().data(message)
    }
}

#[derive(serde::Deserialize)]
pub struct TextBody {
    text: String,
}

/// Sets the text of the open text entry. The page ignores it while no entry is open.
pub async fn text(State(app): State<App>, Json(body): Json<TextBody>) -> StatusCode {
    if body.text.chars().count() > MAX_TEXT || body.text.chars().any(char::is_control) {
        return StatusCode::BAD_REQUEST;
    }
    // the JSON string has no line break, which would end the event
    let Ok(json) = serde_json::to_string(&body.text) else { return StatusCode::BAD_REQUEST };
    let _ = app.input.send(format!("{TEXT}{json}"));
    StatusCode::NO_CONTENT
}

/// The page reports the text entry it shows (`{"kb":{"label","text","secret"}}`) or that none is open (`{"kb":null}`).
/// The text of a secret field is never kept.
pub async fn report(State(app): State<App>, Json(mut state): Json<serde_json::Value>) -> StatusCode {
    let Some(object) = state.as_object_mut() else { return StatusCode::BAD_REQUEST };
    if let Some(kb) = object.get_mut("kb").and_then(|kb| kb.as_object_mut()) {
        if kb.get("secret").and_then(|v| v.as_bool()).unwrap_or(false) {
            kb.insert("text".into(), "".into());
        }
    }
    let json = state.to_string();
    if json.len() > MAX_STATE {
        return StatusCode::PAYLOAD_TOO_LARGE;
    }
    app.ui_state.send_replace(json);
    StatusCode::NO_CONTENT
}

/// The reported state as server-sent events: the current one first, then each change.
pub async fn stream(State(app): State<App>) -> sse::Sse<impl Stream<Item = Result<sse::Event, Infallible>>> {
    let states = WatchStream::new(app.ui_state.subscribe()).map(|json| Ok(sse::Event::default().data(json)));
    sse::Sse::new(states).keep_alive(sse::KeepAlive::default())
}

/// What the network listener serves: the remote page and the routes it uses.
pub fn router(app: App, web: &Path) -> Router {
    Router::new()
        .route("/", get(|| async { Redirect::to("/remote/") }))
        .route("/api/key", post(crate::press_key))
        .route("/api/text", post(text))
        .route("/api/remote", get(stream))
        .nest_service("/remote", ServeDir::new(web.join("remote")))
        .layer(axum::middleware::from_fn(crate::same_origin_posts))
        .layer(axum::middleware::from_fn(crate::page_caching))
        .with_state(app)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{fixture_app, post_json};
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    #[test]
    fn a_text_becomes_a_named_event_and_a_key_stays_unnamed() {
        let text = format!("{:?}", event_of("text:\"ab c\"".into()));
        assert!(text.contains("event: text\\ndata: ") && text.contains("ab c"), "{text}");
        let key = format!("{:?}", event_of("ArrowUp".into()));
        assert!(key.contains("data: ArrowUp") && !key.contains("event:"), "{key}");
    }

    #[tokio::test]
    async fn a_text_reaches_the_input_channel_as_json() {
        let app = fixture_app(None);
        let mut keys = app.input.subscribe();
        let router = router(app, &std::env::temp_dir());
        let (status, _) = post_json(router.clone(), "/api/text", r#"{"text":"Ärger \"x\""}"#).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(keys.try_recv().unwrap(), "text:\"Ärger \\\"x\\\"\"");
        let (status, _) = post_json(router.clone(), "/api/text", "{\"text\":\"a\\nb\"}").await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "a line break would end the event");
        let long = format!(r#"{{"text":"{}"}}"#, "x".repeat(MAX_TEXT + 1));
        let (status, _) = post_json(router, "/api/text", &long).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn the_reported_entry_is_kept_and_a_secret_loses_its_text() {
        let app = fixture_app(None);
        let state = app.ui_state.subscribe();
        let main = crate::router(app, &std::env::temp_dir());
        let (status, _) = post_json(main.clone(), "/api/ui", r#"{"kb":{"label":"Search","text":"mat","secret":false}}"#).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(state.borrow().contains("mat"));
        let (status, _) = post_json(main.clone(), "/api/ui", r#"{"kb":{"label":"Password","text":"hunter2","secret":true}}"#).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(!state.borrow().contains("hunter2"), "{}", *state.borrow());
        let (status, _) = post_json(main, "/api/ui", "[1]").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn the_network_listener_serves_the_remote_and_nothing_else() {
        let app = fixture_app(None);
        let router = router(app, &std::env::temp_dir());
        let (status, _) = post_json(router.clone(), "/api/key", r#"{"key":"Enter"}"#).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _) = post_json(router.clone(), "/api/ui", r#"{"kb":null}"#).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "the page alone reports its state");
        for uri in ["/api/settings", "/api/jellyfin", "/api/power", "/api/rows"] {
            let response = router.clone().oneshot(Request::get(uri).body(Body::empty()).unwrap()).await.unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{uri}");
        }
        let response = router.oneshot(Request::get("/").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.headers()["location"], "/remote/");
    }

    #[tokio::test]
    async fn the_remote_page_is_checked_on_every_load_and_the_bundles_are_kept() {
        let web = std::env::temp_dir().join(format!("lumon-cache-{}", std::process::id()));
        std::fs::create_dir_all(web.join("remote")).unwrap();
        std::fs::create_dir_all(web.join("assets")).unwrap();
        std::fs::write(web.join("remote/remote.css"), "a{}").unwrap();
        std::fs::write(web.join("assets/index-1.js"), "1").unwrap();
        let remote = router(fixture_app(None), &web);
        let response = remote.oneshot(Request::get("/remote/remote.css").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.headers()["cache-control"], "no-cache");
        assert!(response.headers().get("last-modified").is_none(), "a date of 1970 would make a check always say unchanged");
        let check = Request::get("/remote/remote.css").header("if-modified-since", "Thu, 01 Jan 1970 00:00:01 GMT").body(Body::empty()).unwrap();
        let response = router(fixture_app(None), &web).oneshot(check).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK, "a copy kept from before is replaced, not confirmed");
        let main = crate::router(fixture_app(None), &web);
        let response = main.clone().oneshot(Request::get("/assets/index-1.js").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.headers()["cache-control"], "public, max-age=31536000, immutable");
        let response = main.oneshot(Request::get("/api/health").body(Body::empty()).unwrap()).await.unwrap();
        assert!(response.headers().get("cache-control").is_none(), "the API is left alone");
        let _ = std::fs::remove_dir_all(web);
    }
}
