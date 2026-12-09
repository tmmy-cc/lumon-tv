//! Minimal Jellyfin client and incremental library sync.
//!
//! The server keeps a [`Library`] in step with Jellyfin: each [`Library::sync`] asks only for items
//! saved since the last run (`MinDateLastSaved`) and reconciles removals against the full id list,
//! so new titles appear without a Sync Queue plugin on the server.

mod model;
mod sync;

pub use model::{badges, Item, Kind, MediaStream};
pub use sync::{Delta, Library};

use model::ApiItem;
use serde::Deserialize;
use std::collections::HashSet;

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;

const FIELDS: &str = "Overview,Genres,MediaStreams,DateLastSaved";
const PAGE: usize = 200;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Page {
    items: Vec<ApiItem>,
    total_record_count: usize,
}

#[derive(Clone)]
pub struct Client {
    base: String,
    token: String,
    user_id: String,
    agent: ureq::Agent,
}

impl Client {
    pub fn new(base: &str, token: &str, user_id: &str) -> Self {
        Client {
            base: base.trim_end_matches('/').to_string(),
            token: token.to_string(),
            user_id: user_id.to_string(),
            agent: ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(30)).build(),
        }
    }

    fn get(&self, path: &str, query: &[(&str, &str)]) -> ureq::Request {
        let mut request = self
            .agent
            .get(&format!("{}{}", self.base, path))
            .set("X-Emby-Token", &self.token);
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

    /// Ids of every movie and series on the server.
    pub fn all_ids(&self) -> Result<HashSet<String>> {
        let mut ids = HashSet::new();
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
            ids.extend(page.items.into_iter().map(|item| item.id.to_lowercase()));
            start += count;
            if count == 0 || start >= page.total_record_count {
                return Ok(ids);
            }
        }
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

    /// URL of the original file; the server answers range requests, which the player uses to seek.
    pub fn stream_url(&self, id: &str) -> String {
        format!("{}/Videos/{}/stream?static=true&api_key={}", self.base, id, self.token)
    }

    pub fn image_url(&self, id: &str, kind: &str, max_width: u32) -> String {
        format!("{}/Items/{}/Images/{}?maxWidth={}", self.base, id, kind, max_width)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_url_points_at_the_original_file_with_the_token() {
        let client = Client::new("http://jf.example/", "tok", "user");
        assert_eq!(client.stream_url("abc"), "http://jf.example/Videos/abc/stream?static=true&api_key=tok");
    }
}
