//! The Seerr account of the box and a proxy for the calls the UI needs (see docs/seerr.md): discover lists, search,
//! the details of a title with the state of its requests, the list of requests and creating a request. The API key
//! stays on the server: the page talks to `/api/seerr/...` and never sees it, and it appears in no error and no log.
//!
//! What Seerr answers is turned into small cards (`Card`, `Detail`, `RequestItem`) so that the UI does not depend on
//! TMDB's field names; the pure mapping functions are tested against sample answers of the OpenAPI document.

use crate::settings::Secret;
use crate::App;
use axum::{
    extract::{Path, Query, State as AxumState},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long a discover list is kept before Seerr is asked again.
const DISCOVER_TTL: Duration = Duration::from_secs(600);

/// The account kept in the settings file: the address of Seerr, its API key and, optionally, the Seerr user the box acts as.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub url: String,
    pub key: Secret,
    /// The Seerr user id sent as `X-API-User`; without it Seerr acts as its first administrator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<u32>,
    /// The Seerr user to act as for a Jellyfin user (Jellyfin user id -> Seerr user id); empty for now. A Jellyfin user
    /// that is not in it acts as `user_id`, and without that as the administrator.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub users: std::collections::BTreeMap<String, u32>,
}

impl Account {
    /// The Seerr user the box acts as for this Jellyfin user: `X-Api-User` is sent only when there is one.
    pub fn acting_user(&self, jellyfin_user: Option<&str>) -> Option<u32> {
        jellyfin_user.and_then(|j| self.users.get(j).copied()).or(self.user_id)
    }
}

impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Account {{ url: {:?}, user_id: {:?}, key: <hidden> }}", self.url, self.user_id)
    }
}

/// The account, the answers kept for a while and the addresses tests replace.
#[derive(Clone)]
pub struct State {
    pub account: Arc<std::sync::RwLock<Option<Account>>>,
    /// Another address for the TMDB images than the public one (LUMON_TMDB_IMAGE_BASE), for tests.
    pub image_base: Option<String>,
    discover: Arc<Mutex<HashMap<String, (Instant, Value)>>>,
    /// Titles of the requests list, by `kind/tmdbId`: a request carries only the TMDB id.
    titles: Arc<Mutex<HashMap<String, (String, Option<String>)>>>,
}

impl State {
    pub fn new(account: Option<Account>, image_base: Option<String>) -> State {
        State { account: Arc::new(std::sync::RwLock::new(account)), image_base, discover: Arc::default(), titles: Arc::default() }
    }
}

/// Why a call failed; its text is shown on the TV and contains no key.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// No account is set up.
    NotSet,
    /// Seerr refused the key (401) or the user may not do this (403).
    Refused(String),
    /// Seerr answered with another error status and this message.
    Status(u16, String),
    /// Seerr did not answer.
    Down,
}

impl Error {
    fn status(&self) -> StatusCode {
        match self {
            Error::NotSet => StatusCode::NOT_FOUND,
            Error::Refused(_) => StatusCode::UNAUTHORIZED,
            Error::Status(404, _) => StatusCode::NOT_FOUND,
            Error::Status(409, _) => StatusCode::CONFLICT,
            Error::Status(_, _) | Error::Down => StatusCode::BAD_GATEWAY,
        }
    }
    /// The error with the key taken out of its text, should Seerr echo it.
    fn scrubbed(self, key: &str) -> Error {
        let clean = |m: String| if key.is_empty() { m } else { m.replace(key, "…") };
        match self {
            Error::Refused(m) => Error::Refused(clean(m)),
            Error::Status(c, m) => Error::Status(c, clean(m)),
            other => other,
        }
    }
    fn message(&self) -> String {
        match self {
            Error::NotSet => "Seerr is not set up on this box".into(),
            Error::Refused(m) => m.clone(),
            Error::Status(code, m) if m.is_empty() => format!("Seerr answered {code}"),
            Error::Status(_, m) => m.clone(),
            Error::Down => "Seerr does not answer".into(),
        }
    }
}

type Failure = (StatusCode, Json<Value>);

impl From<Error> for Failure {
    fn from(error: Error) -> Failure {
        (error.status(), Json(json!({ "error": error.message() })))
    }
}

/// An address as the user types it: with a scheme, without a trailing slash and without `/api/v1`.
pub fn normalize_url(input: &str) -> Option<String> {
    let input = input.trim();
    let (scheme, rest) = match input.split_once("://") {
        Some((scheme, rest)) => (scheme, rest),
        None => ("https", input),
    };
    if scheme != "https" && scheme != "http" {
        return None;
    }
    let rest = rest.trim_end_matches('/');
    let rest = rest.strip_suffix("/api/v1").unwrap_or(rest).trim_end_matches('/');
    if rest.is_empty() || rest.starts_with('/') || rest.contains(char::is_whitespace) {
        return None;
    }
    Some(format!("{scheme}://{rest}"))
}

/// A client for one account. Blocking: call it on a blocking thread.
pub struct Client {
    base: String,
    key: String,
    user: Option<u32>,
    agent: ureq::Agent,
}

impl Client {
    pub fn new(account: &Account, jellyfin_user: Option<&str>) -> Client {
        Client {
            base: account.url.trim_end_matches('/').to_string(),
            key: account.key.0.clone(),
            user: account.acting_user(jellyfin_user),
            agent: ureq::AgentBuilder::new().timeout(Duration::from_secs(15)).build(),
        }
    }

    fn request(&self, method: &str, path: &str) -> ureq::Request {
        let mut request = self.agent.request(method, &format!("{}/api/v1{path}", self.base)).set("X-Api-Key", &self.key).set("Accept", "application/json");
        if let Some(user) = self.user {
            request = request.set("X-Api-User", &user.to_string());
        }
        request
    }

    fn finish(response: Result<ureq::Response, ureq::Error>) -> Result<Value, Error> {
        match response {
            // a 204 (a deleted request) has no body
            Ok(r) => {
                let body = r.into_string().map_err(|_| Error::Down)?;
                if body.trim().is_empty() {
                    return Ok(Value::Null);
                }
                serde_json::from_str(&body).map_err(|_| Error::Status(502, "Seerr sent an answer that is not JSON".into()))
            }
            Err(ureq::Error::Status(code, r)) => {
                let message = r.into_json::<Value>().ok().and_then(|b| b.get("message").or_else(|| b.get("error")).and_then(Value::as_str).map(str::to_string)).unwrap_or_default();
                Err(match code {
                    // Seerr answers 403 for a key it does not know and for a user who may not do this, and 401 for a
                    // request that the user may not delete; its own message says which
                    401 | 403 => Error::Refused(if message.is_empty() { "Seerr refused the API key or does not allow this".into() } else { message }),
                    _ => Error::Status(code, message),
                })
            }
            Err(_) => Err(Error::Down),
        }
    }

    pub fn get(&self, path: &str) -> Result<Value, Error> {
        Self::finish(self.request("GET", path).call()).map_err(|e| e.scrubbed(&self.key))
    }

    pub fn post(&self, path: &str, body: &Value) -> Result<Value, Error> {
        Self::finish(self.request("POST", path).send_json(body.clone())).map_err(|e| e.scrubbed(&self.key))
    }

    pub fn delete(&self, path: &str) -> Result<Value, Error> {
        Self::finish(self.request("DELETE", path).call()).map_err(|e| e.scrubbed(&self.key))
    }
}

// ---- mapping of Seerr's answers ------------------------------------------------------------------------------------

/// The state of a title or a season for the TV: `none` (can be requested), `pending` (waits for approval), `processing`
/// (approved, being fetched), `partial`, `available`, `blocklisted`. Seerr's `MediaStatus` is 1 unknown, 2 pending,
/// 3 processing, 4 partially available, 5 available, 6 blocklisted, 7 deleted.
pub fn media_state(status: Option<u64>) -> &'static str {
    match status {
        Some(2) => "pending",
        Some(3) => "processing",
        Some(4) => "partial",
        Some(5) => "available",
        Some(6) => "blocklisted",
        _ => "none",
    }
}

/// The state of a request: Seerr's `MediaRequestStatus` is 1 pending approval, 2 approved, 3 declined, 4 failed, 5 completed.
pub fn request_state(status: Option<u64>) -> &'static str {
    match status {
        Some(1) => "pending",
        Some(2) => "approved",
        Some(3) => "declined",
        Some(4) => "failed",
        Some(5) => "completed",
        _ => "pending",
    }
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string)
}

fn year(date: Option<String>) -> Option<u32> {
    date?.get(..4)?.parse().ok()
}

/// `movie` or `show`, from Seerr's `mediaType` (`movie`, `tv`); anything else (a person, a collection) is not a title.
fn kind_of(media_type: &str) -> Option<&'static str> {
    match media_type {
        "movie" => Some("movie"),
        "tv" => Some("show"),
        _ => None,
    }
}

/// One title of a discover list or a search, as the UI shows it.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Card {
    pub kind: &'static str,
    pub tmdb_id: u64,
    pub title: String,
    pub year: Option<u32>,
    pub overview: String,
    /// The TMDB path of the poster (`/abc.jpg`); the picture is `/api/seerr/img/<size>/abc.jpg`.
    pub poster: Option<String>,
    pub backdrop: Option<String>,
    pub score: Option<f64>,
    pub state: &'static str,
    /// The id of the title in the Jellyfin library, when Seerr links it and the library has it (see `resolve`).
    pub library_id: Option<String>,
    /// What Seerr stores as `jellyfinMediaId`; becomes `library_id` once the library confirms it.
    #[serde(skip)]
    pub jellyfin_id: Option<String>,
}

impl Card {
    /// Keeps the Jellyfin id only when the library has it: a stale link must not open a page that is not there.
    pub fn resolve(&mut self, in_library: &dyn Fn(&str) -> bool) {
        self.library_id = self.jellyfin_id.clone().filter(|id| in_library(id));
    }
}

/// A result of `/discover/*` or `/search`; `default_kind` is for lists that carry no `mediaType`.
pub fn card(v: &Value, default_kind: Option<&str>) -> Option<Card> {
    let media_type = v.get("mediaType").and_then(Value::as_str).or(default_kind)?;
    let kind = kind_of(media_type)?;
    let title = text(v, "title").or_else(|| text(v, "name"))?;
    Some(Card {
        kind,
        tmdb_id: v.get("id")?.as_u64()?,
        title,
        year: year(text(v, "releaseDate").or_else(|| text(v, "firstAirDate"))),
        overview: text(v, "overview").unwrap_or_default(),
        poster: text(v, "posterPath"),
        backdrop: text(v, "backdropPath"),
        score: v.get("voteAverage").and_then(Value::as_f64).filter(|s| *s > 0.0).map(|s| (s * 10.0).round() / 10.0),
        state: media_state(v.pointer("/mediaInfo/status").and_then(Value::as_u64)),
        library_id: None,
        jellyfin_id: v.get("mediaInfo").and_then(|m| text(m, "jellyfinMediaId")),
    })
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub page: u64,
    pub total_pages: u64,
    pub results: Vec<Card>,
}

impl Page {
    pub fn resolve(&mut self, in_library: &dyn Fn(&str) -> bool) {
        for card in &mut self.results {
            card.resolve(in_library);
        }
    }
}

pub fn page(v: &Value, default_kind: Option<&str>) -> Page {
    Page {
        page: v.get("page").and_then(Value::as_u64).unwrap_or(1),
        total_pages: v.get("totalPages").and_then(Value::as_u64).unwrap_or(1),
        results: v.get("results").and_then(Value::as_array).map(|a| a.iter().filter_map(|r| card(r, default_kind)).collect()).unwrap_or_default(),
    }
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SeasonInfo {
    pub number: u64,
    pub name: String,
    pub episodes: u64,
    pub state: &'static str,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestInfo {
    pub id: u64,
    pub state: &'static str,
    pub is4k: bool,
    pub by: Option<String>,
    pub seasons: Vec<u64>,
}

fn request_info(r: &Value) -> RequestInfo {
    RequestInfo {
        id: r.get("id").and_then(Value::as_u64).unwrap_or(0),
        state: request_state(r.get("status").and_then(Value::as_u64)),
        is4k: r.get("is4k").and_then(Value::as_bool).unwrap_or(false),
        by: r.pointer("/requestedBy/displayName").and_then(Value::as_str).map(str::to_string),
        seasons: r.get("seasons").and_then(Value::as_array).map(|a| a.iter().filter_map(|s| s.get("seasonNumber")?.as_u64()).collect()).unwrap_or_default(),
    }
}

/// How far the download of a title has got, from the Radarr or Sonarr queue that Seerr tracks
/// (`mediaInfo.downloadStatus`: size and sizeLeft in bytes, timeLeft as `HH:MM:SS`).
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Download {
    pub percent: u32,
    /// The longest time left of the items, in seconds, when the queue says.
    pub eta_seconds: Option<u64>,
    /// How many items (the episodes of a show) are downloading.
    pub items: usize,
}

/// `HH:MM:SS` (Radarr's and Sonarr's `timeleft`) in seconds; a day count (`1.02:03:04`) is understood too.
fn clock_seconds(s: &str) -> Option<u64> {
    let (days, rest) = match s.split_once('.') {
        Some((d, r)) if r.contains(':') => (d.parse::<u64>().ok()?, r),
        _ => (0, s),
    };
    let mut parts = rest.split(':').map(|p| p.split('.').next().unwrap_or("").parse::<u64>().ok());
    let (h, m, sec) = (parts.next()??, parts.next()??, parts.next()??);
    Some(days * 86400 + h * 3600 + m * 60 + sec)
}

pub fn download(v: &Value) -> Option<Download> {
    let items = v.as_array()?;
    let (mut size, mut left, mut eta, mut n) = (0f64, 0f64, None::<u64>, 0usize);
    for item in items {
        let s = item.get("size").and_then(Value::as_f64).unwrap_or(0.0);
        if s <= 0.0 {
            continue;
        }
        size += s;
        left += item.get("sizeLeft").and_then(Value::as_f64).unwrap_or(0.0).clamp(0.0, s);
        eta = eta.max(item.get("timeLeft").and_then(Value::as_str).and_then(clock_seconds));
        n += 1;
    }
    (n > 0).then(|| Download { percent: (((size - left) / size) * 100.0).floor().clamp(0.0, 99.0) as u32, eta_seconds: eta, items: n })
}

/// A person of the cast or the crew; `image` is TMDB's `profilePath`.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Person {
    pub id: String,
    pub name: String,
    pub role: Option<String>,
    pub kind: &'static str,
    pub image: Option<String>,
}

fn people(v: &Value) -> Vec<Person> {
    let person = |p: &Value, kind: &'static str, role: Option<String>| {
        Some(Person { id: p.get("id")?.as_u64()?.to_string(), name: text(p, "name")?, role, kind, image: text(p, "profilePath") })
    };
    let credits = v.get("credits");
    let directors = credits.and_then(|c| c.get("crew")).and_then(Value::as_array).into_iter().flatten().filter(|p| p.get("job").and_then(Value::as_str) == Some("Director")).filter_map(|p| person(p, "director", None));
    let cast = credits.and_then(|c| c.get("cast")).and_then(Value::as_array).into_iter().flatten().take(12).filter_map(|p| person(p, "actor", text(p, "character")));
    directors.chain(cast).collect()
}

/// The page of a title: the card, the facts and what has been requested.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Detail {
    #[serde(flatten)]
    pub card: Card,
    pub tagline: Option<String>,
    pub runtime_min: Option<u64>,
    pub genres: Vec<String>,
    /// The state of the 4K version, when Seerr has a 4K server for the kind.
    pub state4k: &'static str,
    pub seasons: Vec<SeasonInfo>,
    pub requests: Vec<RequestInfo>,
    pub download: Option<Download>,
    pub download4k: Option<Download>,
    pub people: Vec<Person>,
    pub imdb_id: Option<String>,
    /// Seerr says available, the library does not have the title yet.
    pub syncing: bool,
}

pub fn detail(v: &Value, kind: &str) -> Option<Detail> {
    let media_type = if kind == "show" { "tv" } else { "movie" };
    let card = card(v, Some(media_type))?;
    let season_states: HashMap<u64, &'static str> = v
        .pointer("/mediaInfo/seasons")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|s| Some((s.get("seasonNumber")?.as_u64()?, media_state(s.get("status").and_then(Value::as_u64))))).collect())
        .unwrap_or_default();
    let seasons = v
        .get("seasons")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|s| {
                    let number = s.get("seasonNumber")?.as_u64()?;
                    Some(SeasonInfo { number, name: text(s, "name").unwrap_or_else(|| format!("Season {number}")), episodes: s.get("episodeCount").and_then(Value::as_u64).unwrap_or(0), state: season_states.get(&number).copied().unwrap_or("none") })
                })
                // season 0 holds the specials
                .filter(|s| s.number > 0)
                .collect()
        })
        .unwrap_or_default();
    Some(Detail {
        card,
        tagline: text(v, "tagline"),
        runtime_min: v.get("runtime").and_then(Value::as_u64).filter(|m| *m > 0).or_else(|| v.get("episodeRunTime").and_then(Value::as_array).and_then(|a| a.first()).and_then(Value::as_u64)),
        genres: v.get("genres").and_then(Value::as_array).map(|a| a.iter().filter_map(|g| text(g, "name")).collect()).unwrap_or_default(),
        state4k: media_state(v.pointer("/mediaInfo/status4k").and_then(Value::as_u64)),
        seasons,
        requests: v.pointer("/mediaInfo/requests").and_then(Value::as_array).map(|a| a.iter().map(request_info).collect()).unwrap_or_default(),
        download: v.pointer("/mediaInfo/downloadStatus").and_then(download),
        download4k: v.pointer("/mediaInfo/downloadStatus4k").and_then(download),
        people: people(v),
        syncing: false,
        imdb_id: v.pointer("/externalIds/imdbId").and_then(Value::as_str).or_else(|| v.get("imdbId").and_then(Value::as_str)).filter(|s| !s.is_empty()).map(str::to_string),
    })
}

impl Detail {
    /// Looks the title up in the library: by the id Seerr stores, else by IMDb id. A title that Seerr calls available but
    /// the library does not have yet is `processing`: Jellyfin has not scanned it.
    pub fn resolve(&mut self, in_library: &dyn Fn(&str) -> bool, by_imdb: &dyn Fn(&str) -> Option<String>) {
        self.card.resolve(in_library);
        if self.card.library_id.is_none() {
            self.card.library_id = self.imdb_id.as_deref().and_then(by_imdb);
        }
        if self.card.library_id.is_none() && self.card.state == "available" {
            self.card.state = "processing";
            self.syncing = true;
        }
    }
}

/// One line of the requests list.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestItem {
    #[serde(flatten)]
    pub request: RequestInfo,
    pub kind: &'static str,
    pub tmdb_id: u64,
    pub title: String,
    pub poster: Option<String>,
    /// What became of the title itself (`processing`, `available`, ...).
    pub media_state: &'static str,
    pub created: Option<String>,
}

/// The kind and the TMDB id of a request's media, without its title.
pub fn request_media(r: &Value) -> Option<(&'static str, u64)> {
    Some((kind_of(r.pointer("/media/mediaType")?.as_str()?)?, r.pointer("/media/tmdbId")?.as_u64()?))
}

pub fn request_item(r: &Value, title: String, poster: Option<String>) -> Option<RequestItem> {
    let (kind, tmdb_id) = request_media(r)?;
    Some(RequestItem {
        request: request_info(r),
        kind,
        tmdb_id,
        title,
        poster,
        media_state: media_state(r.pointer(if r.get("is4k").and_then(Value::as_bool) == Some(true) { "/media/status4k" } else { "/media/status" }).and_then(Value::as_u64)),
        created: text(r, "createdAt"),
    })
}

// ---- routes --------------------------------------------------------------------------------------------------------

fn client(app: &App) -> Result<Client, Error> {
    let user = app.credentials.read().unwrap().as_ref().map(|c| c.user_id.clone());
    app.seerr.account.read().unwrap().as_ref().map(|a| Client::new(a, user.as_deref())).ok_or(Error::NotSet)
}

/// Runs a blocking call on a thread of its own.
async fn run<T: Send + 'static>(f: impl FnOnce() -> Result<T, Error> + Send + 'static) -> Result<T, Failure> {
    tokio::task::spawn_blocking(f).await.map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "internal error" }))))?.map_err(Into::into)
}

/// Whether the library has an item: Seerr's link to a Jellyfin id is believed only when it is so.
fn in_library(app: &App) -> impl Fn(&str) -> bool {
    let library = app.library.clone();
    move |id| library.read().unwrap().get(id).is_some()
}

/// The language Seerr is asked for: the language of the screens.
fn language(app: &App) -> String {
    app.settings.read().unwrap().language.clone()
}

fn view(app: &App) -> Value {
    let account = app.seerr.account.read().unwrap();
    json!({ "configured": account.is_some(), "url": account.as_ref().map(|a| a.url.clone()), "userId": account.as_ref().and_then(|a| a.user_id) })
}

pub async fn status(AxumState(app): AxumState<App>) -> Json<Value> {
    Json(view(&app))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyBody {
    pub url: String,
    pub key: String,
    #[serde(default)]
    pub user_id: Option<u32>,
}

/// Checks the address and the key (`GET /auth/me` answers with the user the key acts as), keeps them in the settings file.
pub async fn set_key(AxumState(app): AxumState<App>, Json(body): Json<KeyBody>) -> Result<Json<Value>, Failure> {
    let bad = |m: &str| (StatusCode::BAD_REQUEST, Json(json!({ "error": m })));
    let url = normalize_url(&body.url).ok_or_else(|| bad("the address is not valid"))?;
    let key = body.key.trim().to_string();
    if key.is_empty() {
        return Err(bad("the key is empty"));
    }
    let account = Account { url, key: Secret(key), user_id: body.user_id, users: Default::default() };
    let probe = Client::new(&account, None);
    let me = run(move || probe.get("/auth/me")).await?;
    let name = text(&me, "displayName").or_else(|| text(&me, "username"));
    *app.seerr.account.write().unwrap() = Some(account);
    app.seerr.discover.lock().unwrap().clear();
    app.persist().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "the settings file could not be written" }))))?;
    let mut answer = view(&app);
    answer["user"] = json!(name);
    Ok(Json(answer))
}

pub async fn forget(AxumState(app): AxumState<App>) -> Result<Json<Value>, StatusCode> {
    *app.seerr.account.write().unwrap() = None;
    app.seerr.discover.lock().unwrap().clear();
    app.persist().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(view(&app)))
}

#[derive(Deserialize)]
pub struct DiscoverQuery {
    #[serde(default)]
    pub list: String,
    #[serde(default)]
    pub page: Option<u32>,
}

/// `GET /api/seerr/discover?list=trending|movies|shows|upcomingMovies|upcomingShows&page=1`, kept ten minutes.
pub async fn discover(AxumState(app): AxumState<App>, Query(q): Query<DiscoverQuery>) -> Result<Json<Value>, Failure> {
    let (path, default_kind) = match q.list.as_str() {
        "trending" => ("/discover/trending", None),
        "movies" => ("/discover/movies", Some("movie")),
        "shows" => ("/discover/tv", Some("tv")),
        "upcomingMovies" => ("/discover/movies/upcoming", Some("movie")),
        "upcomingShows" => ("/discover/tv/upcoming", Some("tv")),
        _ => return Err((StatusCode::BAD_REQUEST, Json(json!({ "error": "unknown list" })))),
    };
    let page_no = q.page.unwrap_or(1).clamp(1, 50);
    let language = language(&app);
    let cache_key = format!("{path}|{page_no}|{language}");
    if let Some((at, value)) = app.seerr.discover.lock().unwrap().get(&cache_key) {
        if at.elapsed() < DISCOVER_TTL {
            return Ok(Json(value.clone()));
        }
    }
    let client = client(&app)?;
    let raw = run(move || client.get(&format!("{path}?page={page_no}&language={language}"))).await?;
    let mut listed = page(&raw, default_kind);
    listed.resolve(&in_library(&app));
    let value = serde_json::to_value(listed).unwrap_or(Value::Null);
    app.seerr.discover.lock().unwrap().insert(cache_key, (Instant::now(), value.clone()));
    Ok(Json(value))
}

#[derive(Deserialize)]
pub struct SearchQuery {
    #[serde(default)]
    pub q: String,
    #[serde(default)]
    pub page: Option<u32>,
}

pub async fn search(AxumState(app): AxumState<App>, Query(q): Query<SearchQuery>) -> Result<Json<Value>, Failure> {
    let query = q.q.trim().to_string();
    if query.is_empty() {
        return Ok(Json(json!({ "page": 1, "totalPages": 1, "results": [] })));
    }
    let client = client(&app)?;
    let language = language(&app);
    let page_no = q.page.unwrap_or(1).clamp(1, 50);
    let raw = run(move || client.get(&format!("/search?query={}&page={page_no}&language={language}", encode(&query)))).await?;
    let mut found = page(&raw, None);
    found.resolve(&in_library(&app));
    Ok(Json(serde_json::to_value(found).unwrap_or(Value::Null)))
}

/// `GET /api/seerr/title/movie/603` or `.../show/1396`: not cached, because the state is what the page is for.
pub async fn title(AxumState(app): AxumState<App>, Path((kind, id)): Path<(String, u64)>) -> Result<Json<Value>, Failure> {
    let seerr_kind = match kind.as_str() {
        "movie" => "movie",
        "show" => "tv",
        _ => return Err((StatusCode::NOT_FOUND, Json(json!({ "error": "unknown kind" })))),
    };
    let client = client(&app)?;
    let language = language(&app);
    let raw = run(move || client.get(&format!("/{seerr_kind}/{id}?language={language}"))).await?;
    let mut detail = detail(&raw, &kind).ok_or((StatusCode::BAD_GATEWAY, Json(json!({ "error": "Seerr sent a title that cannot be read" }))))?;
    let library = app.library.clone();
    detail.resolve(&in_library(&app), &|imdb| library.read().unwrap().iter().find(|i| i.imdb_id.as_deref() == Some(imdb)).map(|i| i.id.clone()));
    Ok(Json(serde_json::to_value(detail).unwrap_or(Value::Null)))
}

#[derive(Deserialize)]
pub struct RequestsQuery {
    #[serde(default)]
    pub filter: String,
    #[serde(default)]
    pub skip: Option<u32>,
}

/// `GET /api/seerr/requests?filter=all|pending|approved|processing|available|failed&skip=0`: twenty at a time, newest first.
/// The titles are looked up by TMDB id (a request carries only the id) and kept.
pub async fn requests(AxumState(app): AxumState<App>, Query(q): Query<RequestsQuery>) -> Result<Json<Value>, Failure> {
    let filter = match q.filter.as_str() {
        "" | "all" => "all".to_string(),
        f @ ("pending" | "approved" | "processing" | "available" | "unavailable" | "failed" | "completed" | "deleted") => f.to_string(),
        _ => return Err((StatusCode::BAD_REQUEST, Json(json!({ "error": "unknown filter" })))),
    };
    let skip = q.skip.unwrap_or(0).min(10_000);
    let client = client(&app)?;
    let language = language(&app);
    let titles = app.seerr.titles.clone();
    let answer = run(move || {
        let raw = client.get(&format!("/request?take=20&skip={skip}&filter={filter}&sort=added&sortDirection=desc"))?;
        let mut items = Vec::new();
        for r in raw.get("results").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default() {
            let Some((kind, id)) = request_media(r) else { continue };
            let key = format!("{kind}/{id}");
            let known = titles.lock().unwrap().get(&key).cloned();
            let (title, poster) = match known {
                Some(known) => known,
                None => {
                    let path = format!("/{}/{id}?language={language}", if kind == "show" { "tv" } else { "movie" });
                    // a title Seerr cannot look up up still has its place in the list
                    let found = client.get(&path).ok().and_then(|v| Some((text(&v, "title").or_else(|| text(&v, "name"))?, text(&v, "posterPath"))));
                    let found = found.unwrap_or_else(|| (format!("TMDB {id}"), None));
                    if !found.0.starts_with("TMDB ") {
                        titles.lock().unwrap().insert(key, found.clone());
                    }
                    found
                }
            };
            items.extend(request_item(r, title, poster));
        }
        let total = raw.pointer("/pageInfo/results").and_then(Value::as_u64).unwrap_or(items.len() as u64);
        Ok(json!({ "total": total, "results": items }))
    })
    .await?;
    Ok(Json(answer))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestBody {
    pub kind: String,
    pub tmdb_id: u64,
    /// For a show: the seasons wanted; empty or missing means all.
    #[serde(default)]
    pub seasons: Vec<u32>,
    #[serde(default)]
    pub is4k: bool,
    /// A quality profile of the Radarr or Sonarr server the request goes to (an administrator's choice); without it
    /// the server's own default applies.
    #[serde(default)]
    pub profile_id: Option<u64>,
}

/// A Radarr or Sonarr server as Seerr lists it (`GET /service/radarr`, `/service/sonarr`: no keys, any user may read it).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Server {
    pub id: u64,
    pub name: String,
    pub is4k: bool,
    pub is_default: bool,
    pub active_profile_id: Option<u64>,
    pub root_folder: Option<String>,
    pub profiles: Vec<Profile>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Profile {
    pub id: u64,
    pub name: String,
}

pub fn servers(list: &Value) -> Vec<Server> {
    list.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|s| {
                    Some(Server {
                        id: s.get("id")?.as_u64()?,
                        name: text(s, "name").unwrap_or_default(),
                        is4k: s.get("is4k").and_then(Value::as_bool).unwrap_or(false),
                        is_default: s.get("isDefault").and_then(Value::as_bool).unwrap_or(false),
                        active_profile_id: s.get("activeProfileId").and_then(Value::as_u64),
                        root_folder: text(s, "activeDirectory"),
                        profiles: Vec::new(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The profiles of `GET /service/radarr/{id}`.
pub fn profiles(detail: &Value) -> Vec<Profile> {
    detail.get("profiles").and_then(Value::as_array).map(|a| a.iter().filter_map(|p| Some(Profile { id: p.get("id")?.as_u64()?, name: text(p, "name")? })).collect()).unwrap_or_default()
}

/// The server a request goes to: the default one of its kind (4K or not), else the first.
pub fn pick_server(servers: &[Server], is4k: bool) -> Option<&Server> {
    let of_kind = || servers.iter().filter(|s| s.is4k == is4k);
    of_kind().find(|s| s.is_default).or_else(|| of_kind().next())
}

/// The servers of a kind of title with the profiles of the one a request would go to, for each of the two variants.
fn load_servers(client: &Client, kind: &str) -> Result<Vec<Server>, Error> {
    let service = if kind == "show" { "sonarr" } else { "radarr" };
    let mut list = servers(&client.get(&format!("/service/{service}"))?);
    let wanted: Vec<u64> = [false, true].iter().filter_map(|&k| pick_server(&list, k).map(|s| s.id)).collect();
    for server in list.iter_mut().filter(|s| wanted.contains(&s.id)) {
        // a server that does not answer keeps its place without profiles: the request does not need them
        if let Ok(detail) = client.get(&format!("/service/{service}/{}", server.id)) {
            server.profiles = profiles(&detail);
        }
    }
    Ok(list)
}

/// `GET /api/seerr/targets?kind=movie|show`: whether Seerr has a 4K server, and the profiles an administrator may choose.
pub async fn targets(AxumState(app): AxumState<App>, Query(q): Query<TargetsQuery>) -> Result<Json<Value>, Failure> {
    let kind = match q.kind.as_str() {
        "movie" | "show" => q.kind.clone(),
        _ => return Err((StatusCode::BAD_REQUEST, Json(json!({ "error": "unknown kind" })))),
    };
    let client = client(&app)?;
    let list = run(move || load_servers(&client, &kind)).await?;
    Ok(Json(json!({ "fourK": list.iter().any(|s| s.is4k), "servers": list })))
}

#[derive(Deserialize)]
pub struct TargetsQuery {
    #[serde(default)]
    pub kind: String,
}

/// `POST /api/seerr/request`: creates the request. Seerr approves it at once for a user with auto-approval; otherwise it
/// waits (`state: "pending"`). A title that is already requested or available is refused by Seerr (409).
pub async fn create_request(AxumState(app): AxumState<App>, Json(body): Json<RequestBody>) -> Result<Json<Value>, Failure> {
    let media_type = match body.kind.as_str() {
        "movie" => "movie",
        "show" => "tv",
        _ => return Err((StatusCode::BAD_REQUEST, Json(json!({ "error": "unknown kind" })))),
    };
    let mut payload = json!({ "mediaType": media_type, "mediaId": body.tmdb_id, "is4k": body.is4k });
    if media_type == "tv" {
        payload["seasons"] = if body.seasons.is_empty() { json!("all") } else { json!(body.seasons) };
    }
    let client = client(&app)?;
    let (kind, is4k, profile) = (body.kind.clone(), body.is4k, body.profile_id);
    let raw = run(move || {
        // a 4K request or a chosen profile names the server it goes to; Seerr wants the server, profile and folder together
        if is4k || profile.is_some() {
            let list = load_servers(&client, &kind)?;
            let Some(server) = pick_server(&list, is4k) else {
                return Err(Error::Status(400, if is4k { "Seerr has no 4K server for this".into() } else { "Seerr has no server for this".into() }));
            };
            if let Some(profile) = profile {
                if !server.profiles.iter().any(|p| p.id == profile) {
                    return Err(Error::Status(400, "That quality profile is not on the server".into()));
                }
                payload["serverId"] = json!(server.id);
                payload["profileId"] = json!(profile);
                if let Some(folder) = &server.root_folder {
                    payload["rootFolder"] = json!(folder);
                }
            }
        }
        client.post("/request", &payload)
    })
    .await?;
    app.seerr.discover.lock().unwrap().clear();
    Ok(Json(serde_json::to_value(request_info(&raw)).unwrap_or(Value::Null)))
}

/// `POST /api/seerr/request/:id/cancel`: removes a request (`DELETE /request/{id}`; Seerr lets an administrator remove any
/// request, anyone else only their own pending one).
pub async fn cancel_request(AxumState(app): AxumState<App>, Path(id): Path<u64>) -> Result<Json<Value>, Failure> {
    let client = client(&app)?;
    run(move || client.delete(&format!("/request/{id}"))).await?;
    app.seerr.discover.lock().unwrap().clear();
    Ok(Json(json!({ "ok": true })))
}

/// `POST /api/seerr/request/:id/retry`: sends a failed request to Radarr or Sonarr again (`POST /request/{id}/retry`;
/// Seerr allows it for failed requests only, and for a user with `MANAGE_REQUESTS`).
pub async fn retry_request(AxumState(app): AxumState<App>, Path(id): Path<u64>) -> Result<Json<Value>, Failure> {
    let client = client(&app)?;
    let raw = run(move || client.post(&format!("/request/{id}/retry"), &json!({}))).await?;
    Ok(Json(serde_json::to_value(request_info(&raw)).unwrap_or(Value::Null)))
}

/// `POST /api/seerr/test`: asks the saved account who it is (`GET /auth/me`).
pub async fn test(AxumState(app): AxumState<App>) -> Result<Json<Value>, Failure> {
    let client = client(&app)?;
    let me = run(move || client.get("/auth/me")).await?;
    let mut answer = view(&app);
    answer["user"] = json!(text(&me, "displayName").or_else(|| text(&me, "username")));
    Ok(Json(answer))
}

/// `GET /api/seerr/img/w342/abc.jpg`: a TMDB image fetched once and served from the art folder afterwards. Sizes and
/// names are checked, so that the path cannot leave the folder or ask TMDB for anything else.
pub async fn image(AxumState(app): AxumState<App>, Path((size, file)): Path<(String, String)>) -> Response {
    let size_ok = ["w92", "w154", "w185", "w300", "w342", "w500", "w780", "w1280", "original"].contains(&size.as_str());
    let name_ok = !file.is_empty() && file.len() < 64 && file.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-') && !file.starts_with('.');
    if !size_ok || !name_ok {
        return StatusCode::NOT_FOUND.into_response();
    }
    let cached = app.art_dir.as_ref().map(|d| d.join("seerr").join(&size).join(&file));
    if let Some(path) = &cached {
        if let Ok(bytes) = tokio::fs::read(path).await {
            return picture(bytes);
        }
    }
    let base = app.seerr.image_base.clone().unwrap_or_else(|| "https://image.tmdb.org/t/p".into());
    let url = format!("{}/{size}/{file}", base.trim_end_matches('/'));
    let fetched = tokio::task::spawn_blocking(move || -> Option<Vec<u8>> {
        let response = ureq::AgentBuilder::new().timeout(Duration::from_secs(15)).build().get(&url).call().ok()?;
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut std::io::Read::take(response.into_reader(), 8 << 20), &mut bytes).ok()?;
        Some(bytes)
    })
    .await
    .ok()
    .flatten();
    match fetched {
        Some(bytes) if !bytes.is_empty() => {
            if let Some(path) = &cached {
                if let Some(dir) = path.parent() {
                    let _ = tokio::fs::create_dir_all(dir).await;
                }
                let _ = tokio::fs::write(path, &bytes).await;
            }
            picture(bytes)
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

fn picture(bytes: Vec<u8>) -> Response {
    ([(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "public, max-age=604800")], bytes).into_response()
}

/// Percent-encodes a query value (Seerr wants the characters of a title escaped, spaces as `%20`).
fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{fixture_app, get_json, post_json};
    use std::io::{Read, Write};

    /// A mock Seerr: answers by the request line and keeps the requests (line and headers) it saw.
    fn seerr(routes: Vec<(&'static str, &'static str, String)>, count: usize) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for _ in 0..count {
                let (mut stream, _) = listener.accept().unwrap();
                // a request arrives in pieces: read until the head and as much body as it announces are in
                let mut data = Vec::new();
                loop {
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).unwrap();
                    data.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&data).to_lowercase();
                    let Some(head_end) = text.find("\r\n\r\n") else { if n == 0 { break } else { continue } };
                    let length = text[..head_end].lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
                    if data.len() >= head_end + 4 + length || n == 0 {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&data).to_string();
                let line = text.lines().next().unwrap_or("").to_string();
                let (status, body) = routes.iter().find(|r| line.contains(r.0)).map(|r| (r.1, r.2.clone())).unwrap_or(("404 Not Found", "{}".into()));
                let _ = stream.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
                seen.push(text);
            }
            seen
        });
        (url, handle)
    }

    fn app_with(url: &str) -> (App, axum::Router) {
        let mut app = fixture_app(None);
        app.seerr = State::new(Some(Account { url: url.to_string(), key: Secret("SECRETKEY".into()), user_id: None, users: Default::default() }), None);
        let router = crate::router(app.clone(), &std::env::temp_dir());
        (app, router)
    }

    const MOVIE: &str = r#"{"id":603,"mediaType":"movie","title":"The Matrix","releaseDate":"1999-03-30","overview":"A hacker.","posterPath":"/p.jpg","backdropPath":"/b.jpg","voteAverage":8.2,"mediaInfo":{"id":1,"tmdbId":603,"status":5}}"#;
    const SHOW: &str = r#"{"id":1396,"mediaType":"tv","name":"Breaking Bad","firstAirDate":"2008-01-20","posterPath":"/bb.jpg","voteAverage":8.9,"mediaInfo":{"status":4}}"#;
    const PERSON: &str = r#"{"id":6384,"mediaType":"person","name":"Keanu Reeves"}"#;

    #[test]
    fn addresses_are_normalised() {
        assert_eq!(normalize_url("seerr.example.org").as_deref(), Some("https://seerr.example.org"));
        assert_eq!(normalize_url(" http://192.168.1.5:5055/ ").as_deref(), Some("http://192.168.1.5:5055"));
        assert_eq!(normalize_url("https://s.example.org/api/v1/").as_deref(), Some("https://s.example.org"));
        assert_eq!(normalize_url("ftp://x"), None);
        assert_eq!(normalize_url("  "), None);
        assert_eq!(normalize_url("https://"), None);
    }

    #[test]
    fn the_debug_text_of_the_account_hides_the_key() {
        let account = Account { url: "u".into(), key: Secret("SECRETKEY".into()), user_id: Some(2), users: Default::default() };
        assert!(!format!("{account:?}").contains("SECRETKEY"));
    }

    #[test]
    fn the_states_follow_seerrs_enums() {
        let states: Vec<_> = (0..=7).map(|n| media_state(Some(n))).collect();
        assert_eq!(states, ["none", "none", "pending", "processing", "partial", "available", "blocklisted", "none"]);
        assert_eq!(media_state(None), "none");
        let requests: Vec<_> = (1..=5).map(|n| request_state(Some(n))).collect();
        assert_eq!(requests, ["pending", "approved", "declined", "failed", "completed"]);
    }

    #[test]
    fn a_list_keeps_movies_and_shows_and_drops_people() {
        let raw: Value = serde_json::from_str(&format!(r#"{{"page":2,"totalPages":9,"results":[{MOVIE},{PERSON},{SHOW}]}}"#)).unwrap();
        let p = page(&raw, None);
        assert_eq!((p.page, p.total_pages, p.results.len()), (2, 9, 2));
        assert_eq!((p.results[0].kind, p.results[0].title.as_str(), p.results[0].year, p.results[0].state), ("movie", "The Matrix", Some(1999), "available"));
        assert_eq!((p.results[1].kind, p.results[1].title.as_str(), p.results[1].state, p.results[1].poster.as_deref()), ("show", "Breaking Bad", "partial", Some("/bb.jpg")));
        // a list without mediaType takes the kind of the list
        let bare: Value = serde_json::from_str(r#"{"results":[{"id":1,"title":"X","releaseDate":""}]}"#).unwrap();
        let p = page(&bare, Some("movie"));
        assert_eq!((p.results[0].kind, p.results[0].year, p.results[0].state), ("movie", None, "none"));
        assert!(page(&bare, None).results.is_empty());
    }

    #[test]
    fn the_details_of_a_show_carry_the_state_of_each_season_and_the_requests() {
        let raw: Value = serde_json::from_str(
            r#"{"id":1396,"name":"Breaking Bad","firstAirDate":"2008-01-20","episodeRunTime":[47],"genres":[{"id":18,"name":"Drama"}],"voteAverage":8.9,
                "seasons":[{"seasonNumber":0,"name":"Specials","episodeCount":3},{"seasonNumber":1,"name":"Season 1","episodeCount":7},{"seasonNumber":2,"episodeCount":13}],
                "mediaInfo":{"status":4,"status4k":1,"seasons":[{"seasonNumber":1,"status":5}],
                  "requests":[{"id":7,"status":2,"is4k":false,"requestedBy":{"displayName":"Tom"},"seasons":[{"seasonNumber":1}]}]}}"#,
        )
        .unwrap();
        let d = detail(&raw, "show").unwrap();
        assert_eq!((d.card.kind, d.card.state, d.state4k, d.runtime_min), ("show", "partial", "none", Some(47)));
        assert_eq!(d.genres, ["Drama"]);
        assert_eq!(d.seasons, [SeasonInfo { number: 1, name: "Season 1".into(), episodes: 7, state: "available" }, SeasonInfo { number: 2, name: "Season 2".into(), episodes: 13, state: "none" }]);
        assert_eq!(d.requests, [RequestInfo { id: 7, state: "approved", is4k: false, by: Some("Tom".into()), seasons: vec![1] }]);
    }

    #[test]
    fn a_request_names_its_title_from_the_lookup() {
        let raw: Value = serde_json::from_str(r#"{"id":5,"status":1,"is4k":true,"createdAt":"2026-01-02T03:04:05.000Z","media":{"mediaType":"movie","tmdbId":603,"status":1,"status4k":3}}"#).unwrap();
        let item = request_item(&raw, "The Matrix".into(), Some("/p.jpg".into())).unwrap();
        assert_eq!((item.request.state, item.kind, item.tmdb_id, item.media_state), ("pending", "movie", 603, "processing"), "a 4K request reads the 4K state of the media");
        assert!(request_item(&json!({"id":1,"status":1,"media":{"mediaType":"person","tmdbId":1}}), "x".into(), None).is_none());
    }

    #[tokio::test]
    async fn without_an_account_nothing_is_proxied() {
        let app = crate::router(fixture_app(None), &std::env::temp_dir());
        assert_eq!(get_json(app.clone(), "/api/seerr").await["configured"], false);
        let response = tower::ServiceExt::oneshot(app.clone(), axum::http::Request::get("/api/seerr/discover?list=trending").body(axum::body::Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let (status, _) = post_json(app, "/api/seerr/request", r#"{"kind":"movie","tmdbId":1}"#).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn the_key_is_checked_kept_in_the_settings_file_and_never_returned() {
        let (url, seen) = seerr(vec![("GET /api/v1/auth/me", "200 OK", r#"{"id":1,"displayName":"Admin"}"#.into())], 1);
        let path = std::env::temp_dir().join(format!("lumon-seerr-{}.json", std::process::id()));
        let mut app = fixture_app(None);
        app.settings_path = Some(path.clone());
        let router = crate::router(app.clone(), &std::env::temp_dir());
        let (status, json) = post_json(router.clone(), "/api/seerr/key", &format!(r#"{{"url":"{url}/api/v1/","key":"SECRETKEY","userId":3}}"#)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!((json["configured"].clone(), json["user"].clone(), json["url"].clone()), (true.into(), "Admin".into(), url.clone().into()));
        assert!(!json.to_string().contains("SECRETKEY") && !get_json(router.clone(), "/api/seerr").await.to_string().contains("SECRETKEY"));
        let request = seen.join().unwrap().remove(0).to_lowercase();
        assert!(request.contains("x-api-key: secretkey") && request.contains("x-api-user: 3"), "the key travels in the header only");
        assert!(request.starts_with("get /api/v1/auth/me "), "the /api/v1 the user typed is not doubled");
        let stored = crate::settings::Stored::load(&path);
        assert_eq!(stored.seerr, Some(Account { url: url.clone(), key: Secret("SECRETKEY".into()), user_id: Some(3), users: Default::default() }));
        let file = std::fs::read_to_string(&path).unwrap();
        assert!(file.contains("SECRETKEY"));
        let (_, json) = post_json(router, "/api/seerr/forget", "").await;
        assert_eq!(json["configured"], false);
        assert!(crate::settings::Stored::load(&path).seerr.is_none());
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn a_wrong_key_or_address_is_not_kept_and_the_error_has_no_key() {
        let (url, _) = seerr(vec![("/auth/me", "401 Unauthorized", r#"{"message":"nope SECRETKEY"}"#.into())], 1);
        let app = fixture_app(None);
        let router = crate::router(app.clone(), &std::env::temp_dir());
        let (status, json) = post_json(router.clone(), "/api/seerr/key", &format!(r#"{{"url":"{url}","key":"SECRETKEY"}}"#)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(json["error"], "nope …", "Seerr's message is shown, with the key taken out should it echo it");
        assert!(!json.to_string().contains("SECRETKEY"));
        assert!(app.seerr.account.read().unwrap().is_none());
        // nothing listens here
        let (status, json) = post_json(router.clone(), "/api/seerr/key", r#"{"url":"http://127.0.0.1:1","key":"SECRETKEY"}"#).await;
        assert_eq!((status, json["error"].as_str()), (StatusCode::BAD_GATEWAY, Some("Seerr does not answer")));
        assert_eq!(post_json(router.clone(), "/api/seerr/key", r#"{"url":"ftp://x","key":"k"}"#).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(post_json(router, "/api/seerr/key", r#"{"url":"https://x.example","key":" "}"#).await.0, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn discover_is_mapped_asked_in_the_screens_language_and_kept() {
        let (url, seen) = seerr(vec![("/discover/trending", "200 OK", format!(r#"{{"page":1,"totalPages":3,"results":[{MOVIE},{PERSON}]}}"#))], 1);
        let (app, router) = app_with(&url);
        app.settings.write().unwrap().language = "de".into();
        let json = get_json(router.clone(), "/api/seerr/discover?list=trending").await;
        assert_eq!((json["totalPages"].clone(), json["results"][0]["title"].clone(), json["results"][0]["state"].clone()), (3.into(), "The Matrix".into(), "available".into()));
        assert_eq!(json["results"].as_array().unwrap().len(), 1);
        // the second call is served from the cache: the mock took only one connection
        assert_eq!(get_json(router.clone(), "/api/seerr/discover?list=trending").await, json);
        assert!(seen.join().unwrap()[0].starts_with("GET /api/v1/discover/trending?page=1&language=de "));
        let response = tower::ServiceExt::oneshot(router, axum::http::Request::get("/api/seerr/discover?list=evil").body(axum::body::Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn a_search_escapes_the_query() {
        let (url, seen) = seerr(vec![("/search", "200 OK", format!(r#"{{"results":[{SHOW}]}}"#))], 1);
        let (_, router) = app_with(&url);
        let json = get_json(router.clone(), "/api/seerr/search?q=Breaking%20Bad%26x%3D1").await;
        assert_eq!(json["results"][0]["kind"], "show");
        assert!(seen.join().unwrap()[0].starts_with("GET /api/v1/search?query=Breaking%20Bad%26x%3D1&page=1&language=en "));
        assert_eq!(get_json(router, "/api/seerr/search?q=%20").await["results"].as_array().unwrap().len(), 0);
    }

    #[tokio::test]
    async fn a_request_for_a_show_asks_for_the_seasons_and_the_answer_has_its_state() {
        let (url, seen) = seerr(
            vec![("POST /api/v1/request", "201 Created", r#"{"id":9,"status":1,"is4k":false,"requestedBy":{"displayName":"Tom"},"seasons":[{"seasonNumber":2}]}"#.into())],
            2,
        );
        let (_, router) = app_with(&url);
        let (status, json) = post_json(router.clone(), "/api/seerr/request", r#"{"kind":"show","tmdbId":1396,"seasons":[2]}"#).await;
        assert_eq!((status, json["id"].clone(), json["state"].clone()), (StatusCode::OK, 9.into(), "pending".into()));
        let (status, _) = post_json(router.clone(), "/api/seerr/request", r#"{"kind":"show","tmdbId":1396}"#).await;
        assert_eq!(status, StatusCode::OK);
        let seen = seen.join().unwrap();
        let body = |s: &str| serde_json::from_str::<Value>(s.rsplit("\r\n\r\n").next().unwrap()).unwrap();
        assert_eq!(body(&seen[0]), json!({"mediaType":"tv","mediaId":1396,"is4k":false,"seasons":[2]}));
        assert_eq!(body(&seen[1])["seasons"], "all");
        assert_eq!(post_json(router, "/api/seerr/request", r#"{"kind":"book","tmdbId":1}"#).await.0, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn refusals_of_seerr_reach_the_tv_with_their_reason() {
        let (url, _) = seerr(vec![("POST /api/v1/request", "409 Conflict", r#"{"message":"Request for this media already exists."}"#.into())], 1);
        let (_, router) = app_with(&url);
        let (status, json) = post_json(router, "/api/seerr/request", r#"{"kind":"movie","tmdbId":1}"#).await;
        assert_eq!((status, json["error"].as_str()), (StatusCode::CONFLICT, Some("Request for this media already exists.")));
        let (url, _) = seerr(vec![("POST /api/v1/request", "403 Forbidden", r#"{"message":"Request quota exceeded"}"#.into())], 1);
        let (_, router) = app_with(&url);
        let (status, json) = post_json(router, "/api/seerr/request", r#"{"kind":"movie","tmdbId":1}"#).await;
        assert_eq!((status, json["error"].as_str()), (StatusCode::UNAUTHORIZED, Some("Request quota exceeded")));
        let (url, _) = seerr(vec![("/movie/9", "404 Not Found", r#"{"status":404,"message":"Movie not found"}"#.into())], 1);
        let (_, router) = app_with(&url);
        let response = tower::ServiceExt::oneshot(router, axum::http::Request::get("/api/seerr/title/movie/9").body(axum::body::Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn the_requests_list_looks_the_titles_up_once() {
        let list = r#"{"pageInfo":{"results":2},"results":[
            {"id":2,"status":2,"media":{"mediaType":"movie","tmdbId":603,"status":3}},
            {"id":1,"status":1,"media":{"mediaType":"tv","tmdbId":1396,"status":2},"seasons":[{"seasonNumber":1}]}]}"#;
        let (url, seen) = seerr(
            vec![
                ("/request?", "200 OK", list.into()),
                ("/movie/603", "200 OK", r#"{"id":603,"title":"The Matrix","posterPath":"/p.jpg"}"#.into()),
                ("/tv/1396", "200 OK", r#"{"id":1396,"name":"Breaking Bad","posterPath":"/bb.jpg"}"#.into()),
            ],
            4,
        );
        let (_, router) = app_with(&url);
        let json = get_json(router.clone(), "/api/seerr/requests?filter=pending").await;
        let r = json["results"].as_array().unwrap();
        assert_eq!((json["total"].clone(), r.len()), (2.into(), 2));
        assert_eq!((r[0]["title"].clone(), r[0]["state"].clone(), r[0]["mediaState"].clone()), ("The Matrix".into(), "approved".into(), "processing".into()));
        assert_eq!((r[1]["title"].clone(), r[1]["state"].clone(), r[1]["seasons"].clone()), ("Breaking Bad".into(), "pending".into(), json!([1])));
        // the second call asks for the list only: the titles are known
        let again = get_json(router, "/api/seerr/requests").await;
        assert_eq!(again["results"][1]["title"], "Breaking Bad");
        let seen = seen.join().unwrap();
        assert_eq!(seen.len(), 4, "the list twice, each title once");
        assert!(seen[0].starts_with("GET /api/v1/request?take=20&skip=0&filter=pending&sort=added&sortDirection=desc "));
        assert_eq!(seen.iter().filter(|s| s.starts_with("GET /api/v1/movie/603")).count(), 1);
    }

    #[tokio::test]
    async fn images_are_fetched_once_checked_and_kept() {
        let (url, seen) = seerr(vec![("/w342/p.jpg", "200 OK", "JPEGDATA".into())], 1);
        let dir = std::env::temp_dir().join(format!("lumon-seerr-art-{}", std::process::id()));
        let mut app = fixture_app(None);
        app.art_dir = Some(dir.clone());
        app.seerr = State::new(None, Some(url));
        let router = crate::router(app, &std::env::temp_dir());
        for _ in 0..2 {
            let response = tower::ServiceExt::oneshot(router.clone(), axum::http::Request::get("/api/seerr/img/w342/p.jpg").body(axum::body::Body::empty()).unwrap()).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(http_body_util::BodyExt::collect(response.into_body()).await.unwrap().to_bytes().as_ref(), b"JPEGDATA");
        }
        assert_eq!(seen.join().unwrap().len(), 1, "the second picture comes from the folder");
        for bad in ["/api/seerr/img/w1/p.jpg", "/api/seerr/img/w342/..%2Fx.jpg", "/api/seerr/img/w342/.hidden"] {
            let response = tower::ServiceExt::oneshot(router.clone(), axum::http::Request::get(bad).body(axum::body::Body::empty()).unwrap()).await.unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{bad}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_download_is_the_share_of_the_bytes_that_arrived_and_the_longest_time_left() {
        let queue = json!([
            {"size": 1000.0, "sizeLeft": 250.0, "timeLeft": "00:10:30", "status": "downloading"},
            {"size": 1000.0, "sizeLeft": 750.0, "timeLeft": "1.01:00:05"},
            {"size": 0.0, "sizeLeft": 0.0}
        ]);
        assert_eq!(download(&queue), Some(Download { percent: 50, eta_seconds: Some(86400 + 3600 + 5), items: 2 }));
        assert_eq!(download(&json!([])), None);
        assert_eq!(download(&json!([{"size": 10.0, "sizeLeft": 0.0}])).map(|d| (d.percent, d.eta_seconds)), Some((99, None)), "done but not yet in the library is not 100");
        assert_eq!(clock_seconds("00:00:07"), Some(7));
        assert_eq!(clock_seconds("soon"), None);
    }

    #[test]
    fn a_title_is_in_the_library_by_seerrs_link_or_by_imdb_and_available_without_either_is_processing() {
        let raw = json!({"id":603,"title":"The Matrix","releaseDate":"1999-03-30","voteAverage":8.2,
            "externalIds":{"imdbId":"tt0133093"},
            "credits":{"cast":[{"id":6384,"name":"Keanu Reeves","character":"Neo","profilePath":"/k.jpg"}],"crew":[{"id":9,"name":"Lana","job":"Director"},{"id":10,"name":"X","job":"Editor"}]},
            "mediaInfo":{"status":5,"jellyfinMediaId":"abc","downloadStatus":[{"size":100.0,"sizeLeft":40.0,"timeLeft":"00:01:00"}]}});
        let mut d = detail(&raw, "movie").unwrap();
        assert_eq!(d.people.iter().map(|p| (p.kind, p.name.as_str(), p.role.as_deref())).collect::<Vec<_>>(), [("director", "Lana", None), ("actor", "Keanu Reeves", Some("Neo"))]);
        assert_eq!((d.download.as_ref().map(|x| x.percent), d.imdb_id.as_deref()), (Some(60), Some("tt0133093")));
        d.resolve(&|id| id == "abc", &|_| None);
        assert_eq!((d.card.library_id.as_deref(), d.card.state), (Some("abc"), "available"));
        let mut d = detail(&raw, "movie").unwrap();
        d.resolve(&|_| false, &|imdb| (imdb == "tt0133093").then(|| "lib9".to_string()));
        assert_eq!((d.card.library_id.as_deref(), d.card.state), (Some("lib9"), "available"));
        let mut d = detail(&raw, "movie").unwrap();
        d.resolve(&|_| false, &|_| None);
        assert_eq!((d.card.library_id, d.card.state, d.syncing), (None, "processing", true), "Seerr says available, Jellyfin has not got it");
    }

    #[test]
    fn the_acting_user_follows_the_jellyfin_user_and_is_empty_by_default() {
        let mut account = Account { url: "u".into(), key: Secret("k".into()), user_id: None, users: Default::default() };
        assert_eq!(account.acting_user(Some("jf1")), None);
        account.users.insert("jf1".into(), 7);
        assert_eq!((account.acting_user(Some("jf1")), account.acting_user(Some("jf2")), account.acting_user(None)), (Some(7), None, None));
        account.user_id = Some(2);
        assert_eq!(account.acting_user(Some("jf2")), Some(2));
    }

    #[tokio::test]
    async fn no_user_header_is_sent_unless_one_is_set_and_a_mapped_jellyfin_user_gets_its_own() {
        let (url, seen) = seerr(vec![("/auth/me", "200 OK", r#"{"id":1}"#.into())], 2);
        let (app, router) = app_with(&url);
        let (status, _) = post_json(router.clone(), "/api/seerr/test", "").await;
        assert_eq!(status, StatusCode::OK);
        app.seerr.account.write().unwrap().as_mut().unwrap().users.insert("jf-tom".into(), 5);
        *app.credentials.write().unwrap() = Some(crate::settings::Credentials { url: "u".into(), token: "t".into(), user_id: "jf-tom".into(), user_name: "Tom".into(), token_user: None });
        post_json(router, "/api/seerr/test", "").await;
        let seen: Vec<String> = seen.join().unwrap().into_iter().map(|s| s.to_lowercase()).collect();
        assert!(!seen[0].contains("x-api-user"));
        assert!(seen[1].contains("x-api-user: 5"));
    }

    #[tokio::test]
    async fn the_servers_of_seerr_tell_whether_4k_exists_and_the_profiles_to_choose_from() {
        let list = r#"[{"id":0,"name":"Radarr","is4k":false,"isDefault":true,"activeProfileId":4,"activeDirectory":"/movies"},
                       {"id":1,"name":"Radarr 4K","is4k":true,"isDefault":true,"activeProfileId":9,"activeDirectory":"/movies4k"}]"#;
        let (url, seen) = seerr(
            vec![
                ("/service/radarr/0", "200 OK", r#"{"server":{},"profiles":[{"id":4,"name":"HD-1080p"},{"id":5,"name":"Any"}],"rootFolders":[]}"#.into()),
                ("/service/radarr/1", "200 OK", r#"{"profiles":[{"id":9,"name":"Ultra-HD"}]}"#.into()),
                ("/service/radarr", "200 OK", list.into()),
            ],
            3,
        );
        let (_, router) = app_with(&url);
        let json = get_json(router.clone(), "/api/seerr/targets?kind=movie").await;
        assert_eq!(json["fourK"], true);
        assert_eq!((json["servers"][0]["profiles"][1]["name"].clone(), json["servers"][1]["rootFolder"].clone(), json["servers"][0]["activeProfileId"].clone()), ("Any".into(), "/movies4k".into(), 4.into()));
        assert_eq!(seen.join().unwrap().len(), 3);
        assert!(!json.to_string().contains("SECRETKEY"));
        let (_, none) = (0, servers(&json!([{"id":3,"name":"S","is4k":false}])));
        assert!(pick_server(&none, true).is_none() && pick_server(&none, false).is_some());
    }

    #[tokio::test]
    async fn a_4k_request_with_a_profile_names_the_server_the_profile_and_the_folder() {
        let (url, seen) = seerr(
            vec![
                ("/service/radarr/1", "200 OK", r#"{"profiles":[{"id":9,"name":"Ultra-HD"}]}"#.into()),
                ("/service/radarr", "200 OK", r#"[{"id":1,"name":"Radarr 4K","is4k":true,"isDefault":true,"activeProfileId":9,"activeDirectory":"/movies4k"}]"#.into()),
                ("POST /api/v1/request", "201 Created", r#"{"id":11,"status":2,"is4k":true}"#.into()),
            ],
            3,
        );
        let (_, router) = app_with(&url);
        let (status, json) = post_json(router.clone(), "/api/seerr/request", r#"{"kind":"movie","tmdbId":603,"is4k":true,"profileId":9}"#).await;
        assert_eq!((status, json["state"].clone(), json["is4k"].clone()), (StatusCode::OK, "approved".into(), true.into()));
        let seen = seen.join().unwrap();
        let sent: Value = serde_json::from_str(seen[2].rsplit("\r\n\r\n").next().unwrap()).unwrap();
        assert_eq!(sent, json!({"mediaType":"movie","mediaId":603,"is4k":true,"serverId":1,"profileId":9,"rootFolder":"/movies4k"}));
    }

    #[tokio::test]
    async fn a_4k_request_without_a_4k_server_or_with_an_unknown_profile_is_refused_before_it_reaches_seerr() {
        let (url, seen) = seerr(vec![("/service/radarr/0", "200 OK", r#"{"profiles":[{"id":4,"name":"HD"}]}"#.into()), ("/service/radarr", "200 OK", r#"[{"id":0,"name":"R","is4k":false,"isDefault":true}]"#.into())], 4);
        let (_, router) = app_with(&url);
        let (status, json) = post_json(router.clone(), "/api/seerr/request", r#"{"kind":"movie","tmdbId":1,"is4k":true}"#).await;
        assert_eq!((status, json["error"].as_str()), (StatusCode::BAD_GATEWAY, Some("Seerr has no 4K server for this")));
        let (_, json) = post_json(router, "/api/seerr/request", r#"{"kind":"movie","tmdbId":1,"profileId":77}"#).await;
        assert_eq!(json["error"], "That quality profile is not on the server");
        assert!(seen.join().unwrap().iter().all(|r| !r.starts_with("POST")));
    }

    #[tokio::test]
    async fn a_request_is_cancelled_with_a_delete_and_a_failed_one_retried() {
        let (url, seen) = seerr(
            vec![
                ("DELETE /api/v1/request/7", "204 No Content", String::new()),
                ("POST /api/v1/request/8/retry", "200 OK", r#"{"id":8,"status":2,"is4k":false}"#.into()),
                ("POST /api/v1/request/9/retry", "409 Conflict", r#"{"message":"Only failed requests can be retried."}"#.into()),
            ],
            3,
        );
        let (_, router) = app_with(&url);
        let (status, json) = post_json(router.clone(), "/api/seerr/request/7/cancel", "").await;
        assert_eq!((status, json["ok"].clone()), (StatusCode::OK, true.into()));
        let (status, json) = post_json(router.clone(), "/api/seerr/request/8/retry", "").await;
        assert_eq!((status, json["state"].clone()), (StatusCode::OK, "approved".into()));
        let (status, json) = post_json(router, "/api/seerr/request/9/retry", "").await;
        assert_eq!((status, json["error"].as_str()), (StatusCode::CONFLICT, Some("Only failed requests can be retried.")));
        assert!(seen.join().unwrap()[0].to_lowercase().contains("x-api-key: secretkey"));
    }

    #[tokio::test]
    async fn the_details_of_a_title_reach_the_page_with_the_download_and_the_library_link_and_no_key() {
        let raw = r#"{"id":603,"title":"The Matrix","releaseDate":"1999-03-30","mediaInfo":{"status":3,"jellyfinMediaId":"m2","downloadStatus":[{"size":200.0,"sizeLeft":50.0,"timeLeft":"00:05:00"}],
                      "requests":[{"id":4,"status":2,"is4k":false,"requestedBy":{"displayName":"Admin"}}]},"seasons":[]}"#;
        let (url, _) = seerr(vec![("/movie/603", "200 OK", raw.into())], 1);
        let (_, router) = app_with(&url);
        let json = get_json(router, "/api/seerr/title/movie/603").await;
        assert_eq!((json["state"].clone(), json["libraryId"].clone(), json["download"]["percent"].clone(), json["download"]["etaSeconds"].clone()), ("processing".into(), "m2".into(), 75.into(), 300.into()));
        assert_eq!(json["requests"][0]["id"], 4);
        assert!(json.get("jellyfinId").is_none() && !json.to_string().contains("SECRETKEY"));
    }

    #[test]
    fn a_query_value_is_percent_encoded() {
        assert_eq!(encode("Amélie & Co"), "Am%C3%A9lie%20%26%20Co");
    }
}
