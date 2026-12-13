//! Where the media bytes come from: a local file, or an HTTP URL read with range requests
//! (Jellyfin serves the original file at `/Videos/<id>/stream?static=true`).

use crate::Result;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;

pub trait MediaRead: Read + Seek + Send {}
impl<T: Read + Seek + Send> MediaRead for T {}

#[derive(Debug, Clone)]
pub enum Source {
    File(PathBuf),
    Http(String),
}

impl Source {
    pub fn open(&self) -> Result<Box<dyn MediaRead>> {
        match self {
            Source::File(path) => {
                let target = if path.is_dir() { resolve_disc_folder(path)? } else { path.clone() };
                Ok(Box::new(std::fs::File::open(&target).map_err(|e| format!("{}: {e}", target.display()))?))
            }
            Source::Http(url) => Ok(Box::new(HttpRange::open(url)?)),
        }
    }
}

/// Resolves a Blu-ray (`BDMV/STREAM/*.m2ts`) or DVD (`VIDEO_TS/VTS_*.VOB`) directory to its largest title stream.
fn resolve_disc_folder(dir: &std::path::Path) -> Result<PathBuf> {
    let candidates = [
        (dir.join("BDMV/STREAM"), "m2ts"),
        (dir.join("STREAM"), "m2ts"),
        (dir.join("VIDEO_TS"), "vob"),
        (dir.to_path_buf(), "m2ts"),
        (dir.to_path_buf(), "vob"),
    ];
    for (folder, ext) in candidates {
        if let Ok(entries) = std::fs::read_dir(&folder) {
            let best = entries
                .flatten()
                .filter(|e| {
                    e.path()
                        .extension()
                        .and_then(|s| s.to_str())
                        .is_some_and(|s| s.eq_ignore_ascii_case(ext))
                })
                .max_by_key(|e| e.metadata().map(|m| m.len()).unwrap_or(0));
            if let Some(entry) = best {
                return Ok(entry.path());
            }
        }
    }
    Err(format!("{}: no Blu-ray .m2ts or DVD .vob stream found", dir.display()))
}

/// Bytes fetched per request; the demuxer reads small elements, so a chunk serves many reads.
const CHUNK: u64 = 1 << 20;

pub struct HttpRange {
    agent: ureq::Agent,
    url: String,
    len: u64,
    pos: u64,
    chunk: Vec<u8>,
    chunk_start: u64,
}

/// A readable reason that never holds the address: it carries the access token of the Jellyfin server.
fn describe(error: &ureq::Error) -> String {
    match error {
        ureq::Error::Status(code, _) => format!("the server answered {code}"),
        ureq::Error::Transport(t) => format!("cannot reach the server: {}", t.kind()),
    }
}

impl HttpRange {
    pub fn open(url: &str) -> Result<HttpRange> {
        let agent = ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(30)).build();
        let response = agent.get(url).set("Range", "bytes=0-0").call().map_err(|e| describe(&e))?;
        if response.status() != 206 {
            return Err(format!("the server does not support range requests (status {})", response.status()));
        }
        let len = response
            .header("Content-Range")
            .and_then(|h| h.rsplit('/').next())
            .and_then(|total| total.parse::<u64>().ok())
            .ok_or("no total length in Content-Range")?;
        Ok(HttpRange { agent, url: url.to_string(), len, pos: 0, chunk: Vec::new(), chunk_start: 0 })
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn fetch(&mut self, start: u64) -> std::io::Result<()> {
        let end = (start + CHUNK - 1).min(self.len - 1);
        let response = self
            .agent
            .get(&self.url)
            .set("Range", &format!("bytes={start}-{end}"))
            .call()
            .map_err(|e| std::io::Error::other(describe(&e)))?;
        let mut body = Vec::with_capacity((end - start + 1) as usize);
        response.into_reader().take(end - start + 1).read_to_end(&mut body)?;
        self.chunk = body;
        self.chunk_start = start;
        Ok(())
    }
}

impl Read for HttpRange {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if self.pos >= self.len || out.is_empty() {
            return Ok(0);
        }
        let in_chunk = self.pos >= self.chunk_start && self.pos < self.chunk_start + self.chunk.len() as u64;
        if !in_chunk {
            self.fetch(self.pos)?;
        }
        let offset = (self.pos - self.chunk_start) as usize;
        let n = out.len().min(self.chunk.len() - offset);
        out[..n].copy_from_slice(&self.chunk[offset..offset + n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for HttpRange {
    fn seek(&mut self, from: SeekFrom) -> std::io::Result<u64> {
        let target = match from {
            SeekFrom::Start(n) => n as i128,
            SeekFrom::Current(d) => self.pos as i128 + d as i128,
            SeekFrom::End(d) => self.len as i128 + d as i128,
        };
        if target < 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "seek before the start"));
        }
        self.pos = target as u64;
        Ok(self.pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;

    /// Serves `body` with range support on a random port and returns its URL.
    fn serve(body: Vec<u8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/video.mkv", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let body = body.clone();
                std::thread::spawn(move || {
                    let mut stream = stream.unwrap();
                    let mut buf = [0u8; 2048];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let request = String::from_utf8_lossy(&buf[..n]).to_string();
                    let range = request
                        .lines()
                        .find_map(|l| l.to_ascii_lowercase().strip_prefix("range: bytes=").map(str::to_string));
                    let response = match range {
                        Some(r) => {
                            let (a, b) = r.split_once('-').unwrap();
                            let a: usize = a.trim().parse().unwrap();
                            let b: usize = b.trim().parse::<usize>().unwrap().min(body.len() - 1);
                            let mut head = format!(
                                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {a}-{b}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len(),
                                b - a + 1
                            )
                            .into_bytes();
                            head.extend(&body[a..=b]);
                            head
                        }
                        None => {
                            let mut head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes();
                            head.extend(&body);
                            head
                        }
                    };
                    let _ = stream.write_all(&response);
                });
            }
        });
        url
    }

    fn fixture() -> Vec<u8> {
        std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/hdr10.mkv")).unwrap()
    }

    #[test]
    fn http_reads_match_the_file_at_any_offset() {
        let data = fixture();
        let mut http = HttpRange::open(&serve(data.clone())).unwrap();
        assert_eq!(http.len(), data.len() as u64);
        for offset in [0usize, 1, 4096, data.len() / 2, data.len() - 10] {
            http.seek(SeekFrom::Start(offset as u64)).unwrap();
            let mut got = [0u8; 8];
            let n = http.read(&mut got).unwrap();
            assert_eq!(&got[..n], &data[offset..offset + n], "offset {offset}");
        }
        assert_eq!(http.seek(SeekFrom::End(-4)).unwrap(), data.len() as u64 - 4);
        let mut tail = Vec::new();
        http.read_to_end(&mut tail).unwrap();
        assert_eq!(tail, &data[data.len() - 4..]);
    }

    #[test]
    fn a_server_without_range_support_is_refused() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/x", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 1024];
            let _ = s.read(&mut buf);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi");
        });
        assert!(HttpRange::open(&url).err().unwrap().contains("range"));
    }

    #[test]
    fn the_demuxer_gives_the_same_access_units_over_http_as_from_the_file() {
        let data = fixture();
        let count = |reader: Box<dyn MediaRead>| {
            let (mut d, _) = crate::Demuxer::open(reader, crate::DvHandling::Drop).unwrap();
            let mut n = 0;
            let mut bytes = 0;
            while let Some(au) = d.next_access_unit().unwrap() {
                n += 1;
                bytes += au.data.len();
            }
            (n, bytes)
        };
        let from_file = count(Box::new(std::io::Cursor::new(data.clone())));
        let from_http = count(Source::Http(serve(data)).open().unwrap());
        assert_eq!(from_file, from_http);
        assert_eq!(from_file.0, 48);
    }
}

#[cfg(test)]
mod token_tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn an_http_error_does_not_show_the_address_with_its_token() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/Videos/x/stream?static=true&api_key=SECRETTOKEN", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 1024];
            let _ = std::io::Read::read(&mut stream, &mut buf);
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        });
        let error = HttpRange::open(&url).err().unwrap();
        server.join().unwrap();
        assert!(error.contains("404") && !error.contains("SECRETTOKEN") && !error.contains("127.0.0.1"), "{error}");
        let refused = HttpRange::open("http://127.0.0.1:9/x?api_key=SECRETTOKEN").err().unwrap();
        assert!(!refused.contains("SECRETTOKEN"), "{refused}");
    }
}
