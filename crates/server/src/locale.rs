//! Language, time zone and the formats of times and dates: the zones the box knows and the zone it is set to.
//!
//! The settings (`timezone`, `language`, `timeFormat`, `dateFormat`) are in `settings.rs`; the page formats every time
//! itself. An empty `timezone` follows the box: its zone comes from `LUMON_TIMEZONE` (the supervisor reads it from the
//! box's own setting), else `TZ`, else UTC.

use crate::App;
use axum::{extract::State, Json};
use serde_json::{json, Value};
use std::path::Path;

/// Where the zone names are listed (one line per zone: countries, coordinates, name, comment).
const ZONE_TABLES: [&str; 2] = ["/usr/share/zoneinfo/zone1970.tab", "/usr/share/zoneinfo/tzdata.zi"];

pub const LANGUAGES: [&str; 2] = ["en", "de"];
pub const TIME_FORMATS: [&str; 2] = ["12h", "24h"];
pub const DATE_FORMATS: [&str; 3] = ["mdy", "dmy", "ymd"];

/// The names in a `zone1970.tab`, sorted; `UTC` is always among them.
pub fn parse_zones(table: &str) -> Vec<String> {
    let mut zones: Vec<String> = table
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split('\t').nth(2))
        .map(str::to_string)
        .collect();
    zones.push("UTC".to_string());
    zones.sort();
    zones.dedup();
    zones
}

/// The zones of the system's tables.
pub fn zones() -> Vec<String> {
    for table in ZONE_TABLES {
        if table.ends_with(".tab") {
            if let Ok(text) = std::fs::read_to_string(table) {
                return parse_zones(&text);
            }
        }
    }
    vec!["UTC".to_string()]
}

/// A zone name that is safe to take over: a listed zone, or empty for the box's own.
pub fn valid_zone(name: &str, zones: &[String]) -> bool {
    name.is_empty() || zones.iter().any(|z| z == name)
}

/// The zone of the box: `LUMON_TIMEZONE`, else `TIMEZONE` (from CoreELEC's timezone file), else `TZ`, else UTC.
pub fn system_zone() -> String {
    ["LUMON_TIMEZONE", "TIMEZONE", "TZ"].iter().filter_map(|k| std::env::var(k).ok()).map(|v| v.trim().trim_start_matches(':').to_string()).find(|v| !v.is_empty()).unwrap_or_else(|| "UTC".to_string())
}

/// The value the supervisor passes: the `TIMEZONE=` line of the box's settings file.
pub fn zone_from_file(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()?.lines().find_map(|l| l.trim().strip_prefix("TIMEZONE=").map(|v| v.trim().to_string())).filter(|v| !v.is_empty())
}

/// What the page needs besides the settings: the zone in effect, the box's own and the list to choose from.
pub async fn get(State(app): State<App>) -> Json<Value> {
    let chosen = app.settings.read().unwrap().timezone.clone();
    let system = system_zone();
    Json(json!({
        "timezone": if chosen.is_empty() { system.clone() } else { chosen },
        "systemTimezone": system,
        "timezones": zones(),
        "languages": LANGUAGES,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &str = "# comment\nDE\t+5230+01322\tEurope/Berlin\tGermany (most areas)\nUS,CA\t+4531-07334\tAmerica/Toronto\tEastern\nGB\t+513030-0000731\tEurope/London\t\n";

    #[test]
    fn the_zones_are_read_from_the_table_sorted_with_utc() {
        assert_eq!(parse_zones(TABLE), ["America/Toronto", "Europe/Berlin", "Europe/London", "UTC"]);
        assert_eq!(parse_zones(""), ["UTC"]);
    }

    #[test]
    fn only_listed_zones_or_none_are_valid() {
        let zones = parse_zones(TABLE);
        assert!(valid_zone("", &zones) && valid_zone("Europe/Berlin", &zones));
        assert!(!valid_zone("Europe/Atlantis", &zones) && !valid_zone("../../etc/passwd", &zones));
    }

    #[test]
    fn the_zone_of_the_box_is_read_from_its_settings_file() {
        let path = std::env::temp_dir().join("lumon-timezone-test");
        std::fs::write(&path, "TIMEZONE=Europe/Berlin").unwrap();
        assert_eq!(zone_from_file(&path).as_deref(), Some("Europe/Berlin"));
        std::fs::write(&path, "OTHER=1\n").unwrap();
        assert_eq!(zone_from_file(&path), None);
    }
}
