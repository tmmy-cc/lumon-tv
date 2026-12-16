//! The shutdown dialog: power off, restart, or leave for Kodi. Each action runs a command of the system, which
//! the environment can replace (LUMON_POWER_OFF, LUMON_POWER_REBOOT, LUMON_POWER_KODI).

use crate::App;
use axum::{extract::State, http::StatusCode, Json};
use serde::Deserialize;
use serde_json::{json, Value};

/// The shell commands behind the actions; an empty one means the action is not offered.
#[derive(Clone, Debug)]
pub struct Commands {
    pub off: String,
    pub reboot: String,
    pub kodi: String,
}

impl Default for Commands {
    fn default() -> Commands {
        Commands { off: String::new(), reboot: String::new(), kodi: String::new() }
    }
}

impl Commands {
    pub fn from_env() -> Commands {
        let var = |name: &str, default: &str| std::env::var(name).unwrap_or_else(|_| default.to_string());
        Commands {
            off: var("LUMON_POWER_OFF", "systemctl poweroff"),
            reboot: var("LUMON_POWER_REBOOT", "systemctl reboot"),
            kodi: var("LUMON_POWER_KODI", "systemctl start kodi"),
        }
    }

    fn command(&self, action: &str) -> Option<&str> {
        let command = match action {
            "poweroff" => &self.off,
            "reboot" => &self.reboot,
            "kodi" => &self.kodi,
            _ => return None,
        };
        (!command.is_empty()).then_some(command.as_str())
    }
}

#[derive(Deserialize)]
pub struct Request {
    pub action: String,
}

/// The actions the dialog offers.
pub async fn get(State(app): State<App>) -> Json<Value> {
    let offered: Vec<&str> = ["poweroff", "reboot", "kodi"].into_iter().filter(|a| app.power.command(a).is_some()).collect();
    Json(json!({ "actions": offered }))
}

/// Runs an action a moment after the answer is sent, so the page can still show that it was accepted.
pub async fn post(State(app): State<App>, Json(request): Json<Request>) -> Result<Json<Value>, StatusCode> {
    let command = app.power.command(&request.action).ok_or(StatusCode::NOT_FOUND)?.to_string();
    // a running playback ends first, so the display and the sound card are released
    if let Some(player) = app.player.lock().unwrap().take() {
        drop(player);
    }
    if request.action == "poweroff" && app.settings.read().unwrap().cec_standby {
        app.cec.standby();
    }
    eprintln!("power: {}", request.action);
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(800)).await;
        match tokio::process::Command::new("sh").arg("-c").arg(&command).status().await {
            Ok(status) if status.success() => {}
            Ok(status) => eprintln!("power: the command ended with {status}"),
            Err(error) => eprintln!("power: the command did not start: {error}"),
        }
    });
    Ok(Json(json!({ "ok": true, "action": request.action })))
}

#[cfg(test)]
mod tests {
    use crate::tests::{fixture_app, get_json, post_json};
    use crate::{power::Commands, router};
    use axum::http::StatusCode;

    fn app_with(off: &str, reboot: &str, kodi: &str) -> axum::Router {
        let mut state = fixture_app(None);
        state.power = Commands { off: off.into(), reboot: reboot.into(), kodi: kodi.into() };
        router(state, &std::env::temp_dir())
    }

    #[tokio::test]
    async fn the_dialog_offers_the_actions_that_have_a_command() {
        let json = get_json(app_with("x", "", "y"), "/api/power").await;
        assert_eq!(json["actions"], serde_json::json!(["poweroff", "kodi"]));
    }

    #[tokio::test]
    async fn an_action_runs_its_command_after_the_answer() {
        let marker = std::env::temp_dir().join(format!("lumon-power-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let app = app_with(&format!("echo off > {}", marker.display()), "", "");
        let (status, json) = post_json(app, "/api/power", r#"{"action":"poweroff"}"#).await;
        assert_eq!((status, json["ok"].clone()), (StatusCode::OK, true.into()));
        assert!(!marker.exists(), "the answer comes first");
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        assert_eq!(std::fs::read_to_string(&marker).unwrap().trim(), "off");
        let _ = std::fs::remove_file(marker);
    }

    #[tokio::test]
    async fn an_unknown_or_unconfigured_action_is_not_found_and_runs_nothing() {
        let (status, _) = post_json(app_with("x", "x", "x"), "/api/power", r#"{"action":"format"}"#).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = post_json(app_with("x", "", "x"), "/api/power", r#"{"action":"reboot"}"#).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
}
