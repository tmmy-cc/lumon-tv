//! Minimal Jellyfin client and incremental library sync.
//!
//! The server keeps a [`Library`] in step with Jellyfin: each [`Library::sync`] asks only for items
//! saved since the last run (`MinDateLastSaved`) and reconciles removals against the full id list,
//! so new titles appear without a Sync Queue plugin on the server.

mod model;
mod sync;
mod ws;

pub use model::{badges, AudioTrack, Chapter, Item, Kind, MediaInfo, MediaSegment, MediaStream, Person, SubtitleTrack, UserData, VideoTrack};
pub use sync::{Delta, Library};
pub use ws::{UserDataUpdate, WsClient, WsEvent};

use model::ApiItem;
use serde::Deserialize;
use std::collections::HashSet;
use std::io::Read;

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;

const FIELDS: &str = "Overview,Genres,MediaStreams,DateLastSaved,DateCreated,ProviderIds,CriticRating,OfficialRating,Taglines,PremiereDate,Chapters";
const PAGE: usize = 200;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Page {
    items: Vec<ApiItem>,
    total_record_count: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SegmentPage {
    #[serde(default)]
    items: Vec<ApiMediaSegment>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ApiMediaSegment {
    #[serde(rename = "Type")]
    kind: Option<String>,
    start_ticks: Option<i64>,
    end_ticks: Option<i64>,
}

/// A signed-in user: what the server needs to keep.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub token: String,
    pub user_id: String,
    pub user_name: String,
    /// The user the token belongs to; empty for an API key made in the dashboard, which belongs to none.
    pub token_user: String,
}

/// A user of the server that the box can act as.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct User {
    pub id: String,
    pub name: String,
    /// The user has a picture (`Client::user_image`).
    pub image: bool,
}

/// A Jellyfin id without dashes and in lowercase: the server writes the same id both ways.
pub fn plain_id(id: &str) -> String {
    id.replace('-', "").to_lowercase()
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ApiUser {
    id: String,
    name: String,
    #[serde(default)]
    policy: Option<ApiPolicy>,
    #[serde(default)]
    primary_image_tag: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase")]
struct ApiPolicy {
    #[serde(default)]
    is_administrator: bool,
    #[serde(default)]
    is_disabled: bool,
    #[serde(default)]
    is_hidden: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct AuthResult {
    access_token: String,
    user: ApiUser,
}

/// The `Authorization` header names this client to the server.
const AUTH_HEADER: &str = "MediaBrowser Client=\"Lumon TV\", Device=\"Lumon TV box\", DeviceId=\"lumon-coreelec\", Version=\"0.1.0\"";

/// The `Authorization` header of a signed-in request. Jellyfin 12 no longer accepts the token in `X-Emby-Token`,
/// `X-Emby-Authorization` or `api_key` on its API, only here.
pub(crate) fn token_header(token: &str) -> String {
    format!("{AUTH_HEADER}, Token=\"{token}\"")
}

/// Adds `http://` to an address typed without a scheme and drops a trailing slash.
pub fn normalize_url(address: &str) -> String {
    let address = address.trim();
    let with_scheme = if address.contains("://") { address.to_string() } else { format!("http://{address}") };
    with_scheme.trim_end_matches('/').to_string()
}

/// A readable reason that never contains what was sent (password, token).
fn describe(error: ureq::Error) -> Error {
    match error {
        ureq::Error::Status(401, _) | ureq::Error::Status(403, _) => "the server refused the user name, password or token".into(),
        ureq::Error::Status(404, _) => "the address is not a Jellyfin server".into(),
        ureq::Error::Status(code, _) => format!("the server answered {code}").into(),
        ureq::Error::Transport(t) => format!("cannot reach the server: {}", t.kind()).into(),
    }
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(15)).build()
}

/// Signs in with a user name and password and returns the access token the server created for this device.
/// The password is sent once to the server and kept nowhere.
pub fn authenticate(address: &str, username: &str, password: &str) -> Result<Session> {
    let base = normalize_url(address);
    let response = agent()
        .post(&format!("{base}/Users/AuthenticateByName"))
        .set("Authorization", AUTH_HEADER)
        .send_json(serde_json::json!({ "Username": username, "Pw": password }))
        .map_err(describe)?;
    let result: AuthResult = response.into_json()?;
    Ok(Session { token: result.access_token, token_user: result.user.id.clone(), user_id: result.user.id, user_name: result.user.name })
}

/// Checks an access token and finds its user. A token from an earlier sign-in belongs to a user. An API key made in the
/// dashboard belongs to none: the user is then the one called `username`, else the first administrator.
pub fn identify(address: &str, token: &str, username: Option<&str>) -> Result<Session> {
    let base = normalize_url(address);
    match agent().get(&format!("{base}/Users/Me")).set("Authorization", &token_header(token)).call() {
        Ok(response) => {
            let user: ApiUser = response.into_json()?;
            return Ok(Session { token: token.to_string(), token_user: user.id.clone(), user_id: user.id, user_name: user.name });
        }
        Err(error @ ureq::Error::Transport(_)) => return Err(describe(error)),
        Err(_) => {}
    }
    let users: Vec<ApiUser> = agent().get(&format!("{base}/Users")).set("Authorization", &token_header(token)).call().map_err(describe)?.into_json()?;
    let wanted = username.map(str::trim).filter(|n| !n.is_empty());
    let user = match wanted {
        Some(name) => users.into_iter().find(|u| u.name.eq_ignore_ascii_case(name)).ok_or("the server has no user of that name")?,
        None => {
            let admin = users.iter().position(|u| u.policy.as_ref().is_some_and(|p| p.is_administrator)).unwrap_or(0);
            users.into_iter().nth(admin).ok_or("the server has no users")?
        }
    };
    Ok(Session { token: token.to_string(), user_id: user.id, user_name: user.name, token_user: String::new() })
}

#[derive(Clone)]
pub struct Client {
    base: String,
    token: String,
    user_id: String,
    /// Playback is reported to the server's sessions. Jellyfin records a reported playback for the user the token belongs
    /// to, so it is off while the box acts as another user; resume points and watched flags go to the user either way.
    session_reports: bool,
    agent: ureq::Agent,
}

impl Client {
    pub fn new(base: &str, token: &str, user_id: &str) -> Self {
        Client {
            base: base.trim_end_matches('/').to_string(),
            token: token.to_string(),
            user_id: user_id.to_string(),
            session_reports: true,
            agent: ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(30)).build(),
        }
    }

    /// The same server and token acting as another user. `token_user` is the user the token belongs to (empty for an
    /// API key, which belongs to none): only acting as that user reports playback to the sessions.
    pub fn for_user(&self, user_id: &str, token_user: &str) -> Client {
        Client { user_id: user_id.to_string(), session_reports: plain_id(token_user) == plain_id(user_id), ..self.clone() }
    }

    /// The user the client acts as.
    pub fn user_id(&self) -> &str {
        &self.user_id
    }

    /// The users the box can act as: every user that is neither disabled nor hidden from the sign-in screen. Only an
    /// administrator's token or an API key may list them; another token gets an error.
    pub fn users(&self) -> Result<Vec<User>> {
        let users: Vec<ApiUser> = self.get("/Users", &[]).call().map_err(describe)?.into_json()?;
        Ok(users
            .into_iter()
            .filter(|u| u.policy.as_ref().is_none_or(|p| !p.is_disabled && !p.is_hidden))
            .map(|u| User { image: u.primary_image_tag.as_deref().is_some_and(|t| !t.is_empty()), id: u.id, name: u.name })
            .collect())
    }

    /// The picture of a user, `None` when the user has none.
    pub fn user_image(&self, user_id: &str, max_width: u32) -> Result<Option<(Vec<u8>, String)>> {
        let width = max_width.to_string();
        match self.get(&format!("/Users/{user_id}/Images/Primary"), &[("maxWidth", width.as_str()), ("quality", "90")]).call() {
            Ok(response) => {
                let content_type = response.content_type().to_string();
                let mut bytes = Vec::new();
                std::io::Read::read_to_end(&mut response.into_reader().take(8 * 1024 * 1024), &mut bytes)?;
                Ok(Some((bytes, content_type)))
            }
            Err(ureq::Error::Status(404, _)) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn get(&self, path: &str, query: &[(&str, &str)]) -> ureq::Request {
        let mut request = self
            .agent
            .get(&format!("{}{}", self.base, path))
            .set("Authorization", &token_header(&self.token));
        for (key, value) in query {
            request = request.query(key, value);
        }
        request
    }

    /// Movies and series saved since `since` (an ISO timestamp from a previous result), all of them when `None`.
    pub fn items_since(&self, since: Option<&str>) -> Result<Vec<Item>> {
        let mut out = Vec::new();
        let mut start = 0usize;
        loop {
            let start_text = start.to_string();
            let page_text = PAGE.to_string();
            let mut query = vec![
                ("UserId", self.user_id.as_str()),
                ("Recursive", "true"),
                ("IncludeItemTypes", "Movie,Series"),
                ("Fields", FIELDS),
                ("SortBy", "DateLastSaved"),
                ("StartIndex", start_text.as_str()),
                ("Limit", page_text.as_str()),
            ];
            if let Some(since) = since {
                query.push(("MinDateLastSaved", since));
            }
            let page: Page = self.get("/Items", &query).call()?.into_json()?;
            let count = page.items.len();
            out.extend(page.items.into_iter().map(Item::from));
            start += count;
            if count == 0 || start >= page.total_record_count {
                return Ok(out);
            }
        }
    }

    /// Ids and current `UserData` (watched flag, resume position, last-played timestamp) of every movie and series.
    pub fn all_user_data(&self) -> Result<std::collections::HashMap<String, UserData>> {
        let mut out = std::collections::HashMap::new();
        let mut start = 0usize;
        loop {
            let start_text = start.to_string();
            let page: Page = self
                .get(
                    "/Items",
                    &[
                        ("UserId", self.user_id.as_str()),
                        ("Recursive", "true"),
                        ("IncludeItemTypes", "Movie,Series"),
                        ("Fields", ""),
                        ("StartIndex", start_text.as_str()),
                        ("Limit", "1000"),
                    ],
                )
                .call()?
                .into_json()?;
            let count = page.items.len();
            for item in page.items {
                out.insert(item.id.to_lowercase(), item.user_data.unwrap_or_default());
            }
            start += count;
            if count == 0 || start >= page.total_record_count {
                return Ok(out);
            }
        }
    }

    /// Ids of every movie and series on the server.
    pub fn all_ids(&self) -> Result<HashSet<String>> {
        Ok(self.all_user_data()?.into_keys().collect())
    }

    /// The movies and series the user marked as favourites.
    pub fn favourites(&self) -> Result<Vec<Item>> {
        let page: Page = self
            .get(
                "/Items",
                &[("UserId", self.user_id.as_str()), ("Recursive", "true"), ("IncludeItemTypes", "Movie,Series"), ("Filters", "IsFavorite"), ("Fields", FIELDS), ("SortBy", "SortName")],
            )
            .call()?
            .into_json()?;
        Ok(page.items.into_iter().map(Item::from).collect())
    }

    /// Items with a resume point, newest first: the "Continue Watching" row.
    pub fn resume(&self, limit: usize) -> Result<Vec<Item>> {
        let limit = limit.to_string();
        let page: Page = self
            .get(
                "/UserItems/Resume",
                &[("UserId", self.user_id.as_str()), ("MediaTypes", "Video"), ("Limit", limit.as_str()), ("Fields", FIELDS)],
            )
            .call()?
            .into_json()?;
        Ok(page.items.into_iter().map(Item::from).collect())
    }

    /// Records where playback stopped (`None` clears the resume point). The item stays unwatched.
    /// Includes `LastPlayedDate` when saving a resume point so Jellyfin orders it first in "Continue Watching".
    pub fn set_position(&self, id: &str, position_ms: Option<u64>) -> Result<()> {
        let ticks = position_ms.unwrap_or(0).saturating_mul(10_000);
        let body = if position_ms.is_some_and(|ms| ms > 0) {
            serde_json::json!({
                "PlaybackPositionTicks": ticks,
                "LastPlayedDate": utc_now_iso8601(),
            })
        } else {
            serde_json::json!({ "PlaybackPositionTicks": ticks })
        };
        self.agent
            .post(&format!("{}/UserItems/{id}/UserData", self.base))
            .set("Authorization", &token_header(&self.token))
            .query("userId", &self.user_id)
            .send_json(body)?;
        Ok(())
    }

    /// Marks an item as watched (which also clears its resume point) or as not seen.
    pub fn set_played(&self, id: &str, played: bool) -> Result<()> {
        let url = format!("{}/UserPlayedItems/{id}", self.base);
        let request = if played { self.agent.post(&url) } else { self.agent.delete(&url) };
        request.set("Authorization", &token_header(&self.token)).query("userId", &self.user_id).call()?;
        Ok(())
    }

    /// Reports playback start to Jellyfin so active sessions and "Played Recently" stay in sync across clients.
    pub fn report_playback_start(&self, id: &str, position_ms: u64) -> Result<()> {
        if !self.session_reports {
            return Ok(());
        }
        let ticks = position_ms.saturating_mul(10_000);
        self.agent
            .post(&format!("{}/Sessions/Playing", self.base))
            .set("Authorization", &token_header(&self.token))
            .send_json(serde_json::json!({
                "ItemId": id,
                "PositionTicks": ticks,
                "IsPaused": false,
                "CanSeek": true,
                "PlayMethod": "DirectPlay",
            }))?;
        Ok(())
    }

    /// Reports live playback progress / pause state to Jellyfin.
    pub fn report_playback_progress(&self, id: &str, position_ms: u64, paused: bool) -> Result<()> {
        if !self.session_reports {
            return Ok(());
        }
        let ticks = position_ms.saturating_mul(10_000);
        self.agent
            .post(&format!("{}/Sessions/Playing/Progress", self.base))
            .set("Authorization", &token_header(&self.token))
            .send_json(serde_json::json!({
                "ItemId": id,
                "PositionTicks": ticks,
                "IsPaused": paused,
                "CanSeek": true,
                "PlayMethod": "DirectPlay",
            }))?;
        Ok(())
    }

    /// Reports playback stop to Jellyfin so resume points and watched/recently-played lists update immediately.
    pub fn report_playback_stopped(&self, id: &str, position_ms: u64) -> Result<()> {
        if !self.session_reports {
            return Ok(());
        }
        let ticks = position_ms.saturating_mul(10_000);
        self.agent
            .post(&format!("{}/Sessions/Playing/Stopped", self.base))
            .set("Authorization", &token_header(&self.token))
            .send_json(serde_json::json!({
                "ItemId": id,
                "PositionTicks": ticks,
            }))?;
        Ok(())
    }

    /// Connects a WebSocket to this Jellyfin server for real-time `UserDataChanged` and `LibraryChanged` events.
    pub fn connect_websocket(&self) -> Result<WsClient> {
        WsClient::connect(&self.base, &self.token, "lumon-coreelec")
    }

    /// URL of the original file; the server answers range requests, which the player uses to seek.
    pub fn stream_url(&self, id: &str) -> String {
        format!("{}/Videos/{}/stream?static=true&api_key={}", self.base, id, self.token)
    }

    /// The episodes of a series in order of season and number.
    pub fn episodes(&self, series_id: &str) -> Result<Vec<Item>> {
        let page: Page = self
            .get(&format!("/Shows/{series_id}/Episodes"), &[("UserId", self.user_id.as_str()), ("Fields", FIELDS)])
            .call()?
            .into_json()?;
        let mut episodes: Vec<Item> = page.items.into_iter().map(Item::from).collect();
        episodes.sort_by_key(|e| (e.season.unwrap_or(0), e.episode.unwrap_or(0)));
        Ok(episodes)
    }

    /// One item with all the fields the details page shows.
    pub fn item(&self, id: &str) -> Result<Item> {
        let item: ApiItem = self.get(&format!("/Users/{}/Items/{id}", self.user_id), &[]).call()?.into_json()?;
        Ok(item.into())
    }

    /// The cast and crew of an item (the single-item endpoint sends them with every answer).
    pub fn people(&self, id: &str) -> Result<Vec<Person>> {
        Ok(self.item(id)?.people)
    }

    /// Timed segments (such as `intro` and `outro`) from Jellyfin's MediaSegments API (`/MediaSegments/{id}`).
    /// Returns an empty list when the server does not expose the endpoint or has no segments for the item.
    pub fn media_segments(&self, id: &str) -> Vec<MediaSegment> {
        let Ok(response) = self.get(&format!("/MediaSegments/{id}"), &[]).call() else {
            return Vec::new();
        };
        let Ok(page) = response.into_json::<SegmentPage>() else {
            return Vec::new();
        };
        page.items
            .into_iter()
            .filter_map(|s| {
                let kind = s.kind?.trim().to_lowercase();
                if kind.is_empty() {
                    return None;
                }
                let start_ms = s.start_ticks.unwrap_or(0).max(0) / 10_000;
                let end_ms = s.end_ticks.unwrap_or(0).max(0) / 10_000;
                (end_ms > start_ms).then_some(MediaSegment { kind, start_ms, end_ms })
            })
            .collect()
    }

    /// An image of an item (`Primary`, `Backdrop`, `Thumb` or `Logo`) as the server has it, at most `max_width` wide.
    /// `None` when the item has no such image.
    pub fn image(&self, id: &str, kind: &str, max_width: u32) -> Result<Option<(Vec<u8>, String)>> {
        let width = max_width.to_string();
        match self.get(&format!("/Items/{id}/Images/{kind}"), &[("maxWidth", width.as_str()), ("quality", "90")]).call() {
            Ok(response) => {
                let content_type = response.content_type().to_string();
                let mut bytes = Vec::new();
                std::io::Read::read_to_end(&mut response.into_reader().take(32 * 1024 * 1024), &mut bytes)?;
                Ok(Some((bytes, content_type)))
            }
            Err(ureq::Error::Status(404, _)) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub fn image_url(&self, id: &str, kind: &str, max_width: u32) -> String {
        format!("{}/Items/{}/Images/{}?maxWidth={}", self.base, id, kind, max_width)
    }
}

/// Formats the current UTC wall-clock time as an ISO-8601 timestamp (`YYYY-MM-DDTHH:MM:SSZ`).
pub fn utc_now_iso8601() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format_unix_utc(secs)
}

fn format_unix_utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;
    // Howard Hinnant's civil-from-days algorithm.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{min:02}:{sec:02}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::io::{Read, Write};

    /// Answers one request with `status` and `body`; returns the base URL and the request as received.
    fn answer_once(status: &'static str, body: &'static str) -> (String, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            // the whole request first: headers, then as many body bytes as Content-Length says
            let mut received = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = stream.read(&mut buf).unwrap();
                received.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&received).to_string();
                if let Some(end) = text.find("\r\n\r\n") {
                    let length = text[..end].to_lowercase().lines().find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap())).unwrap_or(0);
                    if received.len() >= end + 4 + length {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            let request = String::from_utf8_lossy(&received).to_string();
            let _ = stream.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
            request
        });
        (url, handle)
    }

    #[test]
    fn formats_unix_timestamps_as_utc_iso8601() {
        assert_eq!(format_unix_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_unix_utc(1_709_164_800), "2024-02-29T00:00:00Z");
        assert_eq!(format_unix_utc(1_797_202_410), "2026-12-13T22:53:30Z");
    }

    #[test]
    fn set_position_includes_last_played_date_when_saving_resume_point() {
        let (base, handle) = answer_once("200 OK", "{}");
        let client = Client::new(&base, "tok", "usr");
        client.set_position("item1", Some(120_000)).unwrap();
        let req = handle.join().unwrap();
        assert!(req.contains("\"PlaybackPositionTicks\":1200000000"), "{req}");
        assert!(req.contains("\"LastPlayedDate\":\""), "{req}");
    }

    #[test]
    fn addresses_get_a_scheme_and_lose_the_trailing_slash() {
        assert_eq!(normalize_url("192.168.1.5:8096"), "http://192.168.1.5:8096");
        assert_eq!(normalize_url(" https://jf.example/ "), "https://jf.example");
    }

    #[test]
    fn signing_in_returns_the_token_and_sends_the_credentials_once_in_the_body() {
        let (url, request) = answer_once("200 OK", r#"{"AccessToken":"tok123","User":{"Id":"u1","Name":"thomas"},"ServerId":"s"}"#);
        let session = authenticate(&url, "thomas", "s3cret").unwrap();
        assert_eq!(session, Session { token: "tok123".into(), user_id: "u1".into(), user_name: "thomas".into(), token_user: "u1".into() });
        let request = request.join().unwrap();
        assert!(request.starts_with("POST /Users/AuthenticateByName"), "{request}");
        assert!(request.to_lowercase().contains("authorization: mediabrowser client=\"lumon tv\""));
        assert!(!request.to_lowercase().contains("x-emby"), "{request}");
        assert!(request.contains(r#""Username":"thomas""#) && request.contains(r#""Pw":"s3cret""#));
    }

    #[test]
    fn a_wrong_password_gives_a_reason_without_the_password() {
        let (url, _) = answer_once("401 Unauthorized", "{}");
        let error = authenticate(&url, "thomas", "s3cret").unwrap_err().to_string();
        assert!(error.contains("refused"), "{error}");
        assert!(!error.contains("s3cret"));
    }

    #[test]
    fn a_token_is_checked_by_asking_who_it_belongs_to() {
        let (url, request) = answer_once("200 OK", r#"{"Id":"u9","Name":"kodi"}"#);
        let session = identify(&url, "apikey", None).unwrap();
        assert_eq!((session.user_id.as_str(), session.user_name.as_str(), session.token.as_str()), ("u9", "kodi", "apikey"));
        let request = request.join().unwrap();
        assert!(request.starts_with("GET /Users/Me") && request.to_lowercase().contains("authorization: mediabrowser ") && request.contains("Token=\"apikey\""), "{request}");
        assert!(!request.to_lowercase().contains("x-emby"), "{request}");
    }

    #[test]
    fn the_users_leave_out_disabled_and_hidden_ones_and_say_who_has_a_picture() {
        let (url, request) = answer_once("200 OK", r#"[{"Id":"a1","Name":"Thomas","PrimaryImageTag":"t","Policy":{"IsAdministrator":true}},
            {"Id":"b2","Name":"Kids","Policy":{"IsAdministrator":false}},{"Id":"c3","Name":"Old","Policy":{"IsDisabled":true}},{"Id":"d4","Name":"Service","Policy":{"IsHidden":true}}]"#);
        let users = Client::new(&url, "tok", "a1").users().unwrap();
        assert_eq!(users, [User { id: "a1".into(), name: "Thomas".into(), image: true }, User { id: "b2".into(), name: "Kids".into(), image: false }]);
        assert!(request.join().unwrap().starts_with("GET /Users "));
    }

    #[test]
    fn acting_as_another_user_asks_for_that_user_and_reports_no_playback_sessions() {
        let (url, request) = answer_once("200 OK", r#"{"Items":[],"TotalRecordCount":0}"#);
        let owner = Client::new(&url, "tok", "a1");
        let other = owner.for_user("b2", "A-1");
        assert_eq!(other.user_id(), "b2");
        other.report_playback_start("m1", 0).unwrap();
        other.report_playback_progress("m1", 0, false).unwrap();
        other.report_playback_stopped("m1", 0).unwrap();
        other.favourites().unwrap();
        let request = request.join().unwrap();
        assert!(request.starts_with("GET /Items?UserId=b2"), "only the list was asked for: {request}");
        assert!(owner.for_user("a1", "A-1").session_reports, "the token's own user still reports");
        assert!(!owner.for_user("a1", "").session_reports, "an API key belongs to no user");
    }

    /// A server that answers the requests of a test one after the other.
    fn answer_each(answers: Vec<(&'static str, &'static str)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut lines = Vec::new();
            for (status, body) in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap();
                lines.push(String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or("").to_string());
                let _ = stream.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
            }
            lines
        });
        (url, handle)
    }

    const USERS: &str = r#"[{"Id":"u1","Name":"clara","Policy":{"IsAdministrator":false}},{"Id":"u2","Name":"Thommy","Policy":{"IsAdministrator":true}}]"#;

    #[test]
    fn an_api_key_has_no_user_so_the_named_one_or_the_first_administrator_is_taken() {
        let (url, lines) = answer_each(vec![("400 Bad Request", "{}"), ("200 OK", USERS)]);
        let session = identify(&url, "key", Some("thommy")).unwrap();
        assert_eq!((session.user_id.as_str(), session.user_name.as_str()), ("u2", "Thommy"));
        assert!(lines.join().unwrap()[1].starts_with("GET /Users "));
        let (url, _) = answer_each(vec![("400 Bad Request", "{}"), ("200 OK", USERS)]);
        assert_eq!(identify(&url, "key", None).unwrap().user_id, "u2", "the administrator");
        let (url, _) = answer_each(vec![("400 Bad Request", "{}"), ("200 OK", USERS)]);
        assert!(identify(&url, "key", Some("nobody")).unwrap_err().to_string().contains("no user of that name"));
        let (url, _) = answer_each(vec![("401 Unauthorized", "{}"), ("401 Unauthorized", "{}")]);
        assert!(identify(&url, "bad", None).unwrap_err().to_string().contains("refused"));
    }

    #[test]
    fn an_unreachable_server_is_reported_without_the_address_details() {
        let error = identify("http://127.0.0.1:1", "t", None).unwrap_err().to_string();
        assert!(error.contains("cannot reach"), "{error}");
    }

    #[test]
    fn stream_url_points_at_the_original_file_with_the_token() {
        let client = Client::new("http://jf.example/", "tok", "user");
        assert_eq!(client.stream_url("abc"), "http://jf.example/Videos/abc/stream?static=true&api_key=tok");
    }

    #[test]
    fn episodes_come_back_in_order_of_season_and_number() {
        let body = r#"{"Items":[
            {"Id":"B","Type":"Episode","Name":"Two","ParentIndexNumber":1,"IndexNumber":2},
            {"Id":"C","Type":"Episode","Name":"Three","ParentIndexNumber":2,"IndexNumber":1},
            {"Id":"A","Type":"Episode","Name":"One","ParentIndexNumber":1,"IndexNumber":1}],"TotalRecordCount":3}"#;
        let (url, request) = answer_once("200 OK", body);
        let episodes = Client::new(&url, "tok", "user").episodes("S1").unwrap();
        assert_eq!(episodes.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["One", "Two", "Three"]);
        assert!(request.join().unwrap().starts_with("GET /Shows/S1/Episodes?UserId=user"));
    }

    #[test]
    fn an_image_comes_with_its_type_and_a_missing_one_is_none() {
        let (url, request) = answer_once("200 OK", "JPEGDATA");
        let image = Client::new(&url, "tok", "user").image("abc", "Backdrop", 1920).unwrap().unwrap();
        assert_eq!(image.0, b"JPEGDATA");
        assert!(request.join().unwrap().starts_with("GET /Items/abc/Images/Backdrop?maxWidth=1920"));
        let (url, _) = answer_once("404 Not Found", "");
        assert!(Client::new(&url, "tok", "user").image("abc", "Logo", 600).unwrap().is_none());
    }

    #[test]
    fn favourites_are_asked_for_with_the_favourite_filter() {
        let (url, request) = answer_once("200 OK", r#"{"Items":[{"Id":"A","Type":"Movie","Name":"Alpha"}],"TotalRecordCount":1}"#);
        let items = Client::new(&url, "tok", "user").favourites().unwrap();
        assert_eq!(items.len(), 1);
        let request = request.join().unwrap();
        assert!(request.contains("Filters=IsFavorite") && request.contains("IncludeItemTypes=Movie%2CSeries"), "{request}");
    }
}
