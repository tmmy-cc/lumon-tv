//! The user's settings, kept in a JSON file (LUMEN_SETTINGS) and served on /api/settings.

use crate::App;
use axum::{extract::State, http::StatusCode, Json};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Output Dolby Vision when the file has it and the display supports it; off plays the HDR10 base layer.
    pub dolby_vision: bool,
    /// Play Dolby Vision profile 7 files as profile 8.1 (settings, video).
    pub convert_dv_to_81: bool,
    /// Output HDR10+ metadata when the display supports it.
    pub hdr10_plus: bool,
    /// Send these formats to the receiver as they are (passthrough) when it supports them; otherwise they are decoded.
    pub passthrough_ac3: bool,
    pub passthrough_eac3: bool,
    pub passthrough_dts: bool,
    pub passthrough_dts_hd: bool,
    pub passthrough_truehd: bool,
    /// How much later (earlier when negative) the receiver plays the sound of each passed-through format, in
    /// milliseconds; the picture is shifted to match.
    pub delay_ac3_ms: i32,
    pub delay_eac3_ms: i32,
    pub delay_dts_ms: i32,
    pub delay_truehd_ms: i32,
    /// How big subtitles are shown: `small`, `medium` or `large`.
    pub subtitle_size: String,
    /// Mix multichannel audio that is decoded to stereo.
    pub downmix_stereo: bool,
    /// Compress the dynamic range of decoded audio, for quiet listening.
    pub night_mode: bool,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            dolby_vision: true,
            convert_dv_to_81: false,
            hdr10_plus: true,
            passthrough_ac3: true,
            passthrough_eac3: true,
            passthrough_dts: true,
            passthrough_dts_hd: true,
            passthrough_truehd: true,
            delay_ac3_ms: 0,
            delay_eac3_ms: 0,
            delay_dts_ms: -300,
            delay_truehd_ms: -150,
            subtitle_size: "medium".to_string(),
            downmix_stereo: false,
            night_mode: false,
        }
    }
}

/// The Jellyfin account: kept in the settings file, never sent out by the API.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credentials {
    pub url: String,
    pub token: String,
    pub user_id: String,
    pub user_name: String,
}

// the token stays out of logs and debug output
impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Credentials {{ url: {:?}, user: {:?}, token: <hidden> }}", self.url, self.user_name)
    }
}

/// A key or token: serialised as the text it is, but never printed by `Debug`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<hidden>")
    }
}

/// What the settings file holds: the settings and the Jellyfin account.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Stored {
    #[serde(flatten)]
    pub settings: Settings,
    #[serde(default)]
    pub jellyfin: Option<Credentials>,
    /// The OMDb key the IMDb, Rotten Tomatoes and Metacritic scores are fetched with.
    #[serde(default)]
    pub omdb_key: Option<Secret>,
}

impl Stored {
    /// The file's content; the defaults and no account when it is missing or unreadable.
    pub fn load(path: &Path) -> Stored {
        std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
    }

    /// Writes the file whole (a half-written settings file must not exist) and readable by its owner only,
    /// since it holds an access token.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp");
        // the file holds tokens: it is created readable by its owner only, not changed to it afterwards
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        std::io::Write::write_all(&mut options.open(&tmp)?, &serde_json::to_vec_pretty(self).unwrap_or_default())?;
        std::fs::rename(tmp, path)
    }
}

impl Settings {
    /// Takes the known keys of a JSON object over; others are ignored.
    pub fn merged(&self, update: &Value) -> Settings {
        let mut current = serde_json::to_value(self).unwrap_or(Value::Null);
        if let (Some(target), Some(source)) = (current.as_object_mut(), update.as_object()) {
            for (key, value) in source {
                if target.contains_key(key) && target[key].type_id_matches(value) {
                    target.insert(key.clone(), value.clone());
                }
            }
        }
        serde_json::from_value(current).unwrap_or_else(|_| self.clone())
    }
}

/// Whether two JSON values are of the same kind (a boolean setting takes a boolean).
trait SameKind {
    fn type_id_matches(&self, other: &Value) -> bool;
}

impl SameKind for Value {
    fn type_id_matches(&self, other: &Value) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }
}

pub async fn get(State(app): State<App>) -> Json<Settings> {
    Json(app.settings.read().unwrap().clone())
}

pub async fn post(State(app): State<App>, Json(update): Json<Value>) -> Result<Json<Settings>, StatusCode> {
    // read, merge and write under one lock: two changes at once cannot lose each other
    let (old, merged) = {
        let mut settings = app.settings.write().unwrap();
        let old = settings.clone();
        let mut merged = old.merged(&update);
        if !["small", "medium", "large"].contains(&merged.subtitle_size.as_str()) {
            merged.subtitle_size = old.subtitle_size.clone();
        }
        *settings = merged.clone();
        (old, merged)
    };
    // a changed receiver delay applies to the sound that is playing
    let delays = |s: &Settings| (s.delay_ac3_ms, s.delay_eac3_ms, s.delay_dts_ms, s.delay_truehd_ms);
    if delays(&old) != delays(&merged) {
        if let Some(player) = app.player.lock().unwrap().as_ref() {
            player.set_audio_delays(crate::player::audio_options(&merged));
        }
    }
    app.persist().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(merged))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_debug_text_of_the_account_hides_the_token() {
        let c = Credentials { url: "u".into(), token: "SECRET".into(), user_id: "i".into(), user_name: "n".into() };
        assert!(!format!("{c:?}").contains("SECRET"));
    }

    #[test]
    fn the_defaults_output_dolby_vision_with_both_layers() {
        let d = Settings::default();
        assert!(d.dolby_vision && d.hdr10_plus && !d.convert_dv_to_81);
    }

    #[tokio::test]
    async fn an_unknown_subtitle_size_is_ignored_and_a_known_one_is_kept() {
        let router = crate::router(crate::tests::fixture_app(None), &std::env::temp_dir());
        let (_, json) = crate::tests::post_json(router.clone(), "/api/settings", r#"{"subtitleSize":"huge"}"#).await;
        assert_eq!(json["subtitleSize"], "medium");
        let (_, json) = crate::tests::post_json(router, "/api/settings", r#"{"subtitleSize":"small"}"#).await;
        assert_eq!(json["subtitleSize"], "small");
    }

    #[test]
    fn settings_survive_a_save_and_a_load() {
        let path = std::env::temp_dir().join(format!("lumen-settings-{}", std::process::id())).join("settings.json");
        let stored = Stored {
            settings: Settings { convert_dv_to_81: true, dolby_vision: false, ..Settings::default() },
            jellyfin: Some(Credentials { url: "http://jf".into(), token: "tok".into(), user_id: "u".into(), user_name: "n".into() }),
            omdb_key: Some(Secret("omdb".into())),
        };
        stored.save(&path).unwrap();
        assert_eq!(Stored::load(&path), stored);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600, "the token must not be readable by others");
        }
        assert!(!path.with_extension("tmp").exists());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_missing_or_broken_file_gives_the_defaults() {
        let dir = std::env::temp_dir().join(format!("lumen-settings-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(Stored::load(&dir.join("nothing.json")), Stored::default());
        std::fs::write(dir.join("broken.json"), "{ not json").unwrap();
        assert_eq!(Stored::load(&dir.join("broken.json")), Stored::default());
        // a file from before the account existed still loads
        std::fs::write(dir.join("old.json"), r#"{"convertDvTo81": true}"#).unwrap();
        let old = Stored::load(&dir.join("old.json"));
        assert!(old.settings.convert_dv_to_81 && old.settings.dolby_vision && old.jellyfin.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_update_takes_known_keys_of_the_right_kind_only() {
        let base = Settings::default();
        assert!(base.merged(&json!({ "convertDvTo81": true })).convert_dv_to_81);
        assert!(!base.merged(&json!({ "convertDvTo81": "yes" })).convert_dv_to_81, "a string is not a boolean");
        assert!(!base.merged(&json!({ "dolbyVision": false })).dolby_vision);
        assert!(base.merged(&json!({ "nightMode": true })).night_mode);
        assert!(!base.merged(&json!({ "passthroughTruehd": false })).passthrough_truehd);
        assert_eq!(base.merged(&json!({ "delayDtsMs": -150 })).delay_dts_ms, -150);
        assert_eq!(base.merged(&json!({ "subtitleSize": "large" })).subtitle_size, "large");
        assert_eq!(base.merged(&json!({ "delayDtsMs": "x" })).delay_dts_ms, -300, "a text is not a delay");
        assert!(base.merged(&json!({ "dolbyVision": false, "hdr10Plus": false })).convert_dv_to_81 == false, "other keys stay");
        assert!(!base.merged(&json!({ "unknown": true })).convert_dv_to_81);
        assert!(!base.merged(&json!("nonsense")).convert_dv_to_81);
    }
}
