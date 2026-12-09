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
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { dolby_vision: true, convert_dv_to_81: false, hdr10_plus: true }
    }
}

impl Settings {
    /// The settings in the file; the defaults when it is missing or unreadable.
    pub fn load(path: &Path) -> Settings {
        std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
    }

    /// Writes the file whole: a half-written settings file must not exist.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).unwrap_or_default())?;
        std::fs::rename(tmp, path)
    }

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
    let merged = app.settings.read().unwrap().merged(&update);
    if let Some(path) = &app.settings_path {
        merged.save(path).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    }
    *app.settings.write().unwrap() = merged.clone();
    Ok(Json(merged))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_defaults_output_dolby_vision_with_both_layers() {
        let d = Settings::default();
        assert!(d.dolby_vision && d.hdr10_plus && !d.convert_dv_to_81);
    }

    #[test]
    fn settings_survive_a_save_and_a_load() {
        let path = std::env::temp_dir().join(format!("lumen-settings-{}", std::process::id())).join("settings.json");
        let settings = Settings { convert_dv_to_81: true, dolby_vision: false, hdr10_plus: true };
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path), settings);
        assert!(!path.with_extension("tmp").exists());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_missing_or_broken_file_gives_the_defaults() {
        let dir = std::env::temp_dir().join(format!("lumen-settings-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(Settings::load(&dir.join("nothing.json")), Settings::default());
        std::fs::write(dir.join("broken.json"), "{ not json").unwrap();
        assert_eq!(Settings::load(&dir.join("broken.json")), Settings::default());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_update_takes_known_keys_of_the_right_kind_only() {
        let base = Settings::default();
        assert!(base.merged(&json!({ "convertDvTo81": true })).convert_dv_to_81);
        assert!(!base.merged(&json!({ "convertDvTo81": "yes" })).convert_dv_to_81, "a string is not a boolean");
        assert!(!base.merged(&json!({ "dolbyVision": false })).dolby_vision);
        assert!(base.merged(&json!({ "dolbyVision": false, "hdr10Plus": false })).convert_dv_to_81 == false, "other keys stay");
        assert!(!base.merged(&json!({ "unknown": true })).convert_dv_to_81);
        assert!(!base.merged(&json!("nonsense")).convert_dv_to_81);
    }
}
