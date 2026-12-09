//! The playback endpoints: /api/play, /api/pause, /api/stop and /api/player.

use crate::App;
use axum::{extract::State, http::StatusCode, Json};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
pub struct PlayRequest {
    pub id: String,
}

/// The playback status as the UI reads it.
pub fn status_json(player: &Option<aml::Player>) -> Value {
    let Some(player) = player else { return json!({ "state": "idle" }) };
    let s = player.status();
    json!({
        "state": s.state.name(),
        "message": s.message,
        "positionMs": s.position_us / 1000,
        "durationMs": s.duration_us / 1000,
        "width": s.width,
        "height": s.height,
        "fps": (s.fps * 1000.0).round() / 1000.0,
        "transfer": format!("{:?}", s.transfer).to_lowercase(),
        "hdr10": s.hdr10.map(|h| json!({
            "maxCll": h.max_cll,
            "maxFall": h.max_fall,
            "maxLuminance": h.max_luminance,
            "minLuminance": h.min_luminance,
        })),
        "framesShown": s.frames_shown,
        "hdmiHdr": s.hdmi_hdr,
        "wantedMode": s.wanted_mode,
    })
}

/// Where the bytes of an item come from: Jellyfin when it is configured, a single local file otherwise.
fn resolve_source(app: &App, id: &str) -> Option<aml::Source> {
    if !app.library.read().unwrap().get(id).is_some() {
        return None;
    }
    match &app.client {
        Some(client) => Some(aml::Source::Http(client.stream_url(id))),
        None => app.play_file.clone().map(aml::Source::File),
    }
}

pub async fn play(State(app): State<App>, Json(request): Json<PlayRequest>) -> Result<Json<Value>, StatusCode> {
    if app.library.read().unwrap().get(&request.id).is_none() {
        return Err(StatusCode::NOT_FOUND);
    }
    let source = resolve_source(&app, &request.id).ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let player = app.player.clone();
    // stopping a running session joins its threads, which can take a moment
    let status = tokio::task::spawn_blocking(move || {
        let mut slot = player.lock().unwrap();
        if let Some(mut old) = slot.take() {
            old.stop();
        }
        *slot = Some(aml::Player::start(source));
        status_json(&slot)
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(status))
}

pub async fn stop(State(app): State<App>) -> Result<Json<Value>, StatusCode> {
    let player = app.player.clone();
    tokio::task::spawn_blocking(move || {
        if let Some(mut old) = player.lock().unwrap().take() {
            old.stop();
        }
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(json!({ "state": "idle" })))
}

/// Toggles pause, or sets it when the body is `{"paused": true|false}`.
pub async fn pause(State(app): State<App>, body: Option<Json<Value>>) -> Json<Value> {
    let slot = app.player.lock().unwrap();
    if let Some(player) = slot.as_ref() {
        let wanted = body.and_then(|b| b.get("paused").and_then(Value::as_bool)).unwrap_or(!player.is_paused());
        player.set_paused(wanted);
    }
    Json(status_json(&slot))
}

pub async fn status(State(app): State<App>) -> Json<Value> {
    Json(status_json(&app.player.lock().unwrap()))
}
