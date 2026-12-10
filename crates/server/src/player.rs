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
        "dolbyVisionConverted": s.dv_converted,
        "audio": s.audio,
        "dolbyVision": if s.dv == aml::DvMode::Off { Value::Null } else { Value::String(s.dv.name().to_string()) },
        "wantedMode": s.wanted_mode,
    })
}

/// Where the bytes of an item come from: the forced local file (LUMEN_PLAY_FILE_FORCE, for tests of the picture and
/// the sound), Jellyfin when it is configured (any item of the server, such as an episode), a single local file otherwise.
fn resolve_source(app: &App, id: &str) -> Option<aml::Source> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return None;
    }
    let client = app.client.read().unwrap().clone();
    if app.force_play_file {
        return app.play_file.clone().map(aml::Source::File);
    }
    match &client {
        Some(client) => Some(aml::Source::Http(client.stream_url(id))),
        None if app.library.read().unwrap().get(id).is_some() => app.play_file.clone().map(aml::Source::File),
        None => None,
    }
}

/// Percent-encodes everything except unreserved characters.
fn url_encode(text: &str) -> String {
    text.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// The UI page that restores a screen: the player screen of an item, or its detail screen.
pub fn page_for(route: &str, id: &str) -> String {
    let state = if route == "player" {
        json!({ "route": "player", "detailId": id, "pos": 0.0006 })
    } else {
        json!({ "route": "detail", "detailId": id })
    };
    format!("index.html?video=1&state={}", url_encode(&state.to_string()))
}

/// Asks the display owner for a mode: the file holds the mode on the first line, the page to load on the
/// second, the Dolby Vision state ("", "rpu" or "layered") on the third and whether HDR10+ is output (0 or 1) on the fourth.
pub fn write_mode_request(path: &std::path::Path, mode: &str, page: &str, dv: &str, hdr10_plus: bool) {
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, format!("{mode}\n{page}\n{dv}\n{}\n", hdr10_plus as u8)).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

pub async fn play(State(app): State<App>, Json(request): Json<PlayRequest>) -> Result<Json<Value>, StatusCode> {
    if app.library.read().unwrap().get(&request.id).is_none() {
        return Err(StatusCode::NOT_FOUND);
    }
    let source = resolve_source(&app, &request.id).ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let player = app.player.clone();
    let mode_request = app.mode_request.clone();
    let dv_state = app.dv_state.clone();
    let (options, hdr10_plus) = {
        let settings = app.settings.read().unwrap();
        // a format goes to the receiver as it is when the user allows it and the receiver accepts it
        let receiver = crate::display::read().audio;
        let audio = aml::AudioOptions { ac3: settings.passthrough_ac3 && receiver.ac3, eac3: settings.passthrough_eac3 && receiver.eac3, dts: settings.passthrough_dts && receiver.dts, truehd: settings.passthrough_truehd && receiver.truehd, delay_ac3_ms: settings.delay_ac3_ms, delay_eac3_ms: settings.delay_eac3_ms, delay_dts_ms: settings.delay_dts_ms, delay_truehd_ms: settings.delay_truehd_ms };
        (aml::PlayOptions { audio, dolby_vision: settings.dolby_vision, convert_dv_to_81: settings.convert_dv_to_81 }, settings.hdr10_plus)
    };
    let id = request.id.clone();
    *app.last_played.lock().unwrap() = request.id.clone();
    // stopping a running session joins its threads, which can take a moment
    let status = tokio::task::spawn_blocking(move || {
        let mut slot = player.lock().unwrap();
        if let Some(mut old) = slot.take() {
            old.stop();
        }
        let on_mode = mode_request.map(|path| {
            let page = page_for("player", &id);
            let state = dv_state.clone();
            let current_dv = dv_state.lock().unwrap().clone();
            let request: aml::ModeRequest = Box::new(move |mode: &str, dv: &str| {
                *state.lock().unwrap() = dv.to_string();
                write_mode_request(&path, mode, &page, dv, hdr10_plus);
            });
            aml::ModeControl { current_dv, request }
        });
        *slot = Some(aml::Player::start(source, on_mode, options));
        status_json(&slot)
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(status))
}

pub async fn stop(State(app): State<App>) -> Result<Json<Value>, StatusCode> {
    let player = app.player.clone();
    let (mode_request, default_mode, dv_state) = (app.mode_request.clone(), app.default_mode.clone(), app.dv_state.clone());
    let id = app.last_played.lock().unwrap().clone();
    let hdr10_plus = app.settings.read().unwrap().hdr10_plus;
    tokio::task::spawn_blocking(move || {
        // the player ends first: closing the decoder switches the video off, which lets the Dolby Vision
        // engine power down before the display owner is asked to leave the mode
        // the lock is not held while the session ends: status polls would wait for it
        let old = player.lock().unwrap().take();
        if let Some(mut old) = old {
            old.stop();
        }
        if let Some(path) = mode_request {
            let current = std::fs::read_to_string("/sys/class/display/mode").unwrap_or_default();
            let mut dv = dv_state.lock().unwrap();
            if (!current.trim().is_empty() && current.trim() != default_mode) || !dv.is_empty() {
                write_mode_request(&path, &default_mode, &page_for("detail", &id), "", hdr10_plus);
                dv.clear();
            }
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

#[derive(Deserialize)]
pub struct SeekRequest {
    #[serde(rename = "positionMs")]
    pub position_ms: u64,
}

/// Continues playback from a position; without a session this does nothing.
pub async fn seek(State(app): State<App>, Json(request): Json<SeekRequest>) -> Json<Value> {
    let slot = app.player.lock().unwrap();
    if let Some(player) = slot.as_ref() {
        player.seek(request.position_ms.saturating_mul(1000));
    }
    Json(status_json(&slot))
}

pub async fn status(State(app): State<App>) -> Json<Value> {
    let mut json = status_json(&app.player.lock().unwrap());
    let note = app.note.lock().unwrap().clone();
    if !note.is_empty() {
        json["note"] = Value::String(note);
    }
    Json(json)
}

/// Sets the note the player screen shows large; an empty body clears it.
pub async fn note(State(app): State<App>, body: String) -> StatusCode {
    *app.note.lock().unwrap() = body.trim().chars().take(60).collect();
    StatusCode::NO_CONTENT
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_note_shows_in_the_status_until_it_is_cleared() {
        let app = crate::tests::fixture_app(None);
        let router = crate::router(app, &std::env::temp_dir());
        use tower::ServiceExt;
        let set = axum::http::Request::post("/api/note").body(axum::body::Body::from(" B gamut ")).unwrap();
        assert_eq!(router.clone().oneshot(set).await.unwrap().status(), StatusCode::NO_CONTENT);
        let get = |r: axum::Router| async move {
            use http_body_util::BodyExt;
            let response = r.oneshot(axum::http::Request::get("/api/player").body(axum::body::Body::empty()).unwrap()).await.unwrap();
            serde_json::from_slice::<Value>(&response.into_body().collect().await.unwrap().to_bytes()).unwrap()
        };
        assert_eq!(get(router.clone()).await["note"], "B gamut");
        let clear = axum::http::Request::post("/api/note").body(axum::body::Body::empty()).unwrap();
        router.clone().oneshot(clear).await.unwrap();
        assert!(get(router).await.get("note").is_none());
    }

    #[test]
    fn pages_carry_the_screen_state_percent_encoded() {
        let page = page_for("player", "abc");
        assert!(page.starts_with("index.html?video=1&state=%7B"), "{page}");
        assert!(page.contains("%22route%22%3A%22player%22"), "{page}");
        assert!(!page.contains(' ') && !page.contains('"'));
        assert!(page_for("detail", "abc").contains("%22route%22%3A%22detail%22"));
    }

    #[test]
    fn a_mode_request_holds_the_mode_and_the_page_and_replaces_the_file_whole() {
        let path = std::env::temp_dir().join(format!("lumen-mode-{}", std::process::id()));
        write_mode_request(&path, "2160p24hz", "index.html?x=1", "layered", false);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "2160p24hz\nindex.html?x=1\nlayered\n0\n");
        assert!(!path.with_extension("tmp").exists());
        let _ = std::fs::remove_file(path);
    }
}
