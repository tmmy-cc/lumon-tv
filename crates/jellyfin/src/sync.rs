use crate::{Client, Item, Result, UserData, UserDataUpdate};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

/// The local copy of the Jellyfin library, kept in step by [`Library::sync`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Library {
    items: HashMap<String, Item>,
    last_sync: Option<String>,
    /// The fields the items were fetched with; a library of an older version is fetched again whole.
    #[serde(default)]
    schema: u32,
}

/// Raised whenever the fields asked of Jellyfin change (the chapters, the provider ids), so that the items already in
/// the cache, which only a change on the server would refresh, are fetched again.
const SCHEMA: u32 = 4;

/// What one sync changed.
#[derive(Debug, PartialEq, Eq)]
pub struct Delta {
    pub upserted: usize,
    pub removed: Vec<String>,
}

impl Library {
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn get(&self, id: &str) -> Option<&Item> {
        self.items.get(id)
    }

    /// Sets what the user did with an item, as the server now has it: whether it is watched and where playback stopped.
    /// `progress` follows from the position and the runtime. Items that are not in the library are left alone.
    pub fn set_user_data(&mut self, id: &str, played: bool, resume_ms: Option<u64>) {
        if let Some(item) = self.items.get_mut(id) {
            item.played = played;
            item.resume_ms = resume_ms.filter(|ms| *ms > 0);
            item.progress = match (item.resume_ms, item.runtime_min) {
                (Some(ms), Some(min)) if min > 0 => Some((ms as f64 / (min as f64 * 60_000.0)).clamp(0.0, 1.0)),
                _ => None,
            };
            if played || item.resume_ms.is_some() {
                item.last_played = Some(crate::utc_now_iso8601());
            }
        }
    }

    /// Applies a `UserData` snapshot from Jellyfin (polling sync) to an existing library item.
    fn apply_user_data(&mut self, id: &str, user: &UserData) {
        if let Some(item) = self.items.get_mut(id) {
            item.played = user.played.unwrap_or(false);
            item.resume_ms = user.playback_position_ticks.filter(|t| *t > 0).map(|t| t as u64 / 10_000);
            item.progress = user
                .played_percentage
                .filter(|p| *p > 0.0 && *p < 100.0)
                .map(|p| p / 100.0)
                .or_else(|| match (item.resume_ms, item.runtime_min) {
                    (Some(ms), Some(min)) if min > 0 => Some((ms as f64 / (min as f64 * 60_000.0)).clamp(0.0, 1.0)),
                    _ => None,
                });
            item.unwatched = user.unplayed_item_count.filter(|n| *n > 0);
            item.last_played = user.last_played_date.clone();
        }
    }

    /// Applies a real-time `UserDataChanged` push update from the Jellyfin WebSocket.
    pub fn apply_user_data_update(&mut self, update: &UserDataUpdate) -> bool {
        let Some(item) = self.items.get_mut(&update.item_id) else {
            return false;
        };
        item.played = update.played;
        item.resume_ms = update.resume_ms.filter(|ms| *ms > 0);
        item.progress = match (item.resume_ms, item.runtime_min) {
            (Some(ms), Some(min)) if min > 0 => Some((ms as f64 / (min as f64 * 60_000.0)).clamp(0.0, 1.0)),
            _ => None,
        };
        if update.unwatched.is_some() || item.kind == "series" {
            item.unwatched = update.unwatched;
        }
        if update.last_played.is_some() {
            item.last_played = update.last_played.clone();
        }
        true
    }

    /// Every item of the library, in no particular order.
    pub fn iter(&self) -> impl Iterator<Item = &Item> {
        self.items.values()
    }

    pub fn from_items(items: Vec<Item>) -> Library {
        Library { items: items.into_iter().map(|i| (i.id.clone(), i)).collect(), last_sync: None, schema: SCHEMA }
    }

    /// Items of one kind (`"movie"` or `"series"`), most recently added first, at most `limit`.
    pub fn recent(&self, kind: &str, limit: usize) -> Vec<Item> {
        let mut items: Vec<&Item> = self.items.values().filter(|i| i.kind == kind).collect();
        items.sort_by(|a, b| b.added.cmp(&a.added).then_with(|| b.saved.cmp(&a.saved)).then_with(|| a.title.cmp(&b.title)));
        items.into_iter().take(limit).cloned().collect()
    }

    /// Fetches what changed since the last sync and drops what is gone from the server.
    pub fn sync(&mut self, client: &Client) -> Result<Delta> {
        if self.schema != SCHEMA {
            self.last_sync = None;
            self.schema = SCHEMA;
        }
        let sync_started = crate::utc_now_iso8601();
        let changed = client.items_since(self.last_sync.as_deref())?;
        let user_data = client.all_user_data()?;

        let removed: Vec<String> = self.items.keys().filter(|id| !user_data.contains_key(*id)).cloned().collect();
        for id in &removed {
            self.items.remove(id);
        }

        let newest = changed.iter().filter_map(|item| item.saved.clone()).max();
        let upserted = changed.len();
        for item in changed {
            self.items.insert(item.id.clone(), item);
        }
        // Reconcile watched flags, resume positions and last-played timestamps even for items
        // whose metadata DateLastSaved did not change (e.g. watched/resumed on another client).
        for (id, data) in &user_data {
            self.apply_user_data(id, data);
        }
        self.last_sync = newest.or(Some(sync_started));
        Ok(Delta { upserted, removed })
    }

    pub fn load(path: &Path) -> Library {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec(self)?)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    /// Answers `count` requests. The first route whose pattern occurs in the request line wins; each
    /// route holds a queue of bodies, one per matching request. Returns the base URL and the request lines.
    fn mock(count: usize, mut routes: Vec<(&'static str, Vec<String>)>) -> (String, thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = thread::spawn(move || {
            let mut seen = Vec::new();
            for _ in 0..count {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let mut n = stream.read(&mut buf).unwrap();
                // a request with a body is read whole, or the answer would reset the connection under the sender
                loop {
                    let text = String::from_utf8_lossy(&buf[..n]).to_string();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else { break };
                    let wanted = head.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok())).unwrap_or(0);
                    if body.len() >= wanted || n == buf.len() {
                        break;
                    }
                    n += stream.read(&mut buf[n..]).unwrap();
                }
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                let line = request.lines().next().unwrap_or("").to_string();
                let body = routes
                    .iter_mut()
                    .find(|route| line.contains(route.0) && !route.1.is_empty())
                    .map(|route| route.1.remove(0))
                    .unwrap_or_else(|| panic!("unexpected request: {line}"));
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                stream.write_all(response.as_bytes()).unwrap();
                seen.push(line);
            }
            seen
        });
        (base, handle)
    }

    fn api_item(id: &str, name: &str, saved: &str) -> String {
        format!(r#"{{"Id":"{id}","Type":"Movie","Name":"{name}","DateLastSaved":"{saved}"}}"#)
    }

    fn page(items: &[String]) -> String {
        format!(r#"{{"Items":[{}],"TotalRecordCount":{}}}"#, items.join(","), items.len())
    }

    #[test]
    fn first_sync_loads_everything_and_the_second_asks_only_for_changes() {
        let a = api_item("AAA", "Alpha", "2026-12-01T10:00:00.0000000Z");
        let b = api_item("BBB", "Beta", "2026-12-02T10:00:00.0000000Z");
        let c = api_item("CCC", "Gamma", "2026-12-03T10:00:00.0000000Z");
        let c2 = api_item("CCC", "Gamma Extended", "2026-12-05T10:00:00.0000000Z");
        let (base, server) = mock(
            4,
            vec![
                ("MinDateLastSaved", vec![page(&[c2])]),
                ("Limit=200", vec![page(&[a.clone(), b.clone(), c.clone()])]),
                ("Limit=1000", vec![page(&[a.clone(), b, c.clone()]), page(&[a, c])]),
            ],
        );

        let client = Client::new(&base, "token", "user");
        let mut library = Library::default();

        let first = library.sync(&client).unwrap();
        assert_eq!(first, Delta { upserted: 3, removed: vec![] });
        assert_eq!(library.len(), 3);

        let second = library.sync(&client).unwrap();
        assert_eq!(second, Delta { upserted: 1, removed: vec!["bbb".to_string()] });
        assert_eq!(library.len(), 2);
        assert_eq!(library.get("ccc").unwrap().title, "Gamma Extended");
        assert!(library.get("bbb").is_none());

        let seen = server.join().unwrap();
        assert!(!seen[0].contains("MinDateLastSaved"), "the first sync fetches everything: {}", seen[0]);
        assert!(seen[2].contains("MinDateLastSaved=2026-12-03"), "the second sync resumes at the newest change: {}", seen[2]);
    }

    #[test]
    fn recent_lists_the_newest_first() {
        let mut library = Library::default();
        for (id, saved) in [("a", "2026-12-01"), ("b", "2026-12-03"), ("c", "2026-12-02")] {
            let item: Item = serde_json::from_str::<crate::model::ApiItem>(&api_item(id, id, saved)).unwrap().into();
            library.items.insert(item.id.clone(), item);
        }
        let ids: Vec<String> = library.recent("movie", 2).into_iter().map(|i| i.id).collect();
        assert_eq!(ids, ["b", "c"]);
    }

    #[test]
    fn recently_added_goes_by_the_date_of_adding_not_of_the_last_change() {
        let mut library = Library::default();
        for (id, saved, added) in [("old", "2026-12-09", "2026-01-01"), ("new", "2026-12-01", "2026-12-08")] {
            let json = format!(r#"{{"Id":"{id}","Type":"Movie","Name":"{id}","DateLastSaved":"{saved}","DateCreated":"{added}"}}"#);
            let item: Item = serde_json::from_str::<crate::model::ApiItem>(&json).unwrap().into();
            library.items.insert(item.id.clone(), item);
        }
        let ids: Vec<String> = library.recent("movie", 2).into_iter().map(|i| i.id).collect();
        assert_eq!(ids, ["new", "old"]);
    }

    #[test]
    fn the_change_time_survives_a_save_and_load_so_that_the_art_cache_stays_valid() {
        let dir = std::env::temp_dir().join(format!("lumon-lib-saved-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("library.json");
        let mut library = Library::default();
        let item: Item = serde_json::from_str::<crate::model::ApiItem>(&api_item("a", "Alpha", "2026-12-01")).unwrap().into();
        library.items.insert(item.id.clone(), item);
        library.save(&path).unwrap();
        assert_eq!(Library::load(&path).get("a").unwrap().saved.as_deref(), Some("2026-12-01"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_cache_of_an_older_schema_is_fetched_whole_again() {
        let a = api_item("AAA", "Alpha", "2026-12-01T10:00:00.0000000Z");
        let (base, server) = mock(2, vec![("Limit=200", vec![page(&[a.clone()])]), ("Limit=1000", vec![page(&[a])])]);
        let mut library = Library::default();
        library.last_sync = Some("2026-12-05".to_string());
        library.schema = 1;
        library.sync(&Client::new(&base, "t", "u")).unwrap();
        let seen = server.join().unwrap();
        assert!(!seen[0].contains("MinDateLastSaved"), "an older schema asks for everything: {}", seen[0]);
        assert_eq!(library.schema, SCHEMA);
    }

    #[test]
    fn library_survives_a_save_and_load() {
        let dir = std::env::temp_dir().join(format!("lumon-lib-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("library.json");
        let mut library = Library::default();
        let item: Item = serde_json::from_str::<crate::model::ApiItem>(&api_item("a", "Alpha", "2026-12-01")).unwrap().into();
        library.items.insert(item.id.clone(), item);
        library.last_sync = Some("2026-12-01".to_string());
        library.save(&path).unwrap();
        let loaded = Library::load(&path);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded.last_sync.as_deref(), Some("2026-12-01"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn user_data_sets_the_watched_flag_the_resume_point_and_the_progress() {
        let mut movie = Item::from(serde_json::from_str::<crate::model::ApiItem>(r#"{"Id":"AAA","Type":"Movie","Name":"A","RunTimeTicks":72000000000}"#).unwrap());
        movie.played = false;
        let mut library = Library::from_items(vec![movie]);
        library.set_user_data("aaa", false, Some(1_800_000));
        let item = library.get("aaa").unwrap();
        assert_eq!((item.played, item.resume_ms, item.progress), (false, Some(1_800_000), Some(0.25)));
        library.set_user_data("aaa", true, None);
        let item = library.get("aaa").unwrap();
        assert_eq!((item.played, item.resume_ms, item.progress), (true, None, None));
        library.set_user_data("missing", true, None);
    }

    #[test]
    fn the_position_and_the_watched_flag_are_written_for_the_user() {
        let (base, server) = mock(3, vec![("POST /UserItems/abc/UserData", vec!["{}".into()]), ("POST /UserPlayedItems/abc", vec!["{}".into()]), ("DELETE /UserPlayedItems/abc", vec!["{}".into()])]);
        let client = Client::new(&base, "token", "user1");
        client.set_position("abc", Some(90_000)).unwrap();
        client.set_played("abc", true).unwrap();
        client.set_played("abc", false).unwrap();
        let seen = server.join().unwrap();
        assert!(seen[0].contains("userId=user1"), "{seen:?}");
        assert!(seen[1].contains("userId=user1") && seen[2].starts_with("DELETE"), "{seen:?}");
    }
}
