//! Serves the Lumon UI and its data.
//!
//! Configuration through environment variables:
//!   LUMON_BIND      listen address (default 127.0.0.1:8099); another than loopback needs LUMON_ALLOW_REMOTE=1
//!   LUMON_REMOTE_BIND   second listen address (for example [::]:8100) that serves only the phone remote (/remote/,
//!                   /api/key, /api/text, /api/remote); the rest of the API stays on LUMON_BIND
//!   LUMON_WEB       directory with the built UI (default ui/dist)
//!   LUMON_CACHE     file the synced library is stored in (default library.json)
//!   LUMON_TELEMETRY file the UI's frame-rate reports are appended to (default: stderr)
//!   JELLYFIN_URL, JELLYFIN_TOKEN, JELLYFIN_USER   enable the Jellyfin sync
//!   LUMON_FIXTURES  library JSON used when Jellyfin is not configured
//!   LUMON_DEFAULT_MODE  mode restored after playback (default 1080p60hz)
//!   LUMON_KEYBOARDS 0 when the browser reads keyboards itself (the WPE engine)
//!   LUMON_PAD_LAYOUT    nintendo (default: right button confirms) or xbox (bottom button confirms)
//!   LUMON_SETTINGS      JSON file the user's settings are kept in
//!   LUMON_ART       directory the artwork fetched from Jellyfin is kept in (without it the art of the UI is served)
//!   LUMON_RATINGS   file the IMDb, Rotten Tomatoes and Metacritic scores are kept in
//!   OMDB_KEY        OMDb key for those scores (the settings file takes precedence)
//!   LUMON_MDBLIST_CLIENT_ID   the app as registered with MDBList: offers the sign-in for the scores of TV shows
//!   SEERR_URL, SEERR_KEY   the Seerr address and API key (the settings file takes precedence); LUMON_TMDB_IMAGE_BASE replaces image.tmdb.org in tests
//!   LUMON_POWER_OFF, LUMON_POWER_REBOOT   commands of the shutdown dialog
//!   LUMON_PLAY_FILE file the Play action plays for every item when Jellyfin is not configured
//!   LUMON_PLAY_FILE_FORCE   play that file even when Jellyfin is configured

mod account;
mod catalog;
mod cec;
mod display;
mod drm;
mod input;
mod locale;
mod mdblist;
mod player;
mod progress;
mod power;
mod remote;
mod rows;
mod seerr;
mod settings;
mod users;
mod shell;

use axum::{
    extract::State,
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use jellyfin::{Client, Item, Library};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
    time::Duration,
};
use tower_http::services::ServeDir;

impl App {
    /// Writes the settings and the Jellyfin account to the settings file, if there is one.
    pub fn persist(&self) -> std::io::Result<()> {
        match &self.settings_path {
            Some(path) => settings::Stored { settings: self.settings.read().unwrap().clone(), jellyfin: self.credentials.read().unwrap().clone(), omdb_key: self.omdb_key.read().unwrap().clone(), mdblist: self.mdblist.tokens.read().unwrap().clone(), seerr: self.seerr.account.read().unwrap().clone() }.save(path),
            None => Ok(()),
        }
    }
}

#[derive(Clone)]
pub struct App {
    pub library: Arc<RwLock<Library>>,
    /// The Jellyfin connection; replaced when the user signs in or out.
    pub client: Arc<RwLock<Option<Client>>>,
    /// The Jellyfin account kept in the settings file.
    pub credentials: Arc<RwLock<Option<settings::Credentials>>>,
    /// Wakes the sync loop after a sign-in.
    pub resync: Arc<tokio::sync::Notify>,
    pub telemetry: Option<Arc<PathBuf>>,
    /// The running playback session, if any.
    pub player: Arc<Mutex<Option<aml::Player>>>,
    /// The sleep timer of the player: its generation and when it stops the playback.
    pub sleep_at: Arc<Mutex<Option<(u64, std::time::Instant)>>>,
    /// Held while a session is started or stopped, so that a play never overlaps the end of the session before it.
    pub lifecycle: Arc<tokio::sync::Mutex<()>>,
    /// File played for every item when Jellyfin is not configured (LUMON_PLAY_FILE).
    pub play_file: Option<PathBuf>,
    /// Play that file even when Jellyfin is configured (LUMON_PLAY_FILE_FORCE).
    pub force_play_file: bool,
    /// The `lumon-shell` supervisor (LUMON_SHELL_BIN).
    pub shell: Option<shell::ShellHandle>,
    /// Mode restored when playback ends (LUMON_DEFAULT_MODE).
    pub default_mode: String,
    /// The item played last, for the page shown after the mode is restored.
    pub last_played: Arc<Mutex<String>>,
    /// The item whose playback is being recorded (see `progress`); empty when nothing plays.
    pub playing: Arc<Mutex<Option<String>>>,
    /// The Dolby Vision state the display owner was last asked for: empty, "rpu" or "layered".
    pub dv_state: Arc<Mutex<String>>,
    /// The user's settings and the file they are kept in (LUMON_SETTINGS).
    pub settings: Arc<RwLock<settings::Settings>>,
    pub settings_path: Option<PathBuf>,
    /// A line of text the player screen shows large (POST /api/note), for on-screen tests.
    pub note: Arc<Mutex<String>>,
    /// Keys from game controllers, streamed to the page by /api/input.
    pub input: tokio::sync::broadcast::Sender<String>,
    /// What the page reports for the phone remote (POST /api/ui): the text entry that has focus, as a JSON object.
    pub ui_state: tokio::sync::watch::Sender<String>,
    /// The OMDb key for the IMDb, Rotten Tomatoes and Metacritic scores, and the scores fetched with it.
    pub omdb_key: Arc<RwLock<Option<settings::Secret>>>,
    pub ratings: Arc<RwLock<ratings::Cache>>,
    pub ratings_path: Option<PathBuf>,
    /// Wakes the ratings loop after a sync or a new key.
    pub ratings_wake: Arc<tokio::sync::Notify>,
    /// Another address for OMDb than the public one (LUMON_OMDB_BASE), for tests.
    pub omdb_base: Option<String>,
    /// Where the artwork fetched from Jellyfin is kept (LUMON_ART), and the built UI whose bundled art stands in for it.
    pub art_dir: Option<PathBuf>,
    pub web: PathBuf,
    /// What the shutdown dialog runs.
    pub power: power::Commands,
    /// HDMI-CEC worker handle for TV/AVR volume, One-Touch Play and Standby.
    pub cec: cec::CecHandle,
    /// The MDBList account and a sign-in that waits for the user.
    pub mdblist: mdblist::State,
    /// The Seerr account and what is kept of its answers.
    pub seerr: seerr::State,
}

pub fn router(app: App, web: &Path) -> Router {
    Router::new()
        .route("/api/health", get(health))
        .route("/api/rows", get(api_rows))
        .route("/api/item/:id", get(catalog::item))
        .route("/art/:id/:file", get(catalog::art))
        .route("/api/ratings", get(catalog::ratings_status))
        .route("/api/ratings/key", post(catalog::ratings_key))
        .route("/api/ratings/forget", post(catalog::ratings_forget))
        .route("/api/mdblist", get(mdblist::get))
        .route("/api/mdblist/login", post(mdblist::login))
        .route("/api/mdblist/cancel", post(mdblist::cancel))
        .route("/api/mdblist/logout", post(mdblist::logout))
        .route("/api/mdblist/qr.svg", get(mdblist::qr))
        .route("/api/seerr", get(seerr::status))
        .route("/api/seerr/key", post(seerr::set_key))
        .route("/api/seerr/forget", post(seerr::forget))
        .route("/api/seerr/discover", get(seerr::discover))
        .route("/api/seerr/search", get(seerr::search))
        .route("/api/seerr/title/:kind/:id", get(seerr::title))
        .route("/api/seerr/requests", get(seerr::requests))
        .route("/api/seerr/request", post(seerr::create_request))
        .route("/api/seerr/request/:id/cancel", post(seerr::cancel_request))
        .route("/api/seerr/request/:id/retry", post(seerr::retry_request))
        .route("/api/seerr/targets", get(seerr::targets))
        .route("/api/seerr/test", post(seerr::test))
        .route("/api/seerr/img/:size/:file", get(seerr::image))
        .route("/api/power", get(power::get).post(power::post))
        .route("/api/play", post(player::play))
        .route("/api/pause", post(player::pause))
        .route("/api/seek", post(player::seek))
        .route("/api/audio", post(player::audio))
        .route("/api/subtitle", post(player::subtitle))
        .route("/api/sleep", post(player::sleep))
        .route("/api/stop", post(player::stop))
        .route("/api/watched", post(progress::watched))
        .route("/api/player", get(player::status))
        .route("/api/player/subtitle/:id", get(player::subtitle_image))
        .route("/api/note", post(player::note))
        .route("/api/settings", get(settings::get).post(settings::post))
        .route("/api/display", get(display::get))
        .route("/api/locale", get(locale::get))
        .route("/api/jellyfin", get(account::status))
        .route("/api/jellyfin/login", post(account::login))
        .route("/api/jellyfin/token", post(account::token))
        .route("/api/jellyfin/logout", post(account::logout))
        .route("/api/users", get(users::list))
        .route("/api/users/switch", post(users::switch))
        .route("/api/users/:id/avatar", get(users::avatar))
        .route("/api/input", get(input_stream))
        .route("/api/key", post(press_key))
        .route("/api/text", post(remote::text))
        .route("/api/ui", post(remote::report))
        .route("/api/remote", get(remote::stream))
        .route("/telemetry", post(telemetry))
        .fallback_service(ServeDir::new(web))
        .layer(axum::middleware::from_fn(same_origin_posts))
        .layer(axum::middleware::from_fn(page_caching))
        .with_state(app)
}

/// How long a browser keeps the files of the pages. They come from the Nix store, where every file is dated 1970: a
/// browser would keep such a file for years by its age, and a check with that date would always say it is unchanged.
/// So the date goes, the pages and the remote are checked on every load, and the bundles, whose names change with
/// their content, are kept.
pub(crate) async fn page_caching(mut request: axum::extract::Request, next: axum::middleware::Next) -> axum::response::Response {
    let path = request.uri().path().to_string();
    let file = !(path.starts_with("/api/") || path.starts_with("/art/") || path == "/telemetry");
    if file {
        // a browser that kept a file with the date of 1970 asks whether it changed since; it always would be "no"
        let headers = request.headers_mut();
        headers.remove(axum::http::header::IF_MODIFIED_SINCE);
        headers.remove(axum::http::header::IF_NONE_MATCH);
    }
    let mut response = next.run(request).await;
    if file && response.status().is_success() {
        let headers = response.headers_mut();
        headers.remove(axum::http::header::LAST_MODIFIED);
        let policy = if path.starts_with("/assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
        headers.insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static(policy));
    }
    response
}

/// A page of another site must not press buttons here: a POST that names an origin (a browser always does for a
/// request from a page) has to come from this server's own address. Requests without one, from scripts and tools, pass.
async fn same_origin_posts(request: axum::extract::Request, next: axum::middleware::Next) -> axum::response::Response {
    use axum::response::IntoResponse;
    if request.method() == axum::http::Method::POST {
        let header = |name: &str| request.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
        if let (Some(origin), Some(host)) = (header("origin"), header("host")) {
            let origin_host = origin.split("://").nth(1).unwrap_or("");
            if origin_host != host {
                return StatusCode::FORBIDDEN.into_response();
            }
        }
    }
    next.run(request).await
}

async fn health(State(app): State<App>) -> Json<serde_json::Value> {
    let items = app.library.read().unwrap().len();
    Json(serde_json::json!({ "ok": true, "items": items, "jellyfin": app.client.read().unwrap().is_some(), "version": env!("CARGO_PKG_VERSION") }))
}

#[derive(serde::Deserialize, Default)]
struct RowsQuery {
    /// `home` (default), `movies`, `shows`, `favourites` or `search`.
    tab: Option<String>,
    /// The words of a search.
    q: Option<String>,
}

async fn api_rows(State(app): State<App>, axum::extract::Query(query): axum::extract::Query<RowsQuery>) -> Result<Json<rows::Rows>, StatusCode> {
    let tab = query.tab.unwrap_or_else(|| "home".to_string());
    // the locks are always taken in the same order: the library, then the scores
    let library = app.library.read().unwrap();
    let ratings = app.ratings.read().unwrap();
    match tab.as_str() {
        "movies" => return Ok(Json(rows::movies_rows(&library, &ratings))),
        "shows" => return Ok(Json(rows::shows_rows(&library, &ratings))),
        "search" => return Ok(Json(rows::search_rows(&library, query.q.as_deref().unwrap_or(""), &ratings))),
        "favourites" => {
            let client = app.client.read().unwrap().clone();
            let Some(client) = client else { return Ok(Json(rows::favourite_rows(Vec::new(), &ratings))) };
            drop(ratings);
            drop(library);
            let favourites = tokio::task::spawn_blocking(move || client.favourites())
                .await
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
                .map_err(|_| StatusCode::BAD_GATEWAY)?;
            return Ok(Json(rows::favourite_rows(favourites, &app.ratings.read().unwrap())));
        }
        _ => {}
    }
    drop(ratings);
    drop(library);
    // The resume points change whenever something is watched, so they are read live; the rest comes from the synced library.
    let current_client = app.client.read().unwrap().clone();
    let app_for_ratings = app.clone();
    let resume: Vec<Item> = match current_client {
        Some(client) => tokio::task::spawn_blocking(move || {
            let items = client.resume(12)?;
            let ids: Vec<String> = items.iter().filter_map(|i| i.imdb_id.clone()).collect();
            catalog::ensure_ratings(&app_for_ratings, &ids, 12);
            Ok::<_, jellyfin::Error>(items)
        })
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .map_err(|_| StatusCode::BAD_GATEWAY)?,
        None => rows::fixture_resume(&app.library.read().unwrap()),
    };
    Ok(Json(rows::home_rows(&app.library.read().unwrap(), resume, &app.ratings.read().unwrap())))
}

async fn telemetry(State(app): State<App>, body: String) -> StatusCode {
    match &app.telemetry {
        Some(path) => {
            use tokio::io::AsyncWriteExt;
            let line = format!("{body}\n");
            match tokio::fs::OpenOptions::new().create(true).append(true).open(path.as_path()).await {
                Ok(mut file) => {
                    // a tokio File writes in the background and drops unflushed data
                    let _ = file.write_all(line.as_bytes()).await;
                    let _ = file.flush().await;
                }
                Err(_) => return StatusCode::INTERNAL_SERVER_ERROR,
            }
        }
        None => eprintln!("{body}"),
    }
    StatusCode::NO_CONTENT
}

/// Server-sent events with the keys of the game controllers, one `data:` line per key.
#[derive(serde::Deserialize)]
struct KeyBody {
    key: String,
}

/// Presses a key of the UI as a remote would (`ArrowDown`, `Enter`, `a`); for scripted tests of the screens. The server
/// listens on the loopback address only.
async fn press_key(State(app): State<App>, Json(body): Json<KeyBody>) -> StatusCode {
    // a name of a key (`ArrowDown`, `VolumeUp`) or one printable character; a line break would break the event stream
    let named = body.key.len() <= 16 && body.key.chars().all(|c| c.is_ascii_alphanumeric());
    let single = body.key.chars().count() == 1 && body.key.chars().all(|c| !c.is_control());
    if !named && !single {
        return StatusCode::BAD_REQUEST;
    }
    let _ = app.input.send(body.key);
    StatusCode::NO_CONTENT
}

async fn input_stream(
    State(app): State<App>,
) -> axum::response::sse::Sse<impl tokio_stream::Stream<Item = Result<axum::response::sse::Event, std::convert::Infallible>>> {
    use tokio_stream::StreamExt;
    let keys = tokio_stream::wrappers::BroadcastStream::new(app.input.subscribe())
        .filter_map(|key| key.ok())
        .map(|key| Ok(remote::event_of(key)));
    axum::response::sse::Sse::new(keys).keep_alive(axum::response::sse::KeepAlive::default())
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

#[tokio::main]
async fn main() {
    let bind = env("LUMON_BIND").unwrap_or_else(|| "127.0.0.1:8099".into());
    let web = PathBuf::from(env("LUMON_WEB").unwrap_or_else(|| "ui/dist".into()));
    let cache = PathBuf::from(env("LUMON_CACHE").unwrap_or_else(|| "library.json".into()));

    // the settings file holds the Jellyfin account; the environment is the fallback
    let stored = env("LUMON_SETTINGS").map(|p| settings::Stored::load(std::path::Path::new(&p))).unwrap_or_default();
    let client = match (&stored.jellyfin, env("JELLYFIN_URL"), env("JELLYFIN_TOKEN"), env("JELLYFIN_USER")) {
        (Some(c), _, _, _) => Some(c.client()),
        (None, Some(url), Some(token), Some(user)) => Some(Client::new(&url, &token, &user)),
        _ => None,
    };

    let library = match (&client, env("LUMON_FIXTURES")) {
        (None, Some(path)) => {
            let items: Vec<Item> = serde_json::from_slice(&std::fs::read(&path).expect("fixture file")).expect("fixture JSON");
            Library::from_items(items)
        }
        _ => Library::load(&cache),
    };
    let library = Arc::new(RwLock::new(library));

    let client = Arc::new(RwLock::new(client));
    let ratings_wake = Arc::new(tokio::sync::Notify::new());
    let resync = Arc::new(tokio::sync::Notify::new());
    {
        let (client, library, cache, resync) = (client.clone(), library.clone(), cache.clone(), resync.clone());
        let ratings_wake = ratings_wake.clone();
        tokio::spawn(async move {
            loop {
                let current = client.read().unwrap().clone();
                if let Some(current) = current {
                    let (library, cache, shared) = (library.clone(), cache.clone(), client.clone());
                    // the copy is synced without holding any lock; readers see the old library until the swap
                    let result = tokio::task::spawn_blocking(move || {
                        let mut working = library.read().unwrap().clone();
                        let delta = working.sync(&current)?;
                        // a user switch meanwhile brought the library of the new user; this one is of the old
                        if shared.read().unwrap().as_ref().map(|c| c.user_id()) != Some(current.user_id()) {
                            return Err("the user changed during the sync".into());
                        }
                        let _ = working.save(&cache);
                        *library.write().unwrap() = working;
                        Ok::<_, jellyfin::Error>(delta)
                    })
                    .await;
                    match result {
                        Ok(Ok(delta)) => {
                            eprintln!("sync: {} changed, {} removed", delta.upserted, delta.removed.len());
                            ratings_wake.notify_one();
                        }
                        Ok(Err(error)) => eprintln!("sync failed: {error}"),
                        Err(error) => eprintln!("sync task failed: {error}"),
                    }
                }
                // a sign-in wakes the loop at once
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(60)) => {}
                    _ = resync.notified() => {}
                }
            }
        });
    }
    // Real-time Jellyfin WebSocket listener for UserDataChanged and LibraryChanged push events.
    {
        let (client, library, cache, resync) = (client.clone(), library.clone(), cache.clone(), resync.clone());
        tokio::spawn(async move {
            let acting = client.clone();
            let mut backoff = Duration::from_secs(2);
            loop {
                let Some(current) = client.read().unwrap().clone() else {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    continue;
                };
                let (library, cache, resync_inner, acting) = (library.clone(), cache.clone(), resync.clone(), acting.clone());
                let res = tokio::task::spawn_blocking(move || -> jellyfin::Result<()> {
                    let mut ws = current.connect_websocket()?;
                    eprintln!("jellyfin ws: connected");
                    loop {
                        match ws.next_event()? {
                            Some(jellyfin::WsEvent::UserDataChanged(updates)) => {
                                // the events of the token's own user, while the box acts as another one, are not this library's
                                let user = acting.read().unwrap().as_ref().map(|c| jellyfin::plain_id(c.user_id())).unwrap_or_default();
                                let mut lib = library.write().unwrap();
                                let mut changed = false;
                                for u in updates.iter().filter(|u| u.user_id.is_empty() || u.user_id == user) {
                                    if lib.apply_user_data_update(u) {
                                        changed = true;
                                    }
                                }
                                if changed {
                                    let _ = lib.save(&cache);
                                }
                            }
                            Some(jellyfin::WsEvent::LibraryChanged) => {
                                resync_inner.notify_one();
                            }
                            Some(jellyfin::WsEvent::KeepAlive) | None => {}
                        }
                    }
                })
                .await;
                if let Ok(Err(e)) = res {
                    eprintln!("jellyfin ws: disconnected ({e}), reconnecting in {}s", backoff.as_secs());
                }
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(60));
            }
        });
    }

    let ratings_path = env("LUMON_RATINGS").map(PathBuf::from);
    let ratings = Arc::new(RwLock::new(ratings_path.as_deref().map(ratings::Cache::load).unwrap_or_default()));
    let omdb_key = Arc::new(RwLock::new(stored.omdb_key.clone().or_else(|| env("OMDB_KEY").map(settings::Secret))));
    let default_mode = env("LUMON_DEFAULT_MODE").unwrap_or_else(|| "1080p60hz".to_string());
    // the API has no sign-in: it listens on the loopback address unless the operator says otherwise
    let loopback = bind.parse::<std::net::SocketAddr>().map(|a| a.ip().is_loopback()).unwrap_or(false);
    if !loopback && env("LUMON_ALLOW_REMOTE").is_none() {
        eprintln!("lumon-server: {bind} is not a loopback address; the API has no sign-in. Set LUMON_ALLOW_REMOTE=1 to listen there anyway.");
        std::process::exit(2);
    }
    let listener = tokio::net::TcpListener::bind(&bind).await.expect("bind");
    eprintln!("lumon-server on http://{bind}, UI from {}", web.display());

    let (shell_handle, shell_thread) = match env("LUMON_SHELL_BIN") {
        Some(bin) => {
            let extra_args = env("LUMON_SHELL_ARGS")
                .map(|s| s.split_whitespace().map(String::from).collect())
                .unwrap_or_default();
            let (handle, thread) = shell::start(shell::ShellConfig {
                bin: PathBuf::from(bin),
                bind: bind.clone(),
                initial_page: env("LUMON_INITIAL_PAGE").unwrap_or_else(|| "index.html?video=1&cssglass=1".to_string()),
                default_mode: default_mode.clone(),
                extra_args,
                log_path: env("LUMON_SHELL_LOG").map(PathBuf::from),
            });
            (Some(handle), Some(thread))
        }
        None => (None, None),
    };

    let settings_arc = Arc::new(RwLock::new(stored.settings.clone()));
    let input_tx = tokio::sync::broadcast::channel(64).0;
    let cec_handle = cec::start(input_tx.clone(), settings_arc.clone());

    let app = App {
        omdb_key,
        ratings,
        ratings_path,
        ratings_wake,
        omdb_base: env("LUMON_OMDB_BASE"),
        art_dir: env("LUMON_ART").map(PathBuf::from),
        web: web.clone(),
        power: power::Commands::from_env(),
        cec: cec_handle,
        mdblist: mdblist::State::new(env("LUMON_MDBLIST_CLIENT_ID"), env("LUMON_MDBLIST_BASE"), stored.mdblist.clone()),
        seerr: seerr::State::new(stored.seerr.clone().or_else(|| Some(seerr::Account { url: seerr::normalize_url(&env("SEERR_URL")?)?, key: settings::Secret(env("SEERR_KEY")?), user_id: None, users: Default::default() })), env("LUMON_TMDB_IMAGE_BASE")),
        library,
        client,
        credentials: Arc::new(RwLock::new(stored.jellyfin.clone())),
        resync,
        telemetry: env("LUMON_TELEMETRY").map(|p| Arc::new(PathBuf::from(p))),
        player: Arc::new(Mutex::new(None)),
        sleep_at: Arc::new(Mutex::new(None)),
        lifecycle: Arc::new(tokio::sync::Mutex::new(())),
        play_file: env("LUMON_PLAY_FILE").map(PathBuf::from),
        force_play_file: env("LUMON_PLAY_FILE_FORCE").is_some(),
        shell: shell_handle.clone(),
        default_mode,
        last_played: Arc::new(Mutex::new(String::new())),
        playing: Arc::new(Mutex::new(None)),
        dv_state: Arc::new(Mutex::new(String::new())),
        settings: settings_arc,
        settings_path: env("LUMON_SETTINGS").map(PathBuf::from),
        note: Arc::new(Mutex::new(String::new())),
        input: input_tx,
        ui_state: tokio::sync::watch::channel(remote::IDLE.to_string()).0,
    };
    {
        let mut rx = app.input.subscribe();
        let cec = app.cec.clone();
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(key) => {
                        if let Some(vk) = cec::VolumeKey::from_key(&key) {
                            cec.volume(vk);
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
    }
    catalog::start_ratings_loop(app.clone());
    progress::start_loop(app.clone());
    input::start(app.input.clone(), input::Layout::from_name(&env("LUMON_PAD_LAYOUT").unwrap_or_default()), env("LUMON_KEYBOARDS").as_deref() != Some("0"));

    // the phone remote: a second listener with only the routes the remote page needs
    if let Some(remote_bind) = env("LUMON_REMOTE_BIND") {
        let remote_listener = tokio::net::TcpListener::bind(&remote_bind).await.expect("bind remote");
        eprintln!("lumon-server: phone remote on http://{remote_bind}/remote/");
        tokio::spawn(std::future::IntoFuture::into_future(axum::serve(remote_listener, remote::router(app.clone(), &web))));
    }

    let shutdown_app = app.clone();
    axum::serve(listener, router(app, &web))
        .with_graceful_shutdown(async {
            let ctrl_c = tokio::signal::ctrl_c();
            #[cfg(unix)]
            let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("SIGTERM handler");
            #[cfg(unix)]
            tokio::select! {
                _ = ctrl_c => {}
                _ = term.recv() => {}
            }
            #[cfg(not(unix))]
            let _ = ctrl_c.await;
        })
        .await
        .expect("serve");
    let _ = player::stop_playback(&shutdown_app).await;
    if let Some(handle) = shell_handle {
        handle.shutdown();
    }
    if let Some(thread) = shell_thread {
        let _ = thread.join();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    pub(crate) fn fixture_app(telemetry: Option<PathBuf>) -> App {
        let items: Vec<Item> = ["m1", "m2", "m3"]
            .iter()
            .map(|id| {
                serde_json::from_value(serde_json::json!({
                    "id": id, "kind": "movie", "title": id, "year": 2026, "rating": null, "runtimeMin": 90,
                    "genres": ["Drama"], "plot": "", "badges": ["4K"]
                }))
                .unwrap()
            })
            .collect();
        App {
            library: Arc::new(RwLock::new(Library::from_items(items))),
            client: Arc::new(RwLock::new(None)),
            credentials: Arc::new(RwLock::new(None)),
            resync: Arc::new(tokio::sync::Notify::new()),
            telemetry: telemetry.map(Arc::new),
            player: Arc::new(Mutex::new(None)),
            sleep_at: Arc::new(Mutex::new(None)),
            lifecycle: Arc::new(tokio::sync::Mutex::new(())),
            play_file: None,
            force_play_file: false,
            shell: None,
            default_mode: "1080p60hz".to_string(),
            last_played: Arc::new(Mutex::new(String::new())),
            playing: Arc::new(Mutex::new(None)),
            dv_state: Arc::new(Mutex::new(String::new())),
            settings: Arc::new(RwLock::new(settings::Settings::default())),
            settings_path: None,
            note: Arc::new(Mutex::new(String::new())),
            input: tokio::sync::broadcast::channel(64).0,
        ui_state: tokio::sync::watch::channel(remote::IDLE.to_string()).0,
            omdb_key: Arc::new(RwLock::new(None)),
            ratings: Arc::new(RwLock::new(ratings::Cache::default())),
            ratings_path: None,
            ratings_wake: Arc::new(tokio::sync::Notify::new()),
            omdb_base: None,
            art_dir: None,
            web: std::env::temp_dir(),
            power: power::Commands::default(),
            cec: cec::CecHandle::noop(),
            mdblist: mdblist::State::new(None, None, None),
            seerr: seerr::State::new(None, None),
        }
    }

    pub(crate) async fn get_json(router: Router, uri: &str) -> serde_json::Value {
        let response = router.oneshot(Request::get(uri).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap()
    }

    #[tokio::test]
    async fn rows_endpoint_returns_continue_watching_first() {
        let web = std::env::temp_dir();
        let json = get_json(router(fixture_app(None), &web), "/api/rows").await;
        let rows = json["rows"].as_array().unwrap();
        assert_eq!(rows[0]["id"], "continue");
        assert_eq!(rows[0]["items"][0]["progress"], 0.06);
        assert_eq!(rows[0]["items"][0]["runtimeMin"], 90);
        assert_eq!(rows[1]["title"], "Recently Added Movies");
    }

    #[tokio::test]
    async fn the_tabs_have_rows_of_their_own_and_search_filters_the_library() {
        let app = router(fixture_app(None), &std::env::temp_dir());
        let movies = get_json(app.clone(), "/api/rows?tab=movies").await;
        let titles: Vec<&str> = movies["rows"].as_array().unwrap().iter().map(|r| r["title"].as_str().unwrap()).collect();
        assert_eq!(titles, ["Recently Added Movies", "Drama"]);
        assert!(get_json(app.clone(), "/api/rows?tab=shows").await["rows"].as_array().unwrap().is_empty());
        assert!(get_json(app.clone(), "/api/rows?tab=favourites").await["rows"].as_array().unwrap().is_empty(), "no account, no favourites");
        let found = get_json(app.clone(), "/api/rows?tab=search&q=m2").await;
        assert_eq!(found["rows"][0]["items"][0]["id"], "m2");
        assert!(get_json(app, "/api/rows?tab=search&q=").await["rows"].as_array().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_post_from_a_page_of_another_origin_is_refused() {
        use tower::ServiceExt;
        let app = router(fixture_app(None), &std::env::temp_dir());
        let post = |origin: Option<&str>| {
            let mut request = Request::post("/api/key").header("content-type", "application/json").header("host", "127.0.0.1:8099");
            if let Some(origin) = origin {
                request = request.header("origin", origin);
            }
            request.body(Body::from(r#"{"key":"a"}"#)).unwrap()
        };
        assert_eq!(app.clone().oneshot(post(Some("http://evil.example"))).await.unwrap().status(), StatusCode::FORBIDDEN);
        assert_eq!(app.clone().oneshot(post(Some("http://127.0.0.1:8099"))).await.unwrap().status(), StatusCode::NO_CONTENT);
        assert_eq!(app.oneshot(post(None)).await.unwrap().status(), StatusCode::NO_CONTENT, "a tool without an origin passes");
    }

    #[tokio::test]
    async fn health_reports_the_library_size() {
        let json = get_json(router(fixture_app(None), &std::env::temp_dir()), "/api/health").await;
        assert_eq!(json["items"], 3);
        assert_eq!(json["jellyfin"], false);
        assert_eq!(json["version"], env!("CARGO_PKG_VERSION"));
    }

    pub(crate) async fn post_json(router: Router, uri: &str, body: &str) -> (StatusCode, serde_json::Value) {
        let request = Request::post(uri).header("content-type", "application/json").body(Body::from(body.to_string())).unwrap();
        let response = router.oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
    }

    #[tokio::test]
    async fn a_seek_without_a_session_changes_nothing() {
        let app = router(fixture_app(None), &std::env::temp_dir());
        let (status, json) = post_json(app, "/api/seek", r#"{"positionMs": 60000}"#).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["state"], "idle");
    }

    #[tokio::test]
    async fn settings_are_read_and_changed_over_the_api_and_kept_in_the_file() {
        let path = std::env::temp_dir().join(format!("lumon-api-settings-{}.json", std::process::id()));
        let mut state = fixture_app(None);
        state.settings_path = Some(path.clone());
        let app = router(state, &std::env::temp_dir());
        assert_eq!(get_json(app.clone(), "/api/settings").await["convertDvTo81"], false);
        let (status, json) = post_json(app.clone(), "/api/settings", r#"{"convertDvTo81": true}"#).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["convertDvTo81"], true);
        assert_eq!(get_json(app, "/api/settings").await["convertDvTo81"], true);
        assert!(settings::Stored::load(&path).settings.convert_dv_to_81, "the file has the new value");
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn the_player_is_idle_until_something_is_played() {
        let json = get_json(router(fixture_app(None), &std::env::temp_dir()), "/api/player").await;
        assert_eq!(json["state"], "idle");
    }

    #[tokio::test]
    async fn playing_an_unknown_item_is_not_found_and_without_a_source_unavailable() {
        let app = router(fixture_app(None), &std::env::temp_dir());
        assert_eq!(post_json(app.clone(), "/api/play", r#"{"id":"nope"}"#).await.0, StatusCode::NOT_FOUND);
        assert_eq!(post_json(app, "/api/play", r#"{"id":"m1"}"#).await.0, StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test]
    async fn a_missing_file_ends_in_an_error_state_that_the_status_reports() {
        let mut state = fixture_app(None);
        state.play_file = Some(PathBuf::from("/nonexistent/video.mkv"));
        let app = router(state, &std::env::temp_dir());
        let (status, first) = post_json(app.clone(), "/api/play", r#"{"id":"m1"}"#).await;
        assert_eq!(status, StatusCode::OK);
        assert!(["loading", "error"].contains(&first["state"].as_str().unwrap()));
        let mut last = serde_json::Value::Null;
        for _ in 0..50 {
            last = get_json(app.clone(), "/api/player").await;
            if last["state"] == "error" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(last["state"], "error");
        assert!(last["message"].as_str().unwrap().contains("nonexistent"), "{last}");
        let (_, stopped) = post_json(app.clone(), "/api/stop", "").await;
        assert_eq!(stopped["state"], "idle");
        assert_eq!(get_json(app, "/api/player").await["state"], "idle");
    }

    #[tokio::test]
    async fn a_key_posted_to_the_server_reaches_the_event_stream() {
        let app = fixture_app(None);
        let mut keys = app.input.subscribe();
        let router = router(app, &std::env::temp_dir());
        let (status, _) = post_json(router.clone(), "/api/key", r#"{"key":"ArrowDown"}"#).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(keys.try_recv().unwrap(), "ArrowDown");
        let (status, _) = post_json(router.clone(), "/api/key", r#"{"key":"averyveryverylongkeyname"}"#).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _) = post_json(router, "/api/key", "{\"key\":\"\\r\"}").await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "a carriage return would break the stream");
    }

    #[tokio::test]
    async fn controller_keys_arrive_on_the_event_stream() {
        let state = fixture_app(None);
        let sender = state.input.clone();
        let response = router(state, &std::env::temp_dir()).oneshot(Request::get("/api/input").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["content-type"], "text/event-stream");
        sender.send("ArrowDown".to_string()).unwrap();
        let mut body = response.into_body();
        let frame = tokio::time::timeout(std::time::Duration::from_secs(2), body.frame()).await.unwrap().unwrap().unwrap();
        let text = String::from_utf8(frame.into_data().unwrap().to_vec()).unwrap();
        assert_eq!(text, "data: ArrowDown\n\n");
    }

    #[tokio::test]
    async fn telemetry_is_appended_to_the_log() {
        let log = std::env::temp_dir().join(format!("lumon-telemetry-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&log);
        let app = router(fixture_app(Some(log.clone())), &std::env::temp_dir());
        let response = app
            .oneshot(Request::post("/telemetry").body(Body::from(r#"{"fps":60}"#)).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "{\"fps\":60}\n");
        std::fs::remove_file(log).unwrap();
    }
}
