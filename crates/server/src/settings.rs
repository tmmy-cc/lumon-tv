//! The user's settings, kept in a JSON file (LUMON_SETTINGS) and served on /api/settings.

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
    /// How much later (earlier when negative) than it leaves the box the sound of each passed-through format is heard,
    /// against the delay of the display, in milliseconds; the picture is shifted to match.
    pub delay_ac3_ms: i32,
    pub delay_eac3_ms: i32,
    pub delay_dts_ms: i32,
    pub delay_truehd_ms: i32,
    /// How big subtitles are shown: `small`, `medium` or `large`.
    pub subtitle_size: String,
    /// An item with this percentage of its runtime or less left counts as watched when playback stops.
    pub watched_threshold_pct: u32,
    /// The zone times are shown in; empty follows the box.
    pub timezone: String,
    /// The language of the screens: `en` or `de`.
    pub language: String,
    /// `12h` or `24h`.
    pub time_format: String,
    /// The order of the parts of a date: `mdy`, `dmy` or `ymd`.
    pub date_format: String,
    /// Mix multichannel audio that is decoded to stereo.
    pub downmix_stereo: bool,
    /// Compress the dynamic range of decoded audio, for quiet listening.
    pub night_mode: bool,
    /// Draw the dialogs, menus and buttons as liquid glass (a shader); off keeps the simple frosted look.
    pub liquid_glass: bool,
    /// How dark the glass is, 0 to 100 percent; 0 is the lightest glass, more dims the picture behind a dialog or a menu more.
    pub glass_dim: u32,
    /// Show Lumon's own volume and mute overlay when HDMI-CEC volume changes.
    pub cec_volume_osd: bool,
    /// Switch the TV/AVR input to Lumon TV on startup via HDMI-CEC One-Touch Play.
    pub cec_one_touch_play: bool,
    /// Put the TV/AVR into standby via HDMI-CEC when powering off.
    pub cec_standby: bool,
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
            delay_dts_ms: 0,
            delay_truehd_ms: 0,
            subtitle_size: "medium".to_string(),
            watched_threshold_pct: 10,
            timezone: String::new(),
            language: "en".to_string(),
            time_format: "12h".to_string(),
            date_format: "mdy".to_string(),
            downmix_stereo: false,
            night_mode: false,
            liquid_glass: true,
            glass_dim: 0,
            cec_volume_osd: false,
            cec_one_touch_play: false,
            cec_standby: false,
        }
    }
}

/// The Jellyfin account: kept in the settings file, never sent out by the API.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credentials {
    pub url: String,
    pub token: String,
    /// The user the box acts as: the one signed in, or the one chosen in the user switch.
    pub user_id: String,
    pub user_name: String,
    /// The user the token belongs to, empty for an API key; missing in files from before the user switch, which acted
    /// as that user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_user: Option<String>,
}

impl Credentials {
    /// The client of the account, acting as the chosen user.
    pub fn client(&self) -> jellyfin::Client {
        let token_user = self.token_user.as_deref().unwrap_or(&self.user_id);
        jellyfin::Client::new(&self.url, &self.token, &self.user_id).for_user(&self.user_id, token_user)
    }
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
    /// The tokens of the MDBList account the Rotten Tomatoes and Metacritic scores of TV shows are fetched with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mdblist: Option<ratings::mdblist::Tokens>,
    /// The Seerr address and API key the Requests screens use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seerr: Option<crate::seerr::Account>,
}

/// Marks a file whose receiver delays count from the sound card's position.
const DELAYS_MARK: &str = "delaysFromSoundCard";
/// Files without the mark hold delays that count from a picture 250 ms later: the pre-roll of the sound (192 ms) and
/// the way of a frame through the video layer at 24 Hz (62 ms on average).
const OLD_DELAY_ORIGIN_MS: i64 = 250;

/// Converts the delays of a file without the mark, so that the picture stays where the user put it.
fn convert_delays(file: &mut Value) {
    let Some(file) = file.as_object_mut().filter(|f| !f.contains_key(DELAYS_MARK)) else { return };
    for key in ["delayAc3Ms", "delayEac3Ms", "delayDtsMs", "delayTruehdMs"] {
        if let Some(ms) = file.get(key).and_then(Value::as_i64) {
            file.insert(key.to_string(), ms.saturating_add(OLD_DELAY_ORIGIN_MS).clamp(-1000, 1000).into());
        }
    }
}

impl Stored {
    /// The file's content; the defaults and no account when it is missing or unreadable.
    pub fn load(path: &Path) -> Stored {
        let read = || {
            let mut file: Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
            convert_delays(&mut file);
            serde_json::from_value(file).ok()
        };
        read().unwrap_or_default()
    }

    /// Writes the file whole (a half-written settings file must not exist) and readable by its owner only,
    /// since it holds an access token.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut file = serde_json::to_value(self)?;
        file[DELAYS_MARK] = true.into();
        let tmp = path.with_extension("tmp");
        // the file holds tokens: it is created readable by its owner only, not changed to it afterwards
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        std::io::Write::write_all(&mut options.open(&tmp)?, &serde_json::to_vec_pretty(&file)?)?;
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
        let mut merged: Settings = serde_json::from_value(current).unwrap_or_else(|_| self.clone());
        merged.glass_dim = merged.glass_dim.min(100);
        merged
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
        if !crate::locale::valid_zone(&merged.timezone, &crate::locale::zones()) {
            merged.timezone = old.timezone.clone();
        }
        if !crate::locale::LANGUAGES.contains(&merged.language.as_str()) {
            merged.language = old.language.clone();
        }
        if !crate::locale::TIME_FORMATS.contains(&merged.time_format.as_str()) {
            merged.time_format = old.time_format.clone();
        }
        if !crate::locale::DATE_FORMATS.contains(&merged.date_format.as_str()) {
            merged.date_format = old.date_format.clone();
        }
        if merged.watched_threshold_pct > 50 {
            merged.watched_threshold_pct = old.watched_threshold_pct;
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
        let c = Credentials { url: "u".into(), token: "SECRET".into(), user_id: "i".into(), user_name: "n".into(), token_user: None };
        assert!(!format!("{c:?}").contains("SECRET"));
    }

    #[test]
    fn the_defaults_output_dolby_vision_with_both_layers() {
        let d = Settings::default();
        assert!(d.dolby_vision && d.hdr10_plus && !d.convert_dv_to_81);
    }

    #[tokio::test]
    async fn the_language_and_the_formats_take_known_values_only() {
        let router = crate::router(crate::tests::fixture_app(None), std::path::Path::new("."));
        let (_, json) = crate::tests::post_json(router.clone(), "/api/settings", r#"{"language":"de","timeFormat":"24h","dateFormat":"dmy"}"#).await;
        assert_eq!((json["language"].as_str(), json["timeFormat"].as_str(), json["dateFormat"].as_str()), (Some("de"), Some("24h"), Some("dmy")));
        let (_, json) = crate::tests::post_json(router, "/api/settings", r#"{"language":"xx","timeFormat":"25h","dateFormat":"x","timezone":"../etc"}"#).await;
        assert_eq!((json["language"].as_str(), json["timeFormat"].as_str(), json["dateFormat"].as_str(), json["timezone"].as_str()), (Some("de"), Some("24h"), Some("dmy"), Some("")));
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
        let path = std::env::temp_dir().join(format!("lumon-settings-{}", std::process::id())).join("settings.json");
        let stored = Stored {
            settings: Settings { convert_dv_to_81: true, dolby_vision: false, ..Settings::default() },
            jellyfin: Some(Credentials { url: "http://jf".into(), token: "tok".into(), user_id: "u".into(), user_name: "n".into(), token_user: Some("u".into()) }),
            omdb_key: Some(Secret("omdb".into())),
            mdblist: Some(ratings::mdblist::Tokens { access_token: "a".into(), refresh_token: "r".into(), expires_at: 1 }),
            seerr: Some(crate::seerr::Account { url: "https://s".into(), key: Secret("k".into()), user_id: Some(2), users: Default::default() }),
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
    fn the_delays_of_an_older_file_are_converted_once() {
        let dir = std::env::temp_dir().join(format!("lumon-settings-delays-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(&path, r#"{"delayAc3Ms": 0, "delayEac3Ms": 100, "delayDtsMs": -300}"#).unwrap();
        let delays = |s: &Stored| (s.settings.delay_ac3_ms, s.settings.delay_eac3_ms, s.settings.delay_dts_ms, s.settings.delay_truehd_ms);
        let stored = Stored::load(&path);
        assert_eq!(delays(&stored), (250, 350, -50, 0), "a delay that is not in the file has the default");
        stored.save(&path).unwrap();
        assert_eq!(delays(&Stored::load(&path)), (250, 350, -50, 0));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_missing_or_broken_file_gives_the_defaults() {
        let dir = std::env::temp_dir().join(format!("lumon-settings-bad-{}", std::process::id()));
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
        assert!(Settings::default().liquid_glass, "the liquid glass is on by default");
        assert!(!base.merged(&json!({ "liquidGlass": false })).liquid_glass);
        assert_eq!(Settings::default().glass_dim, 0, "the default is the lightest glass");
        assert_eq!(base.merged(&json!({ "glassDim": 70 })).glass_dim, 70);
        assert_eq!(base.merged(&json!({ "glassDim": 4000 })).glass_dim, 100, "the dimming is at most 100 percent");
        assert!(base.merged(&json!({ "liquidGlass": "off" })).liquid_glass, "a string is not a boolean");
        assert!(!base.merged(&json!({ "passthroughTruehd": false })).passthrough_truehd);
        assert_eq!(base.merged(&json!({ "delayDtsMs": -150 })).delay_dts_ms, -150);
        assert_eq!(base.merged(&json!({ "subtitleSize": "large" })).subtitle_size, "large");
        assert_eq!(base.merged(&json!({ "delayDtsMs": "x" })).delay_dts_ms, 0, "a text is not a delay");
        assert!(base.merged(&json!({ "dolbyVision": false, "hdr10Plus": false })).convert_dv_to_81 == false, "other keys stay");
        assert!(!base.merged(&json!({ "unknown": true })).convert_dv_to_81);
        assert!(!base.merged(&json!("nonsense")).convert_dv_to_81);
    }
}
