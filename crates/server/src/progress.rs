//! What the user has seen: where playback stopped (so that the item resumes there) and whether it counts as watched.
//!
//! The position is written to Jellyfin when playback stops, when another item replaces it and every
//! `SAVE_EVERY` seconds while it runs; an item with `watched_threshold_pct` percent of its runtime or less left
//! counts as watched. `/api/watched` marks an item by hand.

use crate::App;
use axum::{extract::State, http::StatusCode, Json};
use jellyfin::Client;
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

const SAVE_EVERY: Duration = Duration::from_secs(20);
/// Playback that stopped sooner than this after the start leaves no resume point.
const MIN_POSITION_MS: u64 = 10_000;

/// What to record about an item whose playback stopped at a position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Watched to the end or nearly: the item is marked as watched and the resume point is cleared.
    Watched,
    /// Resume here next time.
    Position(u64),
    /// Barely started: no resume point.
    Reset,
}

/// `left_pct`: how much of the runtime may be left for the item to count as watched.
pub fn outcome(position_ms: u64, duration_ms: u64, left_pct: u32) -> Option<Outcome> {
    if duration_ms == 0 {
        return None;
    }
    let left = duration_ms.saturating_sub(position_ms);
    if left * 100 <= duration_ms * left_pct as u64 {
        Some(Outcome::Watched)
    } else if position_ms < MIN_POSITION_MS {
        Some(Outcome::Reset)
    } else {
        Some(Outcome::Position(position_ms))
    }
}

/// The position playing an item starts at: the resume point, unless it is a short way in.
pub fn start_ms(resume_ms: Option<u64>) -> u64 {
    resume_ms.filter(|ms| *ms >= MIN_POSITION_MS).unwrap_or(0)
}

/// Writes an outcome to the server and to the library kept here.
pub fn record(app: &App, client: &Client, id: &str, outcome: Outcome) {
    let (played, position) = match outcome {
        Outcome::Watched => (true, None),
        Outcome::Position(ms) => (false, Some(ms)),
        Outcome::Reset => (false, None),
    };
    let written = match outcome {
        Outcome::Watched => client.set_played(id, true),
        _ => client.set_position(id, position),
    };
    match written {
        Ok(()) => app.library.write().unwrap().set_user_data(id, played, position),
        Err(error) => eprintln!("progress: could not save {id}: {error}"),
    }
}

/// Records where the item being played stands, when something is playing. `final_save` is the end of the playback:
/// an item with little left is then marked as watched, while the periodic saves only keep the position.
pub fn save_current(app: &App, final_save: bool) {
    let Some(client) = app.client.read().unwrap().clone() else { return };
    if app.force_play_file {
        return;
    }
    let Some(id) = app.playing.lock().unwrap().clone() else { return };
    let status = app.player.lock().unwrap().as_ref().map(|p| p.status());
    let Some(status) = status else { return };
    let state = status.state.name();
    if !matches!(state, "playing" | "paused" | "ended") {
        return;
    }
    let (position_ms, duration_ms) = (status.position_us / 1000, status.duration_us / 1000);
    let left_pct = app.settings.read().unwrap().watched_threshold_pct;
    // the end of the file is the end whatever the position says
    let outcome = if state == "ended" { Some(Outcome::Watched) } else { outcome(position_ms, duration_ms, left_pct) };
    let outcome = match outcome {
        Some(Outcome::Watched) if !final_save && state != "ended" => Some(Outcome::Position(position_ms)),
        Some(Outcome::Reset) if !final_save => None,
        other => other,
    };
    if final_save || state == "ended" {
        let stop_ms = if matches!(outcome, Some(Outcome::Reset)) { 0 } else { position_ms };
        let _ = client.report_playback_stopped(&id, stop_ms);
    } else {
        let _ = client.report_playback_progress(&id, position_ms, state == "paused");
    }
    if let Some(outcome) = outcome {
        record(app, &client, &id, outcome);
    }
    if final_save || state == "ended" {
        *app.playing.lock().unwrap() = None;
    }
}

/// Saves the position while something plays, and marks an item as watched when its file ends.
pub fn start_loop(app: App) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(SAVE_EVERY).await;
            let app = app.clone();
            let _ = tokio::task::spawn_blocking(move || save_current(&app, false)).await;
        }
    });
}

#[derive(Deserialize)]
pub struct WatchedRequest {
    pub id: String,
    pub watched: bool,
}

/// Marks an item as watched or as not seen, as the context menu does.
pub async fn watched(State(app): State<App>, Json(request): Json<WatchedRequest>) -> Result<Json<Value>, StatusCode> {
    let id = request.id.to_lowercase();
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(StatusCode::NOT_FOUND);
    }
    let client = app.client.read().unwrap().clone();
    let known = app.library.read().unwrap().get(&id).is_some();
    let Some(client) = client else {
        // without a server the library kept here is all there is
        if !known {
            return Err(StatusCode::NOT_FOUND);
        }
        app.library.write().unwrap().set_user_data(&id, request.watched, None);
        return Ok(Json(json!({ "watched": request.watched })));
    };
    let watched = request.watched;
    let (state, target) = (app.clone(), id.clone());
    tokio::task::spawn_blocking(move || {
        client.set_played(&target, watched).map(|()| state.library.write().unwrap().set_user_data(&target, watched, None))
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|error| {
        eprintln!("progress: could not mark {id}: {error}");
        StatusCode::BAD_GATEWAY
    })?;
    Ok(Json(json!({ "watched": request.watched })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_with_ten_percent_left_counts_as_watched() {
        let hour = 3_600_000;
        assert_eq!(outcome(hour * 9 / 10, hour, 10), Some(Outcome::Watched), "exactly the threshold counts");
        assert_eq!(outcome(hour * 9 / 10 - 1000, hour, 10), Some(Outcome::Position(hour * 9 / 10 - 1000)));
        assert_eq!(outcome(hour, hour, 10), Some(Outcome::Watched));
    }

    #[test]
    fn the_threshold_is_configurable_and_zero_means_the_end() {
        let hour = 3_600_000;
        assert_eq!(outcome(hour * 8 / 10, hour, 25), Some(Outcome::Watched));
        assert_eq!(outcome(hour - 1000, hour, 0), Some(Outcome::Position(hour - 1000)));
        assert_eq!(outcome(hour, hour, 0), Some(Outcome::Watched));
    }

    #[test]
    fn a_barely_started_item_leaves_no_resume_point_and_an_unknown_length_nothing() {
        assert_eq!(outcome(4_000, 3_600_000, 10), Some(Outcome::Reset));
        assert_eq!(outcome(60_000, 0, 10), None);
    }

    #[test]
    fn playback_resumes_unless_it_stopped_right_after_the_start() {
        assert_eq!(start_ms(Some(1_500_000)), 1_500_000);
        assert_eq!(start_ms(Some(3_000)), 0);
        assert_eq!(start_ms(None), 0);
    }

    #[tokio::test]
    async fn an_item_is_marked_watched_and_not_seen_again() {
        let app = crate::tests::fixture_app(None);
        let id = app.library.read().unwrap().iter().next().unwrap().id.clone();
        let router = crate::router(app.clone(), std::path::Path::new("."));
        let (status, json) = crate::tests::post_json(router.clone(), "/api/watched", &format!(r#"{{"id":"{id}","watched":true}}"#)).await;
        assert_eq!((status, json["watched"].as_bool()), (StatusCode::OK, Some(true)));
        assert!(app.library.read().unwrap().get(&id).unwrap().played);
        crate::tests::post_json(router.clone(), "/api/watched", &format!(r#"{{"id":"{id}","watched":false}}"#)).await;
        assert!(!app.library.read().unwrap().get(&id).unwrap().played);
        let (status, _) = crate::tests::post_json(router, "/api/watched", r#"{"id":"../x","watched":true}"#).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
}
