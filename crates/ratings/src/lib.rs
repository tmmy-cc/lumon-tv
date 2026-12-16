//! Scores of films and series from IMDb, Rotten Tomatoes and Metacritic.
//!
//! The scores come from OMDb (<https://www.omdbapi.com>), which is asked by IMDb id and needs a free key.
//! [`Cache`] keeps the answers in a file so that a title is asked for once in a while, not on every start.
//! The key never appears in an error: the request URL carries it, so errors are scrubbed before they leave.
//!
//! OMDb has no Rotten Tomatoes or Metacritic scores of TV shows; [`mdblist`] has them. Its answers are kept apart and
//! fill only what OMDb lacks.

pub mod mdblist;

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;

/// How long an answer counts as fresh.
pub const MAX_AGE: Duration = Duration::from_secs(14 * 24 * 3600);

/// How long an answer of MDBList is kept: its rules allow caching for up to seven days.
pub const MDBLIST_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);

/// The scores of one title; a service without a score is `None`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ratings {
    /// IMDb, 0 to 10.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub imdb: Option<f32>,
    /// Rotten Tomatoes Tomatometer, 0 to 100.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rotten_tomatoes: Option<u32>,
    /// Metacritic Metascore, 0 to 100.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metacritic: Option<u32>,
    /// When the answer was fetched, seconds since 1970.
    #[serde(default, skip_serializing)]
    pub fetched: u64,
}

impl Ratings {
    pub fn is_empty(&self) -> bool {
        self.imdb.is_none() && self.rotten_tomatoes.is_none() && self.metacritic.is_none()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Answer {
    response: String,
    error: Option<String>,
    #[serde(rename = "imdbRating")]
    imdb_rating: Option<String>,
    metascore: Option<String>,
    ratings: Option<Vec<Source>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Source {
    source: String,
    value: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SeasonAnswer {
    response: String,
    error: Option<String>,
    episodes: Option<Vec<SeasonEpisode>>,
}

#[derive(Deserialize)]
struct SeasonEpisode {
    #[serde(rename = "imdbID")]
    imdb_id: Option<String>,
    #[serde(rename = "imdbRating")]
    imdb_rating: Option<String>,
}

pub(crate) fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// `"87%"` is 87, `"74/100"` is 74, `"N/A"` is nothing.
fn number(text: &str) -> Option<u32> {
    text.trim().trim_end_matches('%').split('/').next()?.trim().parse().ok()
}

fn parse(answer: Answer) -> Ratings {
    let mut out = Ratings { fetched: now(), ..Ratings::default() };
    out.imdb = answer.imdb_rating.as_deref().and_then(|r| r.trim().parse::<f32>().ok());
    out.metacritic = answer.metascore.as_deref().and_then(number);
    for source in answer.ratings.unwrap_or_default() {
        match source.source.as_str() {
            "Rotten Tomatoes" => out.rotten_tomatoes = number(&source.value),
            "Metacritic" if out.metacritic.is_none() => out.metacritic = number(&source.value),
            "Internet Movie Database" if out.imdb.is_none() => out.imdb = source.value.split('/').next().and_then(|v| v.trim().parse().ok()),
            _ => {}
        }
    }
    out
}

/// A client of OMDb.
pub struct Omdb {
    base: String,
    key: String,
    agent: ureq::Agent,
}

impl Omdb {
    pub fn new(key: &str) -> Omdb {
        Omdb::with_base("https://www.omdbapi.com", key)
    }

    pub fn with_base(base: &str, key: &str) -> Omdb {
        Omdb { base: base.trim_end_matches('/').to_string(), key: key.to_string(), agent: ureq::AgentBuilder::new().timeout(Duration::from_secs(15)).build() }
    }

    /// The scores of an IMDb id such as `tt1160419`. `None` when OMDb does not know the title; an error when the
    /// key is refused, the daily limit is reached or the service cannot be reached.
    pub fn fetch(&self, imdb_id: &str) -> Result<Option<Ratings>> {
        let response = self.agent.get(&format!("{}/", self.base)).query("i", imdb_id).query("apikey", &self.key).call().map_err(|e| self.scrub(&e.to_string()))?;
        let answer: Answer = response.into_json().map_err(|e| self.scrub(&e.to_string()))?;
        if answer.response != "True" {
            let reason = answer.error.unwrap_or_default();
            let reason_lower = reason.to_lowercase();
            return if reason_lower.contains("not found") || reason_lower.contains("incorrect imdb id") { Ok(None) } else { Err(self.scrub(&format!("OMDb: {reason}")).into()) };
        }
        Ok(Some(parse(answer)))
    }

    /// The IMDb scores of every episode in one season of a series, fetched in a single request (`?i=<series>&Season=<n>`).
    /// Returns an empty list when OMDb does not know the series or season.
    pub fn fetch_season(&self, series_imdb_id: &str, season: u32) -> Result<Vec<(String, Ratings)>> {
        let season_text = season.to_string();
        let response = self
            .agent
            .get(&format!("{}/", self.base))
            .query("i", series_imdb_id)
            .query("Season", &season_text)
            .query("apikey", &self.key)
            .call()
            .map_err(|e| self.scrub(&e.to_string()))?;
        let answer: SeasonAnswer = response.into_json().map_err(|e| self.scrub(&e.to_string()))?;
        if answer.response != "True" {
            let reason = answer.error.unwrap_or_default();
            let reason_lower = reason.to_lowercase();
            return if reason_lower.contains("not found") || reason_lower.contains("incorrect imdb id") {
                Ok(Vec::new())
            } else {
                Err(self.scrub(&format!("OMDb: {reason}")).into())
            };
        }
        let fetched = now();
        let mut out = Vec::new();
        for ep in answer.episodes.unwrap_or_default() {
            let Some(id) = ep.imdb_id.filter(|id| !id.is_empty() && id != "N/A") else { continue };
            let imdb = ep.imdb_rating.as_deref().and_then(|r| r.trim().parse::<f32>().ok());
            out.push((id, Ratings { imdb, fetched, ..Ratings::default() }));
        }
        Ok(out)
    }

    fn scrub(&self, text: &str) -> String {
        if self.key.is_empty() {
            text.to_string()
        } else {
            text.replace(&self.key, "<key>")
        }
    }
}

fn expired(fetched: u64) -> bool {
    now().saturating_sub(fetched) > MDBLIST_MAX_AGE.as_secs()
}

/// The answers kept in a file.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Cache {
    entries: HashMap<String, StoredRatings>,
    /// The answers of MDBList, by IMDb id; dropped after [`MDBLIST_MAX_AGE`].
    #[serde(default)]
    mdblist: HashMap<String, StoredRatings>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StoredRatings {
    imdb: Option<f32>,
    rotten_tomatoes: Option<u32>,
    metacritic: Option<u32>,
    fetched: u64,
}

impl From<&Ratings> for StoredRatings {
    fn from(r: &Ratings) -> StoredRatings {
        StoredRatings { imdb: r.imdb, rotten_tomatoes: r.rotten_tomatoes, metacritic: r.metacritic, fetched: r.fetched }
    }
}

impl From<&StoredRatings> for Ratings {
    fn from(r: &StoredRatings) -> Ratings {
        Ratings { imdb: r.imdb, rotten_tomatoes: r.rotten_tomatoes, metacritic: r.metacritic, fetched: r.fetched }
    }
}

impl Cache {
    pub fn load(path: &Path) -> Cache {
        std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&mut self, path: &Path) -> Result<()> {
        self.mdblist.retain(|_, r| !expired(r.fetched));
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec(self)?)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }

    /// The scores kept for an id: OMDb's however old, with MDBList's filling what OMDb lacks.
    pub fn get(&self, imdb_id: &str) -> Option<Ratings> {
        let omdb = self.entries.get(imdb_id).map(Ratings::from);
        let extra = self.mdblist.get(imdb_id).filter(|r| !expired(r.fetched)).map(Ratings::from);
        match (omdb, extra) {
            (Some(o), Some(m)) => Some(Ratings { imdb: o.imdb.or(m.imdb), rotten_tomatoes: o.rotten_tomatoes.or(m.rotten_tomatoes), metacritic: o.metacritic.or(m.metacritic), fetched: o.fetched }),
            (o, m) => o.or(m),
        }
    }

    /// Keeps an answer of MDBList (an empty one too, so an unknown title is not asked again within the week).
    pub fn put_mdblist(&mut self, imdb_id: &str, ratings: &Ratings) {
        self.mdblist.insert(imdb_id.to_string(), ratings.into());
    }

    /// Whether MDBList should be asked for an id: it has no answer of the last week, and OMDb's answer lacks Rotten
    /// Tomatoes or Metacritic.
    pub fn wants_mdblist(&self, imdb_id: &str) -> bool {
        if self.mdblist.get(imdb_id).is_some_and(|r| !expired(r.fetched)) {
            return false;
        }
        self.entries.get(imdb_id).is_none_or(|r| r.rotten_tomatoes.is_none() || r.metacritic.is_none())
    }

    pub fn put(&mut self, imdb_id: &str, ratings: &Ratings) {
        self.entries.insert(imdb_id.to_string(), ratings.into());
    }

    /// Whether the id has no answer or only one older than [`MAX_AGE`].
    pub fn is_stale(&self, imdb_id: &str) -> bool {
        match self.entries.get(imdb_id) {
            Some(r) => now().saturating_sub(r.fetched) > MAX_AGE.as_secs(),
            None => true,
        }
    }

    /// Asks `omdb` for the ids that have no fresh answer, at most `limit` of them (the free key allows 1000 a day).
    /// Stops at the first error and returns it with what was fetched until then.
    pub fn refresh(&mut self, omdb: &Omdb, ids: &[String], limit: usize) -> (usize, Option<Error>) {
        let mut fetched = 0;
        let wanted: Vec<&String> = ids.iter().filter(|id| self.is_stale(id)).take(limit).collect();
        for id in wanted {
            match omdb.fetch(id) {
                // an unknown title is kept as an empty answer so it is not asked again every start
                Ok(found) => {
                    self.put(id, &found.unwrap_or(Ratings { fetched: now(), ..Ratings::default() }));
                    fetched += 1;
                }
                Err(error) => return (fetched, Some(error)),
            }
        }
        (fetched, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// Answers each request with the next body; returns the base URL and the request lines.
    fn mock(bodies: Vec<&'static str>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut lines = Vec::new();
            for body in bodies {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap();
                lines.push(String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or("").to_string());
                let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
                stream.write_all(response.as_bytes()).unwrap();
            }
            lines
        });
        (url, handle)
    }

    const DUNE: &str = r#"{"Title":"Dune","imdbRating":"8.0","Metascore":"74","Ratings":[
        {"Source":"Internet Movie Database","Value":"8.0/10"},{"Source":"Rotten Tomatoes","Value":"83%"},{"Source":"Metacritic","Value":"74/100"}],
        "imdbID":"tt1160419","Response":"True"}"#;

    #[test]
    fn the_three_scores_are_read_from_the_answer() {
        let (url, lines) = mock(vec![DUNE]);
        let ratings = Omdb::with_base(&url, "secret").fetch("tt1160419").unwrap().unwrap();
        assert_eq!((ratings.imdb, ratings.rotten_tomatoes, ratings.metacritic), (Some(8.0), Some(83), Some(74)));
        let line = lines.join().unwrap().remove(0);
        assert!(line.starts_with("GET /?i=tt1160419&apikey=secret"), "{line}");
    }

    #[test]
    fn a_service_without_a_score_is_none() {
        let (url, _) = mock(vec![r#"{"imdbRating":"N/A","Metascore":"N/A","Ratings":[{"Source":"Rotten Tomatoes","Value":"N/A"}],"Response":"True"}"#]);
        let ratings = Omdb::with_base(&url, "k").fetch("tt1").unwrap().unwrap();
        assert!(ratings.is_empty());
    }

    #[test]
    fn an_unknown_title_is_none_and_a_refused_key_is_an_error_without_the_key() {
        let (url, _) = mock(vec![r#"{"Response":"False","Error":"Incorrect IMDb ID."}"#, r#"{"Response":"False","Error":"Invalid API key!"}"#]);
        let omdb = Omdb::with_base(&url, "hunter2");
        assert!(omdb.fetch("tt0").is_ok_and(|r| r.is_none()), "incorrect id counts as unknown");
        let error = omdb.fetch("tt1").unwrap_err().to_string();
        assert!(error.contains("Invalid API key"), "{error}");
        assert!(!error.contains("hunter2"));
    }

    #[test]
    fn a_connection_error_does_not_show_the_key() {
        let error = Omdb::with_base("http://127.0.0.1:9", "hunter2").fetch("tt1").unwrap_err().to_string();
        assert!(!error.contains("hunter2"), "{error}");
    }

    #[test]
    fn the_cache_asks_for_ids_without_a_fresh_answer_only_and_survives_a_restart() {
        let (url, lines) = mock(vec![DUNE, r#"{"Response":"False","Error":"Incorrect IMDb ID."}"#]);
        let omdb = Omdb::with_base(&url, "k");
        let mut cache = Cache::default();
        cache.put("tt-old", &Ratings { imdb: Some(5.0), fetched: now(), ..Ratings::default() });
        let ids: Vec<String> = ["tt-old", "tt1160419", "tt-unknown"].iter().map(|s| s.to_string()).collect();
        let (fetched, error) = cache.refresh(&omdb, &ids, 10);
        assert_eq!((fetched, error.is_none()), (2, true));
        assert_eq!(lines.join().unwrap().len(), 2, "the fresh one was not asked for");
        assert_eq!(cache.get("tt1160419").unwrap().rotten_tomatoes, Some(83));
        assert!(cache.get("tt-unknown").unwrap().is_empty());
        assert!(!cache.is_stale("tt-unknown"), "an unknown title is not asked again at once");

        let dir = std::env::temp_dir().join(format!("lumon-ratings-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ratings.json");
        cache.save(&path).unwrap();
        let loaded = Cache::load(&path);
        assert_eq!(loaded.get("tt1160419").unwrap().metacritic, Some(74));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_limit_and_the_first_error_stop_a_refresh() {
        let (url, _) = mock(vec![DUNE, r#"{"Response":"False","Error":"Request limit reached!"}"#]);
        let omdb = Omdb::with_base(&url, "k");
        let mut cache = Cache::default();
        let ids: Vec<String> = (0..5).map(|i| format!("tt{i}")).collect();
        let (fetched, error) = cache.refresh(&omdb, &ids, 3);
        assert_eq!(fetched, 1);
        assert!(error.unwrap().to_string().contains("limit"));
    }

    #[test]
    fn a_season_request_reads_every_episodes_imdb_score() {
        let season_body = r#"{"Title":"Only Murders","Season":"1","Episodes":[
            {"Title":"True Crime","Episode":"1","imdbRating":"8.1","imdbID":"tt12887818"},
            {"Title":"Who Is Tim Kono?","Episode":"2","imdbRating":"N/A","imdbID":"tt12887820"}
        ],"Response":"True"}"#;
        let (url, lines) = mock(vec![season_body]);
        let eps = Omdb::with_base(&url, "secret").fetch_season("tt11691774", 1).unwrap();
        assert_eq!(eps.len(), 2);
        assert_eq!((eps[0].0.as_str(), eps[0].1.imdb), ("tt12887818", Some(8.1)));
        assert_eq!((eps[1].0.as_str(), eps[1].1.imdb), ("tt12887820", None));
        let line = lines.join().unwrap().remove(0);
        assert!(line.starts_with("GET /?i=tt11691774&Season=1&apikey=secret"), "{line}");
    }

    #[test]
    fn mdblist_fills_what_omdb_lacks_and_is_forgotten_after_a_week() {
        let mut cache = Cache::default();
        let omdb = Ratings { imdb: Some(8.6), fetched: now(), ..Ratings::default() };
        cache.put("tt1", &omdb);
        assert!(cache.wants_mdblist("tt1"), "OMDb has no Rotten Tomatoes score for a show");
        cache.put_mdblist("tt1", &Ratings { imdb: Some(8.7), rotten_tomatoes: Some(96), metacritic: Some(83), fetched: now() });
        assert!(!cache.wants_mdblist("tt1"));
        let both = cache.get("tt1").unwrap();
        assert_eq!((both.imdb, both.rotten_tomatoes, both.metacritic), (Some(8.6), Some(96), Some(83)), "OMDb's own score stays first");
        // a newer OMDb answer does not lose MDBList's
        cache.put("tt1", &omdb);
        assert_eq!(cache.get("tt1").unwrap().rotten_tomatoes, Some(96));
        // a movie with every score from OMDb is not asked for
        cache.put("tt2", &Ratings { imdb: Some(7.0), rotten_tomatoes: Some(80), metacritic: Some(70), fetched: now() });
        assert!(!cache.wants_mdblist("tt2"));
        // older than a week: not shown, asked again, and not written to the file
        cache.put_mdblist("tt1", &Ratings { rotten_tomatoes: Some(96), fetched: now() - MDBLIST_MAX_AGE.as_secs() - 1, ..Ratings::default() });
        assert_eq!(cache.get("tt1").unwrap().rotten_tomatoes, None);
        assert!(cache.wants_mdblist("tt1"));
        let path = std::env::temp_dir().join(format!("lumon-ratings-{}.json", std::process::id()));
        cache.save(&path).unwrap();
        assert!(!std::fs::read_to_string(&path).unwrap().contains("\"mdblist\":{\"tt1\""));
        let _ = std::fs::remove_file(path);
    }
}
