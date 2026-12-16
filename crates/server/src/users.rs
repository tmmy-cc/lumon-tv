//! The user switch: an administrator's sign-in (or an API key) lets the box act as any user of the Jellyfin server, with
//! that user's library, watched flags and resume points. No password of the other user is asked for, as on a shared TV.
//!
//! `GET /api/users` lists the users the box can act as and the one it acts as; `POST /api/users/switch` changes it and
//! answers once the library of the new user is synced; `GET /api/users/:id/avatar` is a user's picture.

use crate::App;
use axum::{
    extract::{Path, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use jellyfin::{plain_id, Library};
use serde::Deserialize;
use serde_json::{json, Value};

fn unavailable() -> Value {
    json!({ "available": false, "current": null, "users": [] })
}

/// The users and the one the box acts as. `available` when the account may list them and there is more than one.
pub async fn list(State(app): State<App>) -> Json<Value> {
    let Some(client) = app.client.read().unwrap().clone() else { return Json(unavailable()) };
    let current = plain_id(client.user_id());
    match tokio::task::spawn_blocking(move || client.users()).await {
        Ok(Ok(users)) => {
            let users: Vec<Value> = users.iter().map(|u| json!({ "id": plain_id(&u.id), "name": u.name, "image": u.image })).collect();
            Json(json!({ "available": users.len() > 1, "current": current, "users": users }))
        }
        // a user that is no administrator may not list the others
        Ok(Err(error)) => {
            eprintln!("users: {error}");
            Json(unavailable())
        }
        Err(_) => Json(unavailable()),
    }
}

#[derive(Deserialize)]
pub struct Switch {
    pub id: String,
}

/// Acts as another user: syncs that user's library first, so that the screens show it at once, then takes it over.
/// Choosing the user the box acts as already changes nothing.
pub async fn switch(State(app): State<App>, Json(body): Json<Switch>) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let fail = |status: StatusCode, message: &str| (status, Json(json!({ "error": message })));
    let client = app.client.read().unwrap().clone().ok_or_else(|| fail(StatusCode::CONFLICT, "not signed in to Jellyfin"))?;
    let credentials = app.credentials.read().unwrap().clone().ok_or_else(|| fail(StatusCode::CONFLICT, "not signed in to Jellyfin"))?;
    let wanted = plain_id(&body.id);
    if wanted == plain_id(client.user_id()) {
        return Ok(list(State(app)).await);
    }
    let token_user = credentials.token_user.clone().unwrap_or_else(|| credentials.user_id.clone());
    let switched = tokio::task::spawn_blocking(move || -> Result<_, String> {
        let user = client.users().map_err(|e| e.to_string())?.into_iter().find(|u| plain_id(&u.id) == wanted).ok_or("no such user")?;
        let acting = client.for_user(&user.id, &token_user);
        let mut library = Library::from_items(Vec::new());
        library.sync(&acting).map_err(|e| e.to_string())?;
        Ok((user, acting, library, token_user))
    })
    .await
    .map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "internal error"))?
    .map_err(|e| fail(if e == "no such user" { StatusCode::NOT_FOUND } else { StatusCode::BAD_GATEWAY }, &e))?;
    let (user, acting, library, token_user) = switched;
    *app.library.write().unwrap() = library;
    *app.client.write().unwrap() = Some(acting);
    *app.credentials.write().unwrap() = Some(crate::settings::Credentials { user_id: user.id, user_name: user.name, token_user: Some(token_user), ..credentials });
    app.persist().map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "the settings file could not be written"))?;
    // the sync loop keeps the new library current and writes it to the cache
    app.resync.notify_one();
    Ok(list(State(app)).await)
}

/// The picture of a user, for the round avatar of the user switch.
pub async fn avatar(State(app): State<App>, Path(id): Path<String>) -> Response {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Some(client) = app.client.read().unwrap().clone() else { return StatusCode::NOT_FOUND.into_response() };
    match tokio::task::spawn_blocking(move || client.user_image(&id, 400)).await {
        Ok(Ok(Some((bytes, kind)))) => ([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "max-age=300".to_string())], bytes).into_response(),
        Ok(Ok(None)) => StatusCode::NOT_FOUND.into_response(),
        _ => StatusCode::BAD_GATEWAY.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::{fixture_app, get_json, post_json};
    use axum::http::StatusCode;
    use std::io::{Read, Write};
    use std::sync::{Arc, RwLock};

    /// A Jellyfin that answers by the path of the request; returns the base URL and the request lines.
    fn jellyfin(routes: Vec<(&'static str, &'static str)>, count: usize) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for _ in 0..count {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap();
                let line = String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or("").to_string();
                let body = routes.iter().find(|r| line.contains(r.0)).map(|r| r.1).unwrap_or("{}");
                let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
                seen.push(line);
            }
            seen
        });
        (url, handle)
    }

    const USERS: &str = r#"[{"Id":"a1","Name":"Thomas","PrimaryImageTag":"t","Policy":{"IsAdministrator":true}},{"Id":"b2","Name":"Kids"}]"#;

    fn signed_in(url: &str) -> crate::App {
        let mut app = fixture_app(None);
        let credentials = crate::settings::Credentials { url: url.into(), token: "tok".into(), user_id: "a1".into(), user_name: "Thomas".into(), token_user: Some("a1".into()) };
        app.client = Arc::new(RwLock::new(Some(credentials.client())));
        app.credentials = Arc::new(RwLock::new(Some(credentials)));
        app
    }

    #[tokio::test]
    async fn the_users_are_listed_with_the_one_the_box_acts_as() {
        let (url, _) = jellyfin(vec![("/Users", USERS)], 1);
        let json = get_json(crate::router(signed_in(&url), &std::env::temp_dir()), "/api/users").await;
        assert_eq!(json["available"], true);
        assert_eq!(json["current"], "a1");
        assert_eq!(json["users"][1], serde_json::json!({ "id": "b2", "name": "Kids", "image": false }));
    }

    #[tokio::test]
    async fn without_jellyfin_or_as_a_plain_user_there_is_no_switch() {
        let json = get_json(crate::router(fixture_app(None), &std::env::temp_dir()), "/api/users").await;
        assert_eq!(json["available"], false);
    }

    #[tokio::test]
    async fn switching_syncs_the_library_of_the_new_user_and_keeps_who_the_token_belongs_to() {
        let items = r#"{"Items":[{"Id":"M1","Type":"Movie","Name":"Kids Film","UserData":{"Played":true}}],"TotalRecordCount":1}"#;
        let (url, seen) = jellyfin(vec![("/Users ", USERS), ("/Items", items)], 4);
        let app = signed_in(&url);
        let router = crate::router(app.clone(), &std::env::temp_dir());
        let (status, json) = post_json(router, "/api/users/switch", r#"{"id":"B2"}"#).await;
        assert_eq!(status, StatusCode::OK, "{json}");
        assert_eq!(json["current"], "b2");
        assert_eq!(app.client.read().unwrap().as_ref().unwrap().user_id(), "b2");
        let credentials = app.credentials.read().unwrap().clone().unwrap();
        assert_eq!((credentials.user_name.as_str(), credentials.token_user.as_deref()), ("Kids", Some("a1")));
        let library = app.library.read().unwrap();
        assert!(library.get("m1").is_some_and(|m| m.played), "the library is the new user's");
        let seen = seen.join().unwrap();
        assert!(seen.iter().any(|l| l.starts_with("GET /Items?UserId=b2")), "{seen:?}");
    }

    #[tokio::test]
    async fn an_unknown_user_is_not_found() {
        let (url, _) = jellyfin(vec![("/Users", USERS)], 1);
        let (status, _) = post_json(crate::router(signed_in(&url), &std::env::temp_dir()), "/api/users/switch", r#"{"id":"zz"}"#).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
}
