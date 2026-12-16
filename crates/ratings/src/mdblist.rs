//! Scores from MDBList (<https://mdblist.com>), which has the Rotten Tomatoes and Metacritic scores of TV shows that
//! OMDb lacks. The box signs in as a registered app with the OAuth device-code flow: it shows a code, the user approves
//! the app on their phone, and the box keeps the access and refresh tokens. No API key is built in; every request
//! counts against the user's own account.

use crate::{now, Ratings, Result};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// The tokens of a signed-in account. The access token lasts 30 days; the refresh token gets a new one.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
    /// When the access token ends, seconds since 1970.
    pub expires_at: u64,
}

impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Tokens {{ <hidden>, expires_at: {} }}", self.expires_at)
    }
}

impl Tokens {
    /// Renewed a day before it ends, so that a box that was off for a while still gets in.
    pub fn needs_refresh(&self) -> bool {
        self.expires_at <= now() + 24 * 3600
    }
}

/// A sign-in that waits for the user: what the TV shows, and the device code the box asks with.
#[derive(Clone, Deserialize)]
pub struct DeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    #[serde(default)]
    pub verification_uri_complete: Option<String>,
    #[serde(default = "default_expiry")]
    pub expires_in: u64,
    #[serde(default = "default_interval")]
    pub interval: u64,
}

fn default_expiry() -> u64 {
    1800
}

fn default_interval() -> u64 {
    5
}

impl std::fmt::Debug for DeviceCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DeviceCode {{ user_code: {}, verification_uri: {} }}", self.user_code, self.verification_uri)
    }
}

/// The answer to one poll of a waiting sign-in.
#[derive(Debug)]
pub enum Poll {
    /// The user has not approved yet.
    Pending,
    /// Asked too often: wait five seconds longer between polls.
    SlowDown,
    Done(Tokens),
    /// The code ran out or the user refused.
    Ended(String),
}

/// A request with an access token that MDBList refused: the token has to be renewed.
#[derive(Debug)]
pub struct Unauthorized;

impl std::fmt::Display for Unauthorized {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MDBList refused the sign-in")
    }
}

impl std::error::Error for Unauthorized {}

#[derive(Deserialize)]
struct TokenAnswer {
    access_token: Option<String>,
    refresh_token: Option<String>,
    expires_in: Option<u64>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct MediaAnswer {
    ratings: Option<Vec<MediaRating>>,
}

#[derive(Deserialize)]
struct MediaRating {
    source: String,
    value: Option<f64>,
}

/// A client of MDBList for one registered app.
pub struct Mdblist {
    base: String,
    client_id: String,
    agent: ureq::Agent,
}

impl Mdblist {
    pub fn new(client_id: &str) -> Mdblist {
        Mdblist::with_base("https://api.mdblist.com", client_id)
    }

    pub fn with_base(base: &str, client_id: &str) -> Mdblist {
        Mdblist { base: base.trim_end_matches('/').to_string(), client_id: client_id.to_string(), agent: ureq::AgentBuilder::new().timeout(Duration::from_secs(15)).build() }
    }

    /// Starts a sign-in: the code and the address the TV shows. Only reading is asked for.
    pub fn start(&self) -> Result<DeviceCode> {
        let response = self.agent.post(&format!("{}/oauth/device-authorization/", self.base)).send_form(&[("client_id", &self.client_id), ("scope", "read")]);
        Ok(answer(response)?.into_json()?)
    }

    /// Asks once whether the user approved the sign-in.
    pub fn poll(&self, device_code: &str) -> Result<Poll> {
        let response = self
            .agent
            .post(&format!("{}/oauth/token/", self.base))
            .send_form(&[("grant_type", "urn:ietf:params:oauth:grant-type:device_code"), ("device_code", device_code), ("client_id", &self.client_id)]);
        let token: TokenAnswer = match response {
            Ok(r) => r.into_json()?,
            // the waiting states come as 400 with an error code, as RFC 8628 says
            Err(ureq::Error::Status(_, r)) => r.into_json()?,
            Err(e) => return Err(e.into()),
        };
        Ok(match token.error.as_deref() {
            None => Poll::Done(tokens(token)?),
            Some("authorization_pending") => Poll::Pending,
            Some("slow_down") => Poll::SlowDown,
            Some("expired_token") => Poll::Ended("the code ran out".into()),
            Some("access_denied") => Poll::Ended("the sign-in was refused".into()),
            Some(other) => Poll::Ended(format!("MDBList: {other}")),
        })
    }

    /// New tokens for a refresh token; an error means the user has to sign in again.
    pub fn refresh(&self, refresh_token: &str) -> Result<Tokens> {
        let response = self
            .agent
            .post(&format!("{}/oauth/token/", self.base))
            .send_form(&[("grant_type", "refresh_token"), ("refresh_token", refresh_token), ("client_id", &self.client_id)]);
        let token: TokenAnswer = match response {
            Ok(r) => r.into_json()?,
            Err(ureq::Error::Status(_, r)) => r.into_json()?,
            Err(e) => return Err(e.into()),
        };
        if let Some(error) = token.error {
            return Err(format!("MDBList: {error}").into());
        }
        let mut fresh = tokens(token)?;
        // a server that keeps the refresh token does not send it again
        if fresh.refresh_token.is_empty() {
            fresh.refresh_token = refresh_token.to_string();
        }
        Ok(fresh)
    }

    /// Ends the sign-in on MDBList's side; the box forgets the tokens either way.
    pub fn revoke(&self, access_token: &str) {
        let _ = self.agent.post(&format!("{}/oauth/revoke_token/", self.base)).send_form(&[("token", access_token), ("client_id", &self.client_id)]);
    }

    /// The scores of a movie or a show by IMDb id. `None` when MDBList does not know it; [`Unauthorized`] when the
    /// token is refused.
    pub fn fetch(&self, access_token: &str, show: bool, imdb_id: &str) -> Result<Option<Ratings>> {
        let kind = if show { "show" } else { "movie" };
        let response = self.agent.get(&format!("{}/imdb/{kind}/{imdb_id}", self.base)).set("Authorization", &format!("Bearer {access_token}")).call();
        let media: MediaAnswer = match response {
            Ok(r) => r.into_json()?,
            Err(ureq::Error::Status(404, _)) => return Ok(None),
            Err(ureq::Error::Status(401 | 403, _)) => return Err(Unauthorized.into()),
            Err(e) => return Err(e.into()),
        };
        let Some(list) = media.ratings else { return Ok(None) };
        let mut out = Ratings { fetched: now(), ..Ratings::default() };
        for rating in list {
            let Some(value) = rating.value.filter(|v| *v > 0.0) else { continue };
            match rating.source.as_str() {
                "imdb" => out.imdb = Some(value as f32),
                "tomatoes" => out.rotten_tomatoes = Some(value.round() as u32),
                "metacritic" => out.metacritic = Some(value.round() as u32),
                _ => {}
            }
        }
        Ok(Some(out))
    }
}

fn answer(response: std::result::Result<ureq::Response, ureq::Error>) -> Result<ureq::Response> {
    match response {
        Ok(r) => Ok(r),
        Err(ureq::Error::Status(code, r)) => {
            let body: serde_json::Value = r.into_json().unwrap_or_default();
            let reason = body.get("error_description").or_else(|| body.get("error")).and_then(|v| v.as_str()).unwrap_or("").to_string();
            Err(format!("MDBList answered {code} {reason}").trim().to_string().into())
        }
        Err(e) => Err(e.into()),
    }
}

fn tokens(answer: TokenAnswer) -> Result<Tokens> {
    let access_token = answer.access_token.filter(|t| !t.is_empty()).ok_or("MDBList sent no access token")?;
    Ok(Tokens { access_token, refresh_token: answer.refresh_token.unwrap_or_default(), expires_at: now() + answer.expires_in.unwrap_or(30 * 24 * 3600) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// Answers each request with the next status and body; returns the base URL and the requests (line and body).
    fn mock(answers: Vec<(&'static str, &'static str)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for (status, body) in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap();
                let text = String::from_utf8_lossy(&buf[..n]).to_string();
                let line = text.lines().next().unwrap_or("").to_string();
                let auth = text.lines().find(|l| l.to_lowercase().starts_with("authorization:")).unwrap_or("").to_string();
                let form = text.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
                seen.push(format!("{line} | {auth} | {form}"));
                let response = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                stream.write_all(response.as_bytes()).unwrap();
            }
            seen
        });
        (url, handle)
    }

    #[test]
    fn a_sign_in_starts_waits_and_ends_with_tokens() {
        let (url, seen) = mock(vec![
            ("200 OK", r#"{"verification_uri":"https://mdblist.com/oauth/device/","expires_in":1800,"user_code":"8O2JSJ0N","device_code":"dev","interval":5,"verification_uri_complete":"https://mdblist.com/oauth/device/?user_code=8O2JSJ0N"}"#),
            ("400 Bad Request", r#"{"error":"authorization_pending"}"#),
            ("400 Bad Request", r#"{"error":"slow_down"}"#),
            ("200 OK", r#"{"access_token":"acc","token_type":"Bearer","expires_in":2592000,"refresh_token":"ref","scope":"read"}"#),
        ]);
        let client = Mdblist::with_base(&url, "app");
        let code = client.start().unwrap();
        assert_eq!(code.user_code, "8O2JSJ0N");
        assert_eq!(code.verification_uri_complete.as_deref(), Some("https://mdblist.com/oauth/device/?user_code=8O2JSJ0N"));
        assert!(matches!(client.poll(&code.device_code).unwrap(), Poll::Pending));
        assert!(matches!(client.poll(&code.device_code).unwrap(), Poll::SlowDown));
        let Poll::Done(tokens) = client.poll(&code.device_code).unwrap() else { panic!("no tokens") };
        assert_eq!((tokens.access_token.as_str(), tokens.refresh_token.as_str()), ("acc", "ref"));
        assert!(!tokens.needs_refresh());
        assert!(!format!("{tokens:?}").contains("acc"), "tokens never show in a log");
        let seen = seen.join().unwrap();
        assert!(seen[0].starts_with("POST /oauth/device-authorization/ ") && seen[0].contains("client_id=app") && seen[0].contains("scope=read"), "{}", seen[0]);
        assert!(seen[1].contains("device_code=dev") && seen[1].contains("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code"), "{}", seen[1]);
    }

    #[test]
    fn a_refused_or_expired_code_ends_the_sign_in() {
        let (url, _) = mock(vec![("400 Bad Request", r#"{"error":"access_denied"}"#), ("400 Bad Request", r#"{"error":"expired_token"}"#)]);
        let client = Mdblist::with_base(&url, "app");
        assert!(matches!(client.poll("d").unwrap(), Poll::Ended(_)));
        assert!(matches!(client.poll("d").unwrap(), Poll::Ended(_)));
    }

    #[test]
    fn the_scores_of_a_show_come_with_the_access_token() {
        let (url, seen) = mock(vec![
            ("200 OK", r#"{"title":"Severance","type":"show","ratings":[{"source":"imdb","value":8.7,"score":87,"votes":300000},{"source":"metacritic","value":83,"score":83},{"source":"tomatoes","value":96,"score":96},{"source":"tomatoesaudience","value":89},{"source":"letterboxd","value":null}]}"#),
            ("404 Not Found", r#"{"error":"not found"}"#),
            ("401 Unauthorized", r#"{"error":"invalid token"}"#),
        ]);
        let client = Mdblist::with_base(&url, "app");
        let found = client.fetch("acc", true, "tt11280740").unwrap().unwrap();
        assert_eq!((found.imdb, found.rotten_tomatoes, found.metacritic), (Some(8.7), Some(96), Some(83)));
        assert!(client.fetch("acc", false, "tt0000000").unwrap().is_none());
        assert!(client.fetch("old", true, "tt11280740").unwrap_err().is::<Unauthorized>());
        let seen = seen.join().unwrap();
        assert!(seen[0].starts_with("GET /imdb/show/tt11280740 ") && seen[0].contains("Bearer acc"), "{}", seen[0]);
        assert!(seen[1].starts_with("GET /imdb/movie/"));
    }

    #[test]
    fn a_refresh_keeps_the_old_refresh_token_when_none_comes_back() {
        let (url, _) = mock(vec![("200 OK", r#"{"access_token":"new","expires_in":2592000}"#), ("400 Bad Request", r#"{"error":"invalid_grant"}"#)]);
        let client = Mdblist::with_base(&url, "app");
        let tokens = client.refresh("ref").unwrap();
        assert_eq!((tokens.access_token.as_str(), tokens.refresh_token.as_str()), ("new", "ref"));
        assert!(client.refresh("ref").is_err());
    }
}
