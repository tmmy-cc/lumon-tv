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
    pub fn new(account: &Account) -> Client {
        Client {
            base: account.url.trim_end_matches('/').to_string(),
            key: account.key.0.clone(),
            user: account.user_id,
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
            Ok(r) => r.into_json().map_err(|_| Error::Status(502, "Seerr sent an answer that is not JSON".into())),
            Err(ureq::Error::Status(code, r)) => {
                let message = r.into_json::<Value>().ok().and_then(|b| b.get("message").or_else(|| b.get("error")).and_then(Value::as_str).map(str::to_string)).unwrap_or_default();
                Err(match code {
                    401 => Error::Refused("Seerr refused the API key".into()),
                    403 => Error::Refused(if message.is_empty() { "Seerr does not allow this for the user".into() } else { message }),
                    _ => Error::Status(code, message),
                })
            }
            Err(_) => Err(Error::Down),
        }
    }

    pub fn get(&self, path: &str) -> Result<Value, Error> {
        Self::finish(self.request("GET", path).call())
    }

    pub fn post(&self, path: &str, body: &Value) -> Result<Value, Error> {
        Self::finish(self.request("POST", path).send_json(body.clone()))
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
    })
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub page: u64,
    pub total_pages: u64,
    pub results: Vec<Card>,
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
}

pub fn detail(v: &Value, kind: &str) -> Option<Detail> {
    let media_type = if kind == "show" { "tv" } else { "movie" };
    let mut card = card(v, Some(media_type))?;
    // Seerr's details carry the MediaInfo of the title; the card reads the same place
    card.state = media_state(v.pointer("/mediaInfo/status").and_then(Value::as_u64));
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
    })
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
    app.seerr.account.read().unwrap().as_ref().map(Client::new).ok_or(Error::NotSet)
}

/// Runs a blocking call on a thread of its own.
async fn run<T: Send + 'static>(f: impl FnOnce() -> Result<T, Error> + Send + 'static) -> Result<T, Failure> {
    tokio::task::spawn_blocking(f).await.map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "internal error" }))))?.map_err(Into::into)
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
    let account = Account { url, key: Secret(key), user_id: body.user_id };
    let probe = Client::new(&account);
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
    let value = serde_json::to_value(page(&raw, default_kind)).unwrap_or(Value::Null);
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
    Ok(Json(serde_json::to_value(page(&raw, None)).unwrap_or(Value::Null)))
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
    let detail = detail(&raw, &kind).ok_or((StatusCode::BAD_GATEWAY, Json(json!({ "error": "Seerr sent a title that cannot be read" }))))?;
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
    let raw = run(move || client.post("/request", &payload)).await?;
    app.seerr.discover.lock().unwrap().clear();
    Ok(Json(serde_json::to_value(request_info(&raw)).unwrap_or(Value::Null)))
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
                let mut buf = vec![0u8; 16384];
                let n = stream.read(&mut buf).unwrap();
                let text = String::from_utf8_lossy(&buf[..n]).to_string();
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
        app.seerr = State::new(Some(Account { url: url.to_string(), key: Secret("SECRETKEY".into()), user_id: None }), None);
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
        let account = Account { url: "u".into(), key: Secret("SECRETKEY".into()), user_id: Some(2) };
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
        assert_eq!(stored.seerr, Some(Account { url: url.clone(), key: Secret("SECRETKEY".into()), user_id: Some(3) }));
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
        assert_eq!(json["error"], "Seerr refused the API key");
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
    fn a_query_value_is_percent_encoded() {
        assert_eq!(encode("Amélie & Co"), "Am%C3%A9lie%20%26%20Co");
    }
}
