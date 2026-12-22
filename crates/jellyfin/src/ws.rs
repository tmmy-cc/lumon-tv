//! Minimal RFC 6455 WebSocket client for Jellyfin push notifications (`UserDataChanged`, `LibraryChanged`).
//!
//! Connects to `/socket?deviceId=<device_id>` (the token in the `Authorization` header) over `ws://` or `wss://` using the
//! workspace's existing `rustls` + `webpki-roots` stack so remote watched/resume/library changes
//! from other Jellyfin clients reach the box immediately without waiting for the next polling round.

use crate::{Error, Result};
use serde::Deserialize;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// One item's user-data change pushed by Jellyfin's `UserDataChanged` event.
#[derive(Debug, Clone, PartialEq)]
pub struct UserDataUpdate {
    /// The user whose data changed (Jellyfin's id without dashes, lowercase).
    pub user_id: String,
    pub item_id: String,
    pub played: bool,
    pub resume_ms: Option<u64>,
    pub unwatched: Option<u32>,
    pub last_played: Option<String>,
}

/// Events delivered by Jellyfin over the WebSocket.
#[derive(Debug, Clone, PartialEq)]
pub enum WsEvent {
    /// One or more items had their watched flag, resume position, or last-played timestamp updated.
    UserDataChanged(Vec<UserDataUpdate>),
    /// Items were added, updated, or removed on the server.
    LibraryChanged,
    /// Server keep-alive or ignored control message.
    KeepAlive,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Envelope {
    message_type: String,
    #[serde(default)]
    data: serde_json::Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct UserDataChangedPayload {
    #[serde(default)]
    user_id: String,
    #[serde(default)]
    user_data_list: Vec<WsUserData>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct WsUserData {
    item_id: String,
    #[serde(default)]
    played: bool,
    #[serde(default)]
    playback_position_ticks: i64,
    unplayed_item_count: Option<u32>,
    last_played_date: Option<String>,
}

enum Stream {
    Plain(TcpStream),
    Tls(rustls::StreamOwned<rustls::ClientConnection, TcpStream>),
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Stream::Plain(s) => s.read(buf),
            Stream::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Stream::Plain(s) => s.write(buf),
            Stream::Tls(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Stream::Plain(s) => s.flush(),
            Stream::Tls(s) => s.flush(),
        }
    }
}

/// Active Jellyfin WebSocket connection.
pub struct WsClient {
    stream: Stream,
    keepalive_every: Duration,
    last_keepalive: Instant,
    mask_seed: u32,
}

impl WsClient {
    /// Connects to Jellyfin's `/socket` endpoint and completes the WebSocket upgrade handshake.
    pub fn connect(base_url: &str, token: &str, device_id: &str) -> Result<Self> {
        let (tls, host, port, base_path) = parse_base_url(base_url)?;
        let addr = format!("{host}:{port}");
        let tcp = TcpStream::connect(&addr)?;
        tcp.set_read_timeout(Some(Duration::from_secs(5)))?;
        tcp.set_write_timeout(Some(Duration::from_secs(10)))?;

        let mut stream = if tls {
            let mut roots = rustls::RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let config = rustls::ClientConfig::builder()
                .with_root_certificates(roots)
                .with_no_client_auth();
            let server_name = rustls_pki_types::ServerName::try_from(host.clone())
                .map_err(|_| -> Error { format!("invalid TLS host: {host}").into() })?;
            let conn = rustls::ClientConnection::new(Arc::new(config), server_name)?;
            Stream::Tls(rustls::StreamOwned::new(conn, tcp))
        } else {
            Stream::Plain(tcp)
        };

        let host_header = if (tls && port == 443) || (!tls && port == 80) {
            host.clone()
        } else {
            format!("{host}:{port}")
        };
        let path = format!("{base_path}/socket?deviceId={device_id}");
        let authorization = crate::token_header(token);
        // Fixed RFC 6455 base64 key (16 bytes -> 24 base64 chars); server echoes SHA-1(key + GUID) in 101 response.
        let request = format!(
            "GET {path} HTTP/1.1\r\n\
             Host: {host_header}\r\n\
             Authorization: {authorization}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: bHVtb24tdHYtd3Mta2V5MQ==\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n"
        );
        stream.write_all(request.as_bytes())?;
        stream.flush()?;

        // Read HTTP response headers byte-by-byte so we do not over-read WebSocket frame bytes.
        let mut header_bytes = Vec::with_capacity(256);
        let mut byte = [0u8; 1];
        while !header_bytes.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte)?;
            header_bytes.push(byte[0]);
            if header_bytes.len() > 8192 {
                return Err("websocket handshake headers too large".into());
            }
        }
        let mut reader = BufReader::new(header_bytes.as_slice());
        let mut status_line = String::new();
        reader.read_line(&mut status_line)?;
        if !status_line.contains("101") {
            return Err(format!("websocket upgrade refused: {}", status_line.trim()).into());
        }

        Ok(Self {
            stream,
            keepalive_every: Duration::from_secs(30),
            last_keepalive: Instant::now(),
            mask_seed: 0x5A3C_91E7,
        })
    }

    /// Reads the next Jellyfin event, returning `Ok(None)` on read timeout (after sending KeepAlive if due).
    pub fn next_event(&mut self) -> Result<Option<WsEvent>> {
        if self.last_keepalive.elapsed() >= self.keepalive_every {
            self.send_text(r#"{"MessageType":"KeepAlive"}"#)?;
            self.last_keepalive = Instant::now();
        }
        match self.read_frame() {
            Ok(Frame::Text(text)) => {
                if let Some(secs) = parse_force_keepalive(&text) {
                    self.keepalive_every = Duration::from_secs((secs / 2).clamp(5, 60));
                    self.send_text(r#"{"MessageType":"KeepAlive"}"#)?;
                    self.last_keepalive = Instant::now();
                    return Ok(Some(WsEvent::KeepAlive));
                }
                Ok(Some(parse_event(&text)))
            }
            Ok(Frame::Ping(payload)) => {
                self.send_frame(0xA, &payload)?;
                Ok(Some(WsEvent::KeepAlive))
            }
            Ok(Frame::Pong) => Ok(Some(WsEvent::KeepAlive)),
            Ok(Frame::Close) => Err("websocket closed by server".into()),
            Err(e) if is_timeout(&e) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn next_mask(&mut self) -> [u8; 4] {
        // Simple xorshift32 for client-to-server RFC 6455 masking key.
        let mut x = self.mask_seed;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.mask_seed = x;
        x.to_be_bytes()
    }

    fn send_text(&mut self, text: &str) -> std::io::Result<()> {
        self.send_frame(0x1, text.as_bytes())
    }

    fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> std::io::Result<()> {
        let mask = self.next_mask();
        let mut header = Vec::with_capacity(14 + payload.len());
        header.push(0x80 | (opcode & 0x0F));
        let len = payload.len();
        if len < 126 {
            header.push(0x80 | len as u8);
        } else if len <= 65535 {
            header.push(0x80 | 126);
            header.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            header.push(0x80 | 127);
            header.extend_from_slice(&(len as u64).to_be_bytes());
        }
        header.extend_from_slice(&mask);
        for (i, &b) in payload.iter().enumerate() {
            header.push(b ^ mask[i & 3]);
        }
        self.stream.write_all(&header)?;
        self.stream.flush()
    }

    fn read_frame(&mut self) -> std::io::Result<Frame> {
        let mut message = Vec::new();
        let mut message_opcode = 0u8;
        loop {
            let mut head = [0u8; 2];
            self.stream.read_exact(&mut head)?;
            let fin = (head[0] & 0x80) != 0;
            let opcode = head[0] & 0x0F;
            let masked = (head[1] & 0x80) != 0;
            let len7 = head[1] & 0x7F;
            let len: usize = match len7 {
                126 => {
                    let mut b = [0u8; 2];
                    self.stream.read_exact(&mut b)?;
                    u16::from_be_bytes(b) as usize
                }
                127 => {
                    let mut b = [0u8; 8];
                    self.stream.read_exact(&mut b)?;
                    u64::from_be_bytes(b) as usize
                }
                n => n as usize,
            };
            if len > 4 * 1024 * 1024 {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "websocket frame too large"));
            }
            let mut mask = [0u8; 4];
            if masked {
                self.stream.read_exact(&mut mask)?;
            }
            let mut payload = vec![0u8; len];
            self.stream.read_exact(&mut payload)?;
            if masked {
                for (i, b) in payload.iter_mut().enumerate() {
                    *b ^= mask[i & 3];
                }
            }
            match opcode {
                0x8 => return Ok(Frame::Close),
                0x9 => return Ok(Frame::Ping(payload)),
                0xA => return Ok(Frame::Pong),
                0x1 | 0x2 => {
                    message_opcode = opcode;
                    message.extend_from_slice(&payload);
                    if fin {
                        break;
                    }
                }
                0x0 => {
                    message.extend_from_slice(&payload);
                    if fin {
                        break;
                    }
                }
                _ => {
                    if fin {
                        return Ok(Frame::Pong);
                    }
                }
            }
        }
        if message_opcode == 0x1 {
            Ok(Frame::Text(String::from_utf8_lossy(&message).into_owned()))
        } else {
            Ok(Frame::Pong)
        }
    }
}

enum Frame {
    Text(String),
    Ping(Vec<u8>),
    Pong,
    Close,
}

fn is_timeout(error: &std::io::Error) -> bool {
    matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)
}

fn parse_base_url(base_url: &str) -> Result<(bool, String, u16, String)> {
    let (tls, rest) = if let Some(r) = base_url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = base_url.strip_prefix("http://") {
        (false, r)
    } else {
        return Err(format!("unsupported Jellyfin URL scheme: {base_url}").into());
    };
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], rest[idx..].trim_end_matches('/')),
        None => (rest, ""),
    };
    let default_port = if tls { 443 } else { 80 };
    let (host, port) = if let Some(bracket_end) = authority.strip_prefix('[').and_then(|s| s.find(']')) {
        let host = &authority[1..=bracket_end];
        let port = authority[bracket_end + 2..]
            .strip_prefix(':')
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(default_port);
        (host.to_string(), port)
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        (h.to_string(), p.parse::<u16>().unwrap_or(default_port))
    } else {
        (authority.to_string(), default_port)
    };
    Ok((tls, host, port, path.to_string()))
}

fn parse_force_keepalive(text: &str) -> Option<u64> {
    let env: Envelope = serde_json::from_str(text).ok()?;
    (env.message_type == "ForceKeepAlive").then(|| env.data.as_u64()).flatten()
}

/// Parses a Jellyfin WebSocket JSON envelope into a [`WsEvent`].
pub fn parse_event(text: &str) -> WsEvent {
    let Ok(env) = serde_json::from_str::<Envelope>(text) else {
        return WsEvent::KeepAlive;
    };
    match env.message_type.as_str() {
        "UserDataChanged" => {
            let Ok(payload) = serde_json::from_value::<UserDataChangedPayload>(env.data) else {
                return WsEvent::KeepAlive;
            };
            let user_id = crate::plain_id(&payload.user_id);
            let updates = payload
                .user_data_list
                .into_iter()
                .map(|u| UserDataUpdate {
                    user_id: user_id.clone(),
                    item_id: u.item_id.to_lowercase(),
                    played: u.played,
                    resume_ms: (u.playback_position_ticks > 0).then_some(u.playback_position_ticks as u64 / 10_000),
                    unwatched: u.unplayed_item_count.filter(|n| *n > 0),
                    last_played: u.last_played_date,
                })
                .collect();
            WsEvent::UserDataChanged(updates)
        }
        "LibraryChanged" => WsEvent::LibraryChanged,
        _ => WsEvent::KeepAlive,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn parses_user_data_changed_and_library_changed_envelopes() {
        let ud = r#"{"MessageType":"UserDataChanged","Data":{"UserId":"u1","UserDataList":[{"ItemId":"ABC-1","Played":false,"PlaybackPositionTicks":1234500000,"LastPlayedDate":"2026-12-13T20:00:00Z"}]}}"#;
        assert_eq!(
            parse_event(ud),
            WsEvent::UserDataChanged(vec![UserDataUpdate {
                user_id: "u1".into(),
                item_id: "abc-1".into(),
                played: false,
                resume_ms: Some(123_450),
                unwatched: None,
                last_played: Some("2026-12-13T20:00:00Z".into()),
            }])
        );
        let lc = r#"{"MessageType":"LibraryChanged","Data":{"ItemsAdded":["m1"]}}"#;
        assert_eq!(parse_event(lc), WsEvent::LibraryChanged);
    }

    #[test]
    fn connects_over_tcp_and_receives_user_data_and_library_events() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = [0u8; 1024];
            let n = sock.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.contains("GET /socket?deviceId=dev1 HTTP/1.1"), "{req}");
            assert!(req.contains("Authorization: MediaBrowser ") && req.contains("Token=\"tok\""), "{req}");
            assert!(!req.contains("api_key"), "{req}");
            sock.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n").unwrap();

            let send_text = |s: &mut TcpStream, msg: &str| {
                let bytes = msg.as_bytes();
                let mut f = vec![0x81];
                if bytes.len() < 126 {
                    f.push(bytes.len() as u8);
                } else {
                    f.push(126);
                    f.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
                }
                f.extend_from_slice(bytes);
                s.write_all(&f).unwrap();
            };
            send_text(&mut sock, r#"{"MessageType":"UserDataChanged","Data":{"UserDataList":[{"ItemId":"M1","Played":true,"PlaybackPositionTicks":0}]}}"#);
            send_text(&mut sock, r#"{"MessageType":"LibraryChanged","Data":{}}"#);
            // Send close frame
            sock.write_all(&[0x88, 0x00]).unwrap();
        });

        let mut ws = WsClient::connect(&format!("http://{addr}"), "tok", "dev1").unwrap();
        assert_eq!(
            ws.next_event().unwrap(),
            Some(WsEvent::UserDataChanged(vec![UserDataUpdate {
                user_id: String::new(),
                item_id: "m1".into(),
                played: true,
                resume_ms: None,
                unwatched: None,
                last_played: None,
            }]))
        );
        assert_eq!(ws.next_event().unwrap(), Some(WsEvent::LibraryChanged));
        assert!(ws.next_event().is_err(), "close frame terminates loop");
        server.join().unwrap();
    }
}
