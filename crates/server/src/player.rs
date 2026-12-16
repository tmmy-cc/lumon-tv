//! The playback endpoints: /api/play, /api/pause, /api/stop and /api/player.

use crate::App;
use axum::{
    extract::{Path, State},
    http::{header, StatusCode},
    response::IntoResponse,
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
pub struct PlayRequest {
    pub id: String,
    /// The title the screen is on when it is not the item itself: the series of an episode.
    #[serde(default, rename = "detailId")]
    pub detail_id: Option<String>,
    /// Start at the beginning although the item has a resume point.
    #[serde(default, rename = "fromStart")]
    pub from_start: bool,
}

/// Which formats go to the receiver as they are (the setting and the receiver agree) and the receiver delays.
pub fn audio_options(settings: &crate::settings::Settings) -> aml::AudioOptions {
    let receiver = crate::display::read().audio;
    aml::AudioOptions {
        ac3: settings.passthrough_ac3 && receiver.ac3,
        eac3: settings.passthrough_eac3 && receiver.eac3,
        dts: settings.passthrough_dts && receiver.dts,
        dts_hd: settings.passthrough_dts_hd && receiver.dts_hd,
        truehd: settings.passthrough_truehd && receiver.truehd,
        downmix_stereo: settings.downmix_stereo,
        night_mode: settings.night_mode,
        delay_ac3_ms: settings.delay_ac3_ms,
        delay_eac3_ms: settings.delay_eac3_ms,
        delay_dts_ms: settings.delay_dts_ms,
        delay_truehd_ms: settings.delay_truehd_ms,
    }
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
        "bitDepth": s.bit_depth,
        "chroma": s.chroma,
        "primaries": s.primaries,
        "framesShown": s.frames_shown,
        "hdmiHdr": s.hdmi_hdr,
        "dolbyVisionConverted": s.dv_converted,
        "audio": s.audio,
        "audioTrack": s.audio_track,
        "subtitleTrack": s.subtitle_track,
        "subtitle": s.subtitle_text,
        "subtitleImage": s.subtitle_image.map(|img| json!({
            "id": img.id,
            "x": img.x,
            "y": img.y,
            "width": img.width,
            "height": img.height,
            "canvasW": img.canvas_w,
            "canvasH": img.canvas_h,
        })),
        "audioTracks": s.audio_tracks.iter().map(|t| json!({
            "id": t.id, "label": t.label, "language": t.language, "name": t.name, "default": t.default, "playable": t.playable,
        })).collect::<Vec<_>>(),
        "subtitleTracks": s.subtitle_tracks.iter().map(|t| json!({
            "id": t.id, "codec": t.codec, "language": t.language, "name": t.name, "default": t.default, "forced": t.forced,
            "hearingImpaired": t.hearing_impaired, "playable": t.playable,
        })).collect::<Vec<_>>(),
        "dolbyVision": if s.dv == aml::DvMode::Off { Value::Null } else { Value::String(s.dv.name().to_string()) },
        "wantedMode": s.wanted_mode,
    })
}

/// Where the bytes of an item come from: the forced local file (LUMON_PLAY_FILE_FORCE, for tests of the picture and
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
pub fn page_for(route: &str, id: &str, play_id: &str) -> String {
    let state = if route == "player" {
        json!({ "route": "player", "detailId": id, "playId": play_id, "pos": 0.0006 })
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

/// Whether a profile 7 file is converted to profile 8.1: when the user chose it, and always when the display does not support Dolby
/// Vision. Keeping both layers needs the Dolby Vision engine on a display that takes it; on one that does not the decoder
/// stops draining after the first frames and the picture goes black.
fn convert_dv_to_81(chosen: bool, display_has_dolby_vision: bool) -> bool {
    chosen || !display_has_dolby_vision
}

pub async fn play(State(app): State<App>, Json(request): Json<PlayRequest>) -> Result<Json<Value>, StatusCode> {
    // an item of the library, or with Jellyfin any item of the server (an episode is not in the library)
    if app.library.read().unwrap().get(&request.id).is_none() && app.client.read().unwrap().is_none() {
        return Err(StatusCode::NOT_FOUND);
    }
    let source = resolve_source(&app, &request.id).ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let lifecycle = app.lifecycle.clone();
    let _one_at_a_time = lifecycle.lock().await;
    let player = app.player.clone();
    let mode_request = app.mode_request.clone();
    let shell = app.shell.clone();
    let dv_state = app.dv_state.clone();
    let default_mode = app.default_mode.clone();
    let (options, hdr10_plus) = {
        let settings = app.settings.read().unwrap();
        let audio = audio_options(&settings);
        let convert = convert_dv_to_81(settings.convert_dv_to_81, crate::display::read().dolby_vision);
        (aml::PlayOptions { audio, dolby_vision: settings.dolby_vision, convert_dv_to_81: convert, hdr10_plus: settings.hdr10_plus, start_us: 0 }, settings.hdr10_plus)
    };
    let play_id = request.id.clone();
    let client = if app.force_play_file { None } else { app.client.read().unwrap().clone() };
    let from_start = request.from_start;
    let state = app.clone();
    let id = request.detail_id.clone().filter(|d| !d.is_empty()).unwrap_or_else(|| request.id.clone());
    *app.last_played.lock().unwrap() = id.clone();
    // stopping a running session joins its threads, which can take a moment
    let status = tokio::task::spawn_blocking(move || {
        // where the item that is replaced stood is recorded while its session still runs
        crate::progress::save_current(&state, true);
        // the resume point of the new item: 'from the beginning' clears it first, so that the second start after a
        // mode switch does not take it up again
        let mut options = options;
        if let Some(client) = &client {
            if from_start {
                let _ = client.set_position(&play_id, None);
            } else if let Ok(item) = client.item(&play_id) {
                options.start_us = crate::progress::start_ms(item.resume_ms) * 1000;
            }
            let _ = client.report_playback_start(&play_id, options.start_us / 1000);
            *state.playing.lock().unwrap() = Some(play_id.clone());
        }
        let mut slot = player.lock().unwrap();
        if let Some(mut old) = slot.take() {
            old.stop();
        }
        let on_mode = if let Some(shell) = shell {
            let page = page_for("player", &id, &play_id);
            let state = dv_state.clone();
            let current_dv = dv_state.lock().unwrap().clone();
            let request: aml::ModeRequest = Box::new(move |mode: &str, dv: &str| {
                let prev_dv = {
                    let mut guard = state.lock().unwrap();
                    std::mem::replace(&mut *guard, dv.to_string())
                };
                // Changing Dolby Vision state at the same DRM timing (e.g. HDR10 2160p23hz -> DV 2160p23hz
                // on Next Episode, or 1080p60hz SDR -> 1080p60hz DV) skips the CRTC modeset because
                // mode_changed == 0, leaving meson_hdmitx in the previous colour space/depth (-> black
                // screen). Bounce through a different mode first so meson_hdmitx performs a real modeset
                // and renegotiates the HDMI link.
                if prev_dv != dv {
                    let cur_mode = std::fs::read_to_string("/sys/class/display/mode").unwrap_or_default();
                    let cur_mode = cur_mode.trim();
                    if !cur_mode.is_empty() && cur_mode == mode {
                        let bounce = pick_bounce_mode(cur_mode, &default_mode);
                        let _ = shell.switch_live(&bounce, "", hdr10_plus);
                    }
                }
                if shell.switch_live(mode, dv, hdr10_plus) {
                    return true;
                }
                shell.request_mode(mode, &page, dv, hdr10_plus);
                false
            });
            Some(aml::ModeControl { current_dv, request })
        } else {
            mode_request.map(|path| {
                let page = page_for("player", &id, &play_id);
                let state = dv_state.clone();
                let current_dv = dv_state.lock().unwrap().clone();
                let request: aml::ModeRequest = Box::new(move |mode: &str, dv: &str| {
                    *state.lock().unwrap() = dv.to_string();
                    write_mode_request(&path, mode, &page, dv, hdr10_plus);
                    false
                });
                aml::ModeControl { current_dv, request }
            })
        };
        *slot = Some(aml::Player::start(source, on_mode, options));
        status_json(&slot)
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(status))
}

pub async fn stop(State(app): State<App>) -> Result<Json<Value>, StatusCode> {
    stop_playback(&app).await?;
    Ok(Json(json!({ "state": "idle" })))
}

/// Ends the session and, when the display is in the mode of the file, asks for the default mode back.
pub async fn stop_playback(app: &App) -> Result<(), StatusCode> {
    let lifecycle = app.lifecycle.clone();
    let _one_at_a_time = lifecycle.lock().await;
    *app.sleep_at.lock().unwrap() = None;
    let player = app.player.clone();
    let (mode_request, shell, default_mode, dv_state) = (app.mode_request.clone(), app.shell.clone(), app.default_mode.clone(), app.dv_state.clone());
    let id = app.last_played.lock().unwrap().clone();
    let hdr10_plus = app.settings.read().unwrap().hdr10_plus;
    let state = app.clone();
    tokio::task::spawn_blocking(move || {
        // where playback stopped is recorded while the session still runs
        crate::progress::save_current(&state, true);
        // the player ends first: closing the decoder switches the video off, which lets the Dolby Vision
        // engine power down before the display owner is asked to leave the mode
        // the lock is not held while the session ends: status polls would wait for it
        let old = player.lock().unwrap().take();
        if let Some(mut old) = old {
            old.stop();
        }
        if shell.is_some() || mode_request.is_some() {
            let current = std::fs::read_to_string("/sys/class/display/mode").unwrap_or_default();
            let current = current.trim();
            let mut dv = dv_state.lock().unwrap();
            if (!current.is_empty() && current != default_mode) || !dv.is_empty() {
                let page = page_for("detail", &id, "");
                if let Some(shell) = shell {
                    if !dv.is_empty() && current == default_mode {
                        let bounce = pick_bounce_mode(current, &default_mode);
                        let _ = shell.switch_live(&bounce, "", hdr10_plus);
                    }
                    if !shell.switch_live(&default_mode, "", hdr10_plus) {
                        shell.request_mode(&default_mode, &page, "", hdr10_plus);
                    }
                } else if let Some(path) = mode_request {
                    write_mode_request(&path, &default_mode, &page, "", hdr10_plus);
                }
                dv.clear();
            }
        }
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(())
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

#[derive(Deserialize)]
pub struct AudioRequest {
    pub track: u64,
}

/// Switches to another audio track of the playing file.
pub async fn audio(State(app): State<App>, Json(request): Json<AudioRequest>) -> Result<Json<Value>, StatusCode> {
    let slot = app.player.lock().unwrap();
    let player = slot.as_ref().ok_or(StatusCode::CONFLICT)?;
    if !player.set_audio(request.track) {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    Ok(Json(status_json(&slot)))
}

#[derive(Deserialize)]
pub struct SubtitleRequest {
    /// The track number; absent or null for no subtitles.
    #[serde(default)]
    pub track: Option<u64>,
}

/// Shows the lines of a subtitle track or none.
pub async fn subtitle(State(app): State<App>, Json(request): Json<SubtitleRequest>) -> Result<Json<Value>, StatusCode> {
    let slot = app.player.lock().unwrap();
    let player = slot.as_ref().ok_or(StatusCode::CONFLICT)?;
    if !player.set_subtitle(request.track) {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    Ok(Json(status_json(&slot)))
}

static SLEEP_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[derive(Deserialize)]
pub struct SleepRequest {
    /// Minutes until the playback stops; 0 cancels the timer.
    pub minutes: u64,
}

/// Stops the playback after some minutes, as the sleep timer of the player menu does.
pub async fn sleep(State(app): State<App>, Json(request): Json<SleepRequest>) -> Json<Value> {
    // a day is the longest timer; the counter never goes back, so a timer that was replaced knows it
    let minutes = request.minutes.min(24 * 60);
    let generation = SLEEP_GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    *app.sleep_at.lock().unwrap() = (minutes > 0).then(|| (generation, std::time::Instant::now() + std::time::Duration::from_secs(minutes * 60)));
    if minutes > 0 {
        let app = app.clone();
        let wait = std::time::Duration::from_secs(minutes * 60);
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            // a later request replaced this timer
            let still_mine = app.sleep_at.lock().unwrap().is_some_and(|(g, _)| g == generation);
            if still_mine {
                eprintln!("sleep timer: stopping the playback");
                let _ = stop_playback(&app).await;
            }
        });
    }
    Json(json!({ "sleepMinutes": minutes }))
}

pub async fn status(State(app): State<App>) -> Json<Value> {
    let mut json = status_json(&app.player.lock().unwrap());
    if let Some((_, at)) = *app.sleep_at.lock().unwrap() {
        json["sleepInMs"] = Value::from(at.saturating_duration_since(std::time::Instant::now()).as_millis() as u64);
    }
    let note = app.note.lock().unwrap().clone();
    if !note.is_empty() {
        json["note"] = Value::String(note);
    }
    Json(json)
}

/// Serves a decoded bitmap subtitle PNG (PGS / VobSub) for the active player session.
pub async fn subtitle_image(State(app): State<App>, Path(id): Path<u64>) -> impl IntoResponse {
    let png = app.player.lock().unwrap().as_ref().and_then(|p| p.subtitle_png(id));
    match png {
        Some(bytes) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "no-store")],
            (*bytes).clone(),
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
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

    #[tokio::test]
    async fn track_choices_without_a_session_are_a_conflict() {
        let router = crate::router(crate::tests::fixture_app(None), &std::env::temp_dir());
        let (status, _) = crate::tests::post_json(router.clone(), "/api/audio", r#"{"track":2}"#).await;
        assert_eq!(status, StatusCode::CONFLICT);
        let (status, _) = crate::tests::post_json(router, "/api/subtitle", r#"{"track":null}"#).await;
        assert_eq!(status, StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn the_sleep_timer_shows_its_remaining_time_and_can_be_cancelled() {
        let router = crate::router(crate::tests::fixture_app(None), &std::env::temp_dir());
        let (status, json) = crate::tests::post_json(router.clone(), "/api/sleep", r#"{"minutes":30}"#).await;
        assert_eq!((status, json["sleepMinutes"].clone()), (StatusCode::OK, 30.into()));
        let remaining = crate::tests::get_json(router.clone(), "/api/player").await["sleepInMs"].as_u64().unwrap();
        assert!((1_790_000..=1_800_000).contains(&remaining), "{remaining}");
        crate::tests::post_json(router.clone(), "/api/sleep", r#"{"minutes":0}"#).await;
        let (_, huge) = crate::tests::post_json(router.clone(), "/api/sleep", r#"{"minutes":18446744073709551615}"#).await;
        assert_eq!(huge["sleepMinutes"], 1440, "the timer is capped at a day and does not overflow");
        crate::tests::post_json(router.clone(), "/api/sleep", r#"{"minutes":0}"#).await;
        assert!(crate::tests::get_json(router, "/api/player").await.get("sleepInMs").is_none());
    }

    #[tokio::test]
    async fn an_episode_that_is_not_in_the_library_plays_when_jellyfin_is_configured() {
        let mut app = crate::tests::fixture_app(None);
        *app.client.write().unwrap() = Some(jellyfin::Client::new("http://127.0.0.1:9", "tok", "user"));
        app.mode_request = None;
        let router = crate::router(app.clone(), &std::env::temp_dir());
        let (status, json) = crate::tests::post_json(router.clone(), "/api/play", r#"{"id":"episode-1","detailId":"series-1"}"#).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["state"], "loading");
        assert_eq!(*app.last_played.lock().unwrap(), "series-1", "the page after a mode switch is the one of the series");
        crate::tests::post_json(router, "/api/stop", "").await;
    }

    #[test]
    fn pages_carry_the_screen_state_percent_encoded() {
        let page = page_for("player", "abc", "ep1");
        assert!(page.starts_with("index.html?video=1&state=%7B"), "{page}");
        assert!(page.contains("%22route%22%3A%22player%22") && page.contains("%22playId%22%3A%22ep1%22"), "{page}");
        assert!(!page.contains(' ') && !page.contains('"'));
        assert!(page_for("detail", "abc", "").contains("%22route%22%3A%22detail%22"));
    }

    #[test]
    fn a_mode_request_holds_the_mode_and_the_page_and_replaces_the_file_whole() {
        let path = std::env::temp_dir().join(format!("lumon-mode-{}", std::process::id()));
        write_mode_request(&path, "2160p24hz", "index.html?x=1", "layered", false);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "2160p24hz\nindex.html?x=1\nlayered\n0\n");
        assert!(!path.with_extension("tmp").exists());
        let _ = std::fs::remove_file(path);
    }
}

/// Picks a DRM mode different from `cur_mode` so meson_hdmitx performs a real modeset when DV state changes.
fn select_bounce_mode(cur_mode: &str, default_mode: &str, advertised: &[String]) -> String {
    if cur_mode != default_mode {
        return default_mode.to_string();
    }
    for candidate in ["1080p50hz", "1080p24hz", "1080p30hz", "2160p24hz"] {
        if candidate != cur_mode && advertised.iter().any(|m| m == candidate) {
            return candidate.to_string();
        }
    }
    if let Some(other) = advertised.iter().find(|m| m.as_str() != cur_mode && m.as_str() != "dummy_l") {
        return other.clone();
    }
    "1080p50hz".to_string()
}

fn pick_bounce_mode(cur_mode: &str, default_mode: &str) -> String {
    if cur_mode != default_mode {
        return default_mode.to_string();
    }
    let caps = crate::display::read();
    select_bounce_mode(cur_mode, default_mode, &caps.hdmi.modes)
}

#[cfg(test)]
mod dv_tests {
    use super::{convert_dv_to_81, select_bounce_mode};

    #[test]
    fn both_layers_are_kept_only_for_a_display_with_dolby_vision_and_when_not_converting() {
        assert!(!convert_dv_to_81(false, true));
        assert!(convert_dv_to_81(true, true));
        assert!(convert_dv_to_81(false, false));
        assert!(convert_dv_to_81(true, false));
    }

    #[test]
    fn bounce_mode_differs_from_current_even_at_default_mode() {
        let modes: Vec<String> = ["1080p60hz", "1080p50hz", "2160p23hz"].iter().map(|s| s.to_string()).collect();
        assert_eq!(select_bounce_mode("2160p23hz", "1080p60hz", &modes), "1080p60hz");
        assert_eq!(select_bounce_mode("1080p60hz", "1080p60hz", &modes), "1080p50hz");
    }
}
