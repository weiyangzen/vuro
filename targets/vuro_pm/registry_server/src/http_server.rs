// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Self-hostable live HTTP registry server (`vuro-pm-server`) serving content-addressed
//! `.vpkg` tarballs, Cargo-style sparse SemVer indexes, Ed25519 + OIDC publish/yank endpoints,
//! and RFC 6962 Merkle transparency proofs with `Alt-Svc: h3` edge compatibility headers.

use crate::registry::{ApiError, PublishRequest, RegistryCore};
use crate::typosquat::sparse_index_path;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const MAX_BODY_BYTES: usize = 32 * 1024 * 1024; // 32 MiB .vpkg cap

/// Handle to a running live `vuro.pm` HTTP server instance.
pub struct RunningServer {
    pub addr: SocketAddr,
    pub shutdown: Arc<AtomicBool>,
    pub registry: Arc<Mutex<RegistryCore>>,
    handle: Option<thread::JoinHandle<()>>,
}

impl RunningServer {
    pub fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn stop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Starts a live multi-threaded HTTP server bound to `bind_addr` (supports `127.0.0.1:0` ephemeral port).
pub fn spawn_registry_server(
    bind_addr: &str,
    registry: RegistryCore,
) -> Result<RunningServer, String> {
    let listener = TcpListener::bind(bind_addr)
        .map_err(|e| format!("failed to bind `{bind_addr}`: {e}"))?;
    let addr = listener
        .local_addr()
        .map_err(|e| format!("failed to read local_addr: {e}"))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("set_nonblocking: {e}"))?;

    let shared = Arc::new(Mutex::new(registry));
    let shutdown = Arc::new(AtomicBool::new(false));
    let s_reg = Arc::clone(&shared);
    let s_stop = Arc::clone(&shutdown);

    let handle = thread::spawn(move || {
        while !s_stop.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((stream, _peer)) => {
                    if s_stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let reg = Arc::clone(&s_reg);
                    thread::spawn(move || {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
                        handle_connection(stream, reg);
                    });
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    Ok(RunningServer {
        addr,
        shutdown,
        registry: shared,
        handle: Some(handle),
    })
}

struct HttpRequest {
    method: String,
    path: String,
    query: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

struct HttpResponse {
    status: u16,
    content_type: &'static str,
    extra_headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl HttpResponse {
    fn json<T: serde::Serialize>(status: u16, val: &T) -> Self {
        let body = serde_json::to_vec(val).unwrap_or_else(|_| b"{}".to_vec());
        Self {
            status,
            content_type: "application/json",
            extra_headers: Vec::new(),
            body,
        }
    }

    fn err(e: ApiError) -> Self {
        let status = e.status;
        Self::json(status, &e)
    }

    fn status_text(code: u16) -> &'static str {
        match code {
            200 => "OK",
            201 => "Created",
            400 => "Bad Request",
            401 => "Unauthorized",
            403 => "Forbidden",
            404 => "Not Found",
            405 => "Method Not Allowed",
            409 => "Conflict",
            413 => "Payload Too Large",
            422 => "Unprocessable Entity",
            _ => "Internal Server Error",
        }
    }
}

fn read_http_request(stream: &TcpStream) -> Result<Option<HttpRequest>, ApiError> {
    let mut reader = BufReader::new(stream);
    let mut req_line = String::new();
    let n = reader
        .read_line(&mut req_line)
        .map_err(|e| ApiError::new(400, "BAD_REQUEST", format!("read error: {e}")))?;
    if n == 0 {
        return Ok(None);
    }
    let parts: Vec<&str> = req_line.trim().split_whitespace().collect();
    if parts.len() < 2 {
        return Err(ApiError::new(400, "BAD_REQUEST", "malformed HTTP request line"));
    }
    let method = parts[0].to_ascii_uppercase();
    let target = parts[1];
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (target.to_string(), String::new()),
    };

    let mut headers = BTreeMap::new();
    loop {
        let mut line = String::new();
        let read = reader
            .read_line(&mut line)
            .map_err(|e| ApiError::new(400, "BAD_REQUEST", format!("header read error: {e}")))?;
        if read == 0 {
            break;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let content_len = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);
    if content_len > MAX_BODY_BYTES {
        return Err(ApiError::new(413, "PAYLOAD_TOO_LARGE", ".vpkg body exceeds 32 MiB limit"));
    }
    let mut body = vec![0u8; content_len];
    if content_len > 0 {
        reader
            .read_exact(&mut body)
            .map_err(|e| ApiError::new(400, "BAD_REQUEST", format!("body read error: {e}")))?;
    }
    Ok(Some(HttpRequest {
        method,
        path,
        query,
        headers,
        body,
    }))
}

fn write_http_response(stream: &mut TcpStream, resp: &HttpResponse) {
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\nAlt-Svc: h3=\":443\"; ma=86400\r\nX-Vuro-Registry: v2\r\n",
        resp.status,
        HttpResponse::status_text(resp.status),
        resp.content_type,
        resp.body.len()
    );
    for (k, v) in &resp.extra_headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&resp.body);
    let _ = stream.flush();
}

#[derive(Debug, Deserialize)]
struct YankBody {
    #[serde(default)]
    reason: String,
}

fn handle_connection(mut stream: TcpStream, registry: Arc<Mutex<RegistryCore>>) {
    let req = match read_http_request(&stream) {
        Ok(Some(r)) => r,
        Ok(None) => return,
        Err(e) => {
            write_http_response(&mut stream, &HttpResponse::err(e));
            return;
        }
    };
    let resp = dispatch_request(&req, &registry);
    write_http_response(&mut stream, &resp);
}

fn dispatch_request(req: &HttpRequest, registry: &Arc<Mutex<RegistryCore>>) -> HttpResponse {
    let segs: Vec<&str> = req
        .path
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();

    match (req.method.as_str(), segs.as_slice()) {
        ("GET", ["healthz"]) => {
            let guard = registry.lock().unwrap();
            let payload = serde_json::json!({
                "status": "ok",
                "origin": guard.origin(),
                "registry_pubkey": guard.registry_pubkey_hex(),
                "tree_size": guard.tree_size(),
                "packages": guard.package_count(),
                "releases": guard.release_count(),
                "protocol": "vuro.pm/v2",
            });
            HttpResponse::json(200, &payload)
        }
        ("GET", ["api", "v1", "packages"]) => {
            let guard = registry.lock().unwrap();
            HttpResponse::json(200, &guard.list_packages())
        }
        ("GET", ["api", "v1", "log", "checkpoint"]) => {
            let guard = registry.lock().unwrap();
            HttpResponse::json(200, &guard.checkpoint())
        }
        ("GET", ["api", "v1", "log", "proof", leaf_str]) => {
            let Ok(idx) = leaf_str.parse::<u64>() else {
                return HttpResponse::err(ApiError::new(400, "BAD_REQUEST", "invalid leaf_index"));
            };
            let guard = registry.lock().unwrap();
            match guard.get_inclusion_proof(idx) {
                Some(p) => HttpResponse::json(200, &p),
                None => HttpResponse::err(ApiError::new(404, "NOT_FOUND", "leaf index not found")),
            }
        }
        ("GET", ["api", "v1", "log", "consistency"]) => {
            let first = req
                .query
                .split('&')
                .find_map(|kv| kv.strip_prefix("first="))
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0);
            let guard = registry.lock().unwrap();
            match guard.get_consistency_proof(first) {
                Some(p) => HttpResponse::json(200, &p),
                None => HttpResponse::err(ApiError::new(400, "BAD_REQUEST", "invalid first tree size")),
            }
        }
        ("GET", ["api", "v1", "blobs", "blake3", hash]) => {
            let guard = registry.lock().unwrap();
            match guard.get_blob_by_blake3(hash) {
                Some(bytes) => HttpResponse {
                    status: 200,
                    content_type: "application/octet-stream",
                    extra_headers: vec![
                        ("Cache-Control".into(), "public, max-age=31536000, immutable".into()),
                        ("X-Vuro-Blake3".into(), (*hash).to_string()),
                    ],
                    body: bytes,
                },
                None => HttpResponse::err(ApiError::new(404, "NOT_FOUND", "blob not found")),
            }
        }
        ("GET", ["api", "v1", "packages", name, version, "download"]) => {
            let guard = registry.lock().unwrap();
            match guard.get_release_blob(name, version) {
                Some((bytes, entry)) => HttpResponse {
                    status: 200,
                    content_type: "application/octet-stream",
                    extra_headers: vec![
                        ("Cache-Control".into(), "public, max-age=31536000, immutable".into()),
                        ("X-Vuro-Blake3".into(), entry.blake3),
                        ("X-Vuro-Sha256".into(), entry.sha256),
                        ("X-Vuro-Publisher-Pubkey".into(), entry.publisher_pubkey),
                        ("X-Vuro-Signature".into(), entry.signature),
                    ],
                    body: bytes,
                },
                None => HttpResponse::err(ApiError::new(404, "NOT_FOUND", "release not found")),
            }
        }
        ("PUT", ["api", "v1", "packages", name, version]) => {
            let oidc_token = req
                .headers
                .get("authorization")
                .and_then(|v| v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer ")))
                .map(str::to_string);
            let pub_req = PublishRequest {
                name: (*name).to_string(),
                version: (*version).to_string(),
                vpkg_bytes: req.body.clone(),
                publisher_pubkey_hex: req.headers.get("x-vuro-publisher-pubkey").cloned(),
                signature_hex: req.headers.get("x-vuro-signature").cloned(),
                expected_blake3: req.headers.get("x-vuro-blake3").cloned(),
                expected_sha256: req.headers.get("x-vuro-sha256").cloned(),
                oidc_bearer_token: oidc_token,
            };
            let mut guard = registry.lock().unwrap();
            match guard.publish(pub_req) {
                Ok(resp) => HttpResponse::json(201, &resp),
                Err(e) => HttpResponse::err(e),
            }
        }
        ("POST", ["api", "v1", "packages", name, version, "yank"]) => {
            let reason = if req.body.is_empty() {
                "yanked by publisher".to_string()
            } else {
                serde_json::from_slice::<YankBody>(&req.body)
                    .map(|b| {
                        if b.reason.is_empty() {
                            "yanked by publisher".to_string()
                        } else {
                            b.reason
                        }
                    })
                    .unwrap_or_else(|_| "yanked by publisher".to_string())
            };
            let mut guard = registry.lock().unwrap();
            match guard.yank(
                name,
                version,
                &reason,
                req.headers.get("x-vuro-publisher-pubkey").map(String::as_str),
                req.headers.get("x-vuro-signature").map(String::as_str),
            ) {
                Ok(resp) => HttpResponse::json(200, &resp),
                Err(e) => HttpResponse::err(e),
            }
        }
        ("GET", rest) if rest.len() >= 3 && rest[0] == "index" => {
            let pkg_name = rest[rest.len() - 1];
            let expected = sparse_index_path(pkg_name);
            let actual = rest[1..].join("/");
            if actual != expected {
                return HttpResponse::err(ApiError::new(
                    404,
                    "INVALID_INDEX_PATH",
                    format!("expected sparse index path `/index/{expected}`"),
                ));
            }
            let guard = registry.lock().unwrap();
            match guard.get_sparse_index(pkg_name) {
                Some(ndjson) => HttpResponse {
                    status: 200,
                    content_type: "application/x-ndjson",
                    extra_headers: vec![("Cache-Control".into(), "public, max-age=60".into())],
                    body: ndjson.into_bytes(),
                },
                None => HttpResponse::err(ApiError::new(404, "NOT_FOUND", "package not in index")),
            }
        }
        _ => HttpResponse::err(ApiError::new(
            404,
            "NOT_FOUND",
            format!("no route for {} {}", req.method, req.path),
        )),
    }
}
