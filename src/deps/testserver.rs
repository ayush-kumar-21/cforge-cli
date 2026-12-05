//! A tiny HTTP server on 127.0.0.1 for tests: no real network is ever used.
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub enum Reply {
    Body(Vec<u8>),
    Redirect(String),
    /// Accept the connection and never answer.
    Silent,
    /// A body that never ends.
    Endless,
    /// Send half a body, then close.
    Truncated(Vec<u8>),
    Status(u16),
}

pub struct Server {
    pub port: u16,
    routes: Arc<Mutex<Vec<(String, Reply)>>>,
    hits: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
}

impl Server {
    pub fn start() -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let routes: Arc<Mutex<Vec<(String, Reply)>>> = Arc::default();
        let (hits, stop) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
        let (r, h, s) = (routes.clone(), hits.clone(), stop.clone());
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                if s.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(conn) = conn else { continue };
                let (r, h) = (r.clone(), h.clone());
                std::thread::spawn(move || serve(conn, &r, &h));
            }
        });
        Server { port, routes, hits, stop }
    }

    pub fn route(&self, path: &str, reply: Reply) {
        let mut r = self.routes.lock().unwrap();
        r.retain(|(p, _)| p != path);
        r.push((path.to_string(), reply));
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    pub fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }

    /// Stops answering (new connections are refused afterwards).
    pub fn stop(self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn serve(mut conn: TcpStream, routes: &Mutex<Vec<(String, Reply)>>, hits: &AtomicUsize) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        match conn.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
    hits.fetch_add(1, Ordering::SeqCst);
    let line = String::from_utf8_lossy(&buf);
    let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
    let reply = routes.lock().unwrap().iter().find(|(p, _)| *p == path).map(|(_, r)| r.clone());
    let head = |status: &str, extra: &str, len: Option<usize>| {
        let len = len.map_or(String::new(), |l| format!("Content-Length: {l}\r\n"));
        format!("HTTP/1.1 {status}\r\n{extra}{len}Connection: close\r\n\r\n")
    };
    match reply {
        None => {
            let _ = conn.write_all(head("404 Not Found", "", Some(0)).as_bytes());
        }
        Some(Reply::Body(b)) => {
            let _ = conn.write_all(head("200 OK", "", Some(b.len())).as_bytes());
            let _ = conn.write_all(&b);
        }
        Some(Reply::Redirect(to)) => {
            let _ = conn.write_all(head("302 Found", &format!("Location: {to}\r\n"), Some(0)).as_bytes());
        }
        Some(Reply::Status(code)) => {
            let _ = conn.write_all(head(&format!("{code} X"), "", Some(0)).as_bytes());
        }
        Some(Reply::Silent) => std::thread::sleep(std::time::Duration::from_secs(5)),
        Some(Reply::Endless) => {
            let _ = conn.write_all(head("200 OK", "", None).as_bytes());
            let block = [b'x'; 8192];
            while conn.write_all(&block).is_ok() {}
        }
        Some(Reply::Truncated(b)) => {
            let _ = conn.write_all(head("200 OK", "", Some(b.len() + 100)).as_bytes());
            let _ = conn.write_all(&b);
        }
    }
}

/// A `.tar.gz` of `(path, contents)` files, with a top folder `lib/` like a release tarball.
pub fn tar_gz(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut b = tar::Builder::new(&mut out);
        for (name, data) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_entry_type(tar::EntryType::Regular);
            b.append_data(&mut h, format!("lib/{name}"), *data).unwrap();
        }
        b.finish().unwrap();
    }
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(&out).unwrap();
    gz.finish().unwrap()
}
