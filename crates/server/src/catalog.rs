//! What the screens show about a title, fetched from Jellyfin and OMDb and kept on the box: the details with the
//! tracks and the episodes (`/api/item/:id`), the artwork (`/art/:id/:file`) and the scores of IMDb, Rotten
//! Tomatoes and Metacritic (`/api/ratings`).

use crate::settings::Secret;
use crate::App;
use axum::{
    body::Body,
    extract::{Path, State},
    http::{header, StatusCode},
    response::Response,
    Json,
};
use jellyfin::{Client, Item};
use ratings::{Cache, Omdb};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path as FsPath;
use std::time::{Duration, SystemTime};
#[cfg(test)]
use std::path::PathBuf;
#[cfg(test)]
use std::sync::{Arc, RwLock};

/// An item with the scores of the other services next to its own.
#[derive(Debug, Serialize)]
pub struct View {
    #[serde(flatten)]
    pub item: Item,
    pub ratings: Scores,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Scores {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub imdb: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rotten_tomatoes: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metacritic: Option<u32>,
}

impl View {
    /// OMDb's scores where it has them; the server's own critic score stands in for Rotten Tomatoes.
    pub fn of(item: Item, cache: &Cache) -> View {
        let found = item.imdb_id.as_deref().and_then(|id| cache.get(id));
        let scores = Scores {
            imdb: found.as_ref().and_then(|r| r.imdb),
            rotten_tomatoes: found.as_ref().and_then(|r| r.rotten_tomatoes).or(item.critic_rating),
            metacritic: found.as_ref().and_then(|r| r.metacritic),
        };
        View { item, ratings: scores }
    }
}

fn blocking_failed<T>(_: T) -> StatusCode {
    StatusCode::INTERNAL_SERVER_ERROR
}

/// A title with its episodes.
#[derive(Debug, Serialize)]
pub struct Details {
    pub item: View,
    pub episodes: Vec<View>,
}

/// The details of one title; for a series also its episodes.
pub async fn item(State(app): State<App>, Path(id): Path<String>) -> Result<Json<Details>, StatusCode> {
    let id = id.to_lowercase();
    // the id goes into a path on the Jellyfin server
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(StatusCode::NOT_FOUND);
    }
    let known = app.library.read().unwrap().get(&id).cloned();
    let client = app.client.read().unwrap().clone();
    let (item, episodes) = tokio::task::spawn_blocking(move || -> Result<(Item, Vec<Item>), StatusCode> {
        let item = match (known, &client) {
            // a movie or an episode is read again: what was watched changes outside of this program too
            (Some(item), Some(client)) if item.kind != "series" => client.item(&id).unwrap_or(item),
            (Some(item), _) => item,
            (None, Some(client)) => client.item(&id).map_err(|_| StatusCode::NOT_FOUND)?,
            (None, None) => return Err(StatusCode::NOT_FOUND),
        };
        let episodes = match (&client, item.kind.as_str()) {
            (Some(client), "series") => client.episodes(&item.id).map_err(|error| {
                eprintln!("episodes of {}: {error}", item.id);
                StatusCode::BAD_GATEWAY
            })?,
            _ => Vec::new(),
        };
        Ok((item, episodes))
    })
    .await
    .map_err(blocking_failed)??;
    let cache = app.ratings.read().unwrap();
    Ok(Json(Details { item: View::of(item, &cache), episodes: episodes.into_iter().map(|e| View::of(e, &cache)).collect() }))
}

/// The images of Jellyfin that stand behind each file name of the UI, and the widest size kept.
fn art_source(file: &str) -> Option<(&'static [&'static str], u32)> {
    Some(match file {
        "poster.jpg" => (&["Primary"], 480),
        "card.jpg" => (&["Thumb", "Backdrop", "Primary"], 828),
        "backdrop.jpg" => (&["Backdrop", "Primary"], 1920),
        "logo.png" => (&["Logo"], 720),
        _ => return None,
    })
}

fn sniff(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        "image/png"
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else {
        "image/jpeg"
    }
}

/// How long a "this item has no such image" answer is believed.
const MISSING_FOR: Duration = Duration::from_secs(24 * 3600);

/// The image from the cache, or from Jellyfin into the cache. `Ok(None)` when the item has none.
/// A change of the item on the server (its save time) empties its folder first.
fn fetch_art(dir: &FsPath, client: &Client, saved: Option<&str>, id: &str, file: &str) -> Result<Option<Vec<u8>>, jellyfin::Error> {
    let Some((kinds, width)) = art_source(file) else { return Ok(None) };
    let folder = dir.join(id);
    let stamp = folder.join(".saved");
    let current = saved.unwrap_or("");
    if std::fs::read_to_string(&stamp).map(|s| s != current).unwrap_or(true) {
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder)?;
        std::fs::write(&stamp, current)?;
    }
    let path = folder.join(file);
    if let Ok(bytes) = std::fs::read(&path) {
        return Ok(Some(bytes));
    }
    let missing = folder.join(format!("{file}.missing"));
    if std::fs::metadata(&missing).and_then(|m| m.modified()).ok().and_then(|t| SystemTime::now().duration_since(t).ok()).is_some_and(|age| age < MISSING_FOR) {
        return Ok(None);
    }
    for kind in kinds {
        if let Some((bytes, _)) = client.image(id, kind, width)? {
            let tmp = path.with_extension("part");
            std::fs::write(&tmp, &bytes)?;
            std::fs::rename(&tmp, &path)?;
            return Ok(Some(bytes));
        }
    }
    std::fs::write(&missing, b"")?;
    Ok(None)
}

fn image_response(bytes: Vec<u8>) -> Response {
    Response::builder()
        .header(header::CONTENT_TYPE, sniff(&bytes))
        .header(header::CACHE_CONTROL, "public, max-age=86400")
        .body(Body::from(bytes))
        .unwrap()
}

/// Artwork: from Jellyfin (kept on disk) when the box is signed in, else the art that comes with the UI.
pub async fn art(State(app): State<App>, Path((id, file)): Path<(String, String)>) -> Result<Response, StatusCode> {
    if art_source(&file).is_none() || id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(StatusCode::NOT_FOUND);
    }
    let client = app.client.read().unwrap().clone();
    if let (Some(dir), Some(client)) = (app.art_dir.clone(), client) {
        let saved = app.library.read().unwrap().get(&id.to_lowercase()).and_then(|i| i.saved.clone());
        let (lookup_id, lookup_file) = (id.to_lowercase(), file.clone());
        let found = tokio::task::spawn_blocking(move || fetch_art(&dir, &client, saved.as_deref(), &lookup_id, &lookup_file)).await.map_err(blocking_failed)?;
        match found {
            Ok(Some(bytes)) => return Ok(image_response(bytes)),
            Ok(None) => {}
            Err(error) => {
                eprintln!("art: {id}/{file}: {error}");
                return Err(StatusCode::BAD_GATEWAY);
            }
        }
    }
    match tokio::fs::read(app.web.join("art").join(&id).join(&file)).await {
        Ok(bytes) => Ok(image_response(bytes)),
        Err(_) => Err(StatusCode::NOT_FOUND),
    }
}

// ---------------------------------------------------------------------------------------------- ratings

fn omdb(app: &App, key: &str) -> Omdb {
    match &app.omdb_base {
        Some(base) => Omdb::with_base(base, key),
        None => Omdb::new(key),
    }
}

fn ratings_view(app: &App) -> Value {
    let wanted = app.library.read().unwrap().iter().filter(|i| i.imdb_id.is_some()).count();
    let cache = app.ratings.read().unwrap();
    let fetched = app.library.read().unwrap().iter().filter_map(|i| i.imdb_id.as_deref()).filter(|id| cache.get(id).is_some_and(|r| !r.is_empty())).count();
    json!({ "configured": app.omdb_key.read().unwrap().is_some(), "titles": wanted, "fetched": fetched })
}

pub async fn ratings_status(State(app): State<App>) -> Json<Value> {
    Json(ratings_view(&app))
}

#[derive(Deserialize)]
pub struct KeyBody {
    pub key: String,
}

/// Checks the key against a known title, keeps it in the settings file and starts fetching the scores.
pub async fn ratings_key(State(app): State<App>, Json(body): Json<KeyBody>) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let key = body.key.trim().to_string();
    if key.is_empty() {
        return Err((StatusCode::BAD_REQUEST, Json(json!({ "error": "the key is empty" }))));
    }
    let probe = key.clone();
    let client = omdb(&app, &probe);
    let checked = tokio::task::spawn_blocking(move || client.fetch("tt0111161"))
        .await
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "internal error" }))))?;
    match checked {
        Ok(Some(_)) => {}
        Ok(None) => return Err((StatusCode::BAD_GATEWAY, Json(json!({ "error": "OMDb does not know the test title" })))),
        Err(error) => {
            let message = error.to_string();
            let status = if message.contains("Invalid API key") { StatusCode::UNAUTHORIZED } else { StatusCode::BAD_GATEWAY };
            return Err((status, Json(json!({ "error": message }))));
        }
    }
    *app.omdb_key.write().unwrap() = Some(Secret(key));
    app.persist().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "the settings file could not be written" }))))?;
    app.ratings_wake.notify_one();
    Ok(Json(ratings_view(&app)))
}

pub async fn ratings_forget(State(app): State<App>) -> Result<Json<Value>, StatusCode> {
    *app.omdb_key.write().unwrap() = None;
    app.persist().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(ratings_view(&app)))
}

/// Titles asked for in one round; the free key allows a thousand a day.
const PER_ROUND: usize = 300;

/// One round: asks OMDb for the titles of the library without a fresh answer. Returns how many were fetched.
pub fn refresh_ratings(app: &App) -> usize {
    let Some(key) = app.omdb_key.read().unwrap().clone() else { return 0 };
    let ids: Vec<String> = app.library.read().unwrap().iter().filter_map(|i| i.imdb_id.clone()).collect();
    let mut working = Cache::default();
    // work on a copy: the lookups take a while and the screens read the cache meanwhile
    {
        let cache = app.ratings.read().unwrap();
        for id in &ids {
            if let Some(found) = cache.get(id) {
                working.put(id, &found);
            }
        }
    }
    let (fetched, error) = working.refresh(&omdb(app, &key.0), &ids, PER_ROUND);
    if let Some(error) = error {
        eprintln!("ratings: {error}");
    }
    if fetched > 0 {
        let mut cache = app.ratings.write().unwrap();
        for id in &ids {
            if let Some(found) = working.get(id) {
                cache.put(id, &found);
            }
        }
        if let Some(path) = &app.ratings_path {
            let _ = cache.save(path);
        }
        eprintln!("ratings: {fetched} titles fetched");
    }
    fetched
}

/// Fetches the scores after each sync and a new key, and again every six hours.
pub fn start_ratings_loop(app: App) {
    tokio::spawn(async move {
        loop {
            let round = app.clone();
            let _ = tokio::task::spawn_blocking(move || refresh_ratings(&round)).await;
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(6 * 3600)) => {}
                _ = app.ratings_wake.notified() => {}
            }
        }
    });
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{fixture_app, get_json, post_json};
    use crate::router;
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use jellyfin::Library;
    use std::io::{Read, Write};
    use tower::ServiceExt;

    type Route = (&'static str, &'static str, &'static str, Vec<u8>);

    /// A server that answers `count` requests: the first route whose pattern is in the request line decides the
    /// status, the content type and the body. Returns the base URL and the request lines it saw.
    fn serve(count: usize, routes: Vec<Route>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for _ in 0..count {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap();
                let line = String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or("").to_string();
                let (status, kind, body) = routes.iter().find(|r| line.contains(r.0)).map(|r| (r.1, r.2, r.3.clone())).unwrap_or(("404 Not Found", "text/plain", Vec::new()));
                let head = format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
                seen.push(line);
            }
            seen
        });
        (url, handle)
    }

    fn movie(id: &str, imdb: Option<&str>, saved: &str) -> Item {
        serde_json::from_value(json!({
            "id": id, "kind": "movie", "title": id, "year": 2021, "rating": 7.9, "runtimeMin": 155, "genres": [], "plot": "", "badges": [],
            "imdbId": imdb, "criticRating": 61
        }))
        .map(|mut i: Item| {
            i.saved_for_tests(saved);
            i
        })
        .unwrap()
    }

    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 1, 2, 3, 4];

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lumen-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    async fn get_bytes(app: axum::Router, uri: &str) -> (StatusCode, String, Vec<u8>) {
        let response = app.oneshot(Request::get(uri).body(Body::empty()).unwrap()).await.unwrap();
        let status = response.status();
        let kind = response.headers().get(header::CONTENT_TYPE).map(|v| v.to_str().unwrap().to_string()).unwrap_or_default();
        (status, kind, response.into_body().collect().await.unwrap().to_bytes().to_vec())
    }

    #[tokio::test]
    async fn artwork_comes_from_jellyfin_is_kept_on_disk_and_is_served_again_without_asking() {
        let (url, seen) = serve(1, vec![("/Items/a1/Images/Backdrop", "200 OK", "image/png", PNG.to_vec())]);
        let dir = temp_dir("art");
        let mut state = fixture_app(None);
        state.library = Arc::new(RwLock::new(Library::from_items(vec![movie("a1", None, "t1")])));
        state.client = Arc::new(RwLock::new(Some(Client::new(&url, "tok", "user"))));
        state.art_dir = Some(dir.clone());
        let app = router(state, &std::env::temp_dir());
        let (status, kind, body) = get_bytes(app.clone(), "/art/a1/backdrop.jpg").await;
        assert_eq!((status, kind.as_str(), body.as_slice()), (StatusCode::OK, "image/png", PNG));
        assert_eq!(std::fs::read(dir.join("a1/backdrop.jpg")).unwrap(), PNG);
        // the Jellyfin of this test answers one request only: the second one must come from the disk
        let (status, _, body) = get_bytes(app, "/art/a1/backdrop.jpg").await;
        assert_eq!((status, body.as_slice()), (StatusCode::OK, PNG));
        assert_eq!(seen.join().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn an_image_jellyfin_does_not_have_is_not_asked_for_again_and_falls_back_to_the_bundled_art() {
        let (url, seen) = serve(1, vec![]);
        let (dir, web) = (temp_dir("art-missing"), temp_dir("web"));
        std::fs::create_dir_all(web.join("art/a1")).unwrap();
        std::fs::write(web.join("art/a1/logo.png"), PNG).unwrap();
        let mut state = fixture_app(None);
        state.library = Arc::new(RwLock::new(Library::from_items(vec![movie("a1", None, "t1")])));
        state.client = Arc::new(RwLock::new(Some(Client::new(&url, "tok", "user"))));
        state.art_dir = Some(dir.clone());
        state.web = web.clone();
        let app = router(state, &web);
        let (status, _, body) = get_bytes(app.clone(), "/art/a1/logo.png").await;
        assert_eq!((status, body.as_slice()), (StatusCode::OK, PNG), "the art of the UI stands in");
        let (status, _, _) = get_bytes(app.clone(), "/art/a1/logo.png").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(seen.join().unwrap(), ["GET /Items/a1/Images/Logo?maxWidth=720&quality=90 HTTP/1.1"], "asked once");
        let (status, _, _) = get_bytes(app.clone(), "/art/a1/poster.jpg").await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "a Jellyfin that cannot be reached is an error, not a missing image");
        let (status, _, _) = get_bytes(app, "/art/a1/..%2Fsecret").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let _ = (std::fs::remove_dir_all(dir), std::fs::remove_dir_all(web));
    }

    #[tokio::test]
    async fn a_changed_item_on_the_server_drops_its_cached_art() {
        let (url, seen) = serve(1, vec![("/Items/a1/Images/Primary", "200 OK", "image/png", b"\x89PNGnew".to_vec())]);
        let dir = temp_dir("art-changed");
        std::fs::create_dir_all(dir.join("a1")).unwrap();
        std::fs::write(dir.join("a1/.saved"), "t1").unwrap();
        std::fs::write(dir.join("a1/poster.jpg"), b"old").unwrap();
        let mut state = fixture_app(None);
        state.library = Arc::new(RwLock::new(Library::from_items(vec![movie("a1", None, "t2")])));
        state.client = Arc::new(RwLock::new(Some(Client::new(&url, "tok", "user"))));
        state.art_dir = Some(dir.clone());
        let (_, _, body) = get_bytes(router(state, &std::env::temp_dir()), "/art/a1/poster.jpg").await;
        assert_eq!(body, b"\x89PNGnew");
        assert_eq!(seen.join().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn the_details_carry_the_scores_of_the_cache_and_the_episodes_of_a_series() {
        let episodes = br#"{"Items":[{"Id":"E2","Type":"Episode","Name":"Two","ParentIndexNumber":1,"IndexNumber":2},
            {"Id":"E1","Type":"Episode","Name":"One","ParentIndexNumber":1,"IndexNumber":1}],"TotalRecordCount":2}"#;
        let (url, _) = serve(2, vec![("/Shows/s1/Episodes", "200 OK", "application/json", episodes.to_vec())]);
        let mut series = movie("s1", Some("tt0903747"), "t1");
        series.kind = "series".into();
        let mut state = fixture_app(None);
        state.library = Arc::new(RwLock::new(Library::from_items(vec![movie("a1", Some("tt1160419"), "t1"), series])));
        state.client = Arc::new(RwLock::new(Some(Client::new(&url, "tok", "user"))));
        state.ratings.write().unwrap().put("tt1160419", &ratings::Ratings { imdb: Some(8.0), rotten_tomatoes: Some(83), metacritic: Some(74), fetched: 1 });
        let app = router(state, &std::env::temp_dir());

        let json = get_json(app.clone(), "/api/item/A1").await;
        assert_eq!(json["item"]["ratings"], json!({ "imdb": 8.0, "rottenTomatoes": 83, "metacritic": 74 }));
        assert!((json["item"]["rating"].as_f64().unwrap() - 7.9).abs() < 0.01, "the server's own score stays next to them");
        assert_eq!(json["episodes"], json!([]));

        let json = get_json(app.clone(), "/api/item/s1").await;
        assert_eq!(json["item"]["ratings"], json!({ "rottenTomatoes": 61 }), "without OMDb the critic score of Jellyfin is the Rotten Tomatoes score");
        let titles: Vec<&str> = json["episodes"].as_array().unwrap().iter().map(|e| e["title"].as_str().unwrap()).collect();
        assert_eq!(titles, ["One", "Two"]);

        let response = app.oneshot(Request::get("/api/item/unknown").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    const SHAWSHANK: &str = r#"{"imdbRating":"9.3","Metascore":"82","Ratings":[{"Source":"Rotten Tomatoes","Value":"89%"}],"Response":"True"}"#;

    #[tokio::test]
    async fn the_omdb_key_is_checked_kept_in_the_settings_file_and_never_returned() {
        let (url, seen) = serve(2, vec![("apikey=GOOD", "200 OK", "application/json", SHAWSHANK.as_bytes().to_vec()), ("apikey=BAD", "200 OK", "application/json", br#"{"Response":"False","Error":"Invalid API key!"}"#.to_vec())]);
        let path = std::env::temp_dir().join(format!("lumen-omdb-{}.json", std::process::id()));
        let mut state = fixture_app(None);
        state.settings_path = Some(path.clone());
        state.omdb_base = Some(url);
        let app = router(state.clone(), &std::env::temp_dir());
        assert_eq!(get_json(app.clone(), "/api/ratings").await["configured"], false);

        let (status, json) = post_json(app.clone(), "/api/ratings/key", r#"{"key":"BAD"}"#).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(json["error"].as_str().unwrap().contains("Invalid API key") && !json.to_string().contains("BAD\""));
        assert!(state.omdb_key.read().unwrap().is_none());

        let (status, json) = post_json(app.clone(), "/api/ratings/key", r#"{"key":"GOOD"}"#).await;
        assert_eq!((status, json["configured"].clone()), (StatusCode::OK, true.into()));
        assert!(!json.to_string().contains("GOOD") && !get_json(app.clone(), "/api/ratings").await.to_string().contains("GOOD"));
        assert_eq!(crate::settings::Stored::load(&path).omdb_key, Some(Secret("GOOD".into())));
        assert_eq!(seen.join().unwrap().len(), 2);

        let (_, json) = post_json(app, "/api/ratings/forget", "").await;
        assert_eq!(json["configured"], false);
        assert!(crate::settings::Stored::load(&path).omdb_key.is_none());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_round_of_refreshing_asks_for_the_library_titles_and_fills_the_cache() {
        let (url, seen) = serve(2, vec![("i=tt1160419", "200 OK", "application/json", SHAWSHANK.as_bytes().to_vec()), ("i=tt0903747", "200 OK", "application/json", SHAWSHANK.as_bytes().to_vec())]);
        let mut state = fixture_app(None);
        state.library = Arc::new(RwLock::new(Library::from_items(vec![movie("a1", Some("tt1160419"), "t"), movie("a2", Some("tt0903747"), "t"), movie("a3", None, "t")])));
        // no key: nothing is asked
        assert_eq!(refresh_ratings(&state), 0);
        *state.omdb_key.write().unwrap() = Some(Secret("K".into()));
        state.omdb_base = Some(url);
        assert_eq!(refresh_ratings(&state), 2);
        assert_eq!(state.ratings.read().unwrap().get("tt1160419").unwrap().metacritic, Some(82));
        assert_eq!(seen.join().unwrap().len(), 2);
    }
}
