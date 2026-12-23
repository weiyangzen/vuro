// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Pure-Rust zero-subprocess HTTP/1.1 client over `std::net::TcpStream` talking directly to
//! `vuro-pm-server` or edge `vuro.pm` registries.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::Duration;
use vuro_pm_registry::{
    sparse_index_path, ProofResponse, PublishResponse, SignedCheckpoint, SparseIndexEntry,
};

#[derive(Debug, Clone)]
pub struct RegistryHttpClient {
    base_url: String,
    host_port: String,
}

impl RegistryHttpClient {
    pub fn new(base_url: &str) -> Result<Self, String> {
        let trimmed = base_url.trim().trim_end_matches('/');
        let rest = trimmed
            .strip_prefix("http://")
            .ok_or_else(|| format!("unsupported registry URL `{base_url}` (expected http://host:port)"))?;
        let host_port = rest.split('/').next().unwrap_or(rest).to_string();
        if host_port.is_empty() {
            return Err(format!("empty host in registry URL `{base_url}`"));
        }
        Ok(Self {
            base_url: trimmed.to_string(),
            host_port,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, String)],
        body: &[u8],
    ) -> Result<(u16, BTreeMap<String, String>, Vec<u8>), String> {
        let mut stream = TcpStream::connect(&self.host_port)
            .map_err(|e| format!("failed connecting to registry `{}`: {e}", self.host_port))?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));

        let mut head = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nContent-Length: {}\r\nConnection: close\r\nUser-Agent: vuro-pm/2.0.0\r\n",
            self.host_port,
            body.len()
        );
        for (k, v) in headers {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        head.push_str("\r\n");
        stream
            .write_all(head.as_bytes())
            .map_err(|e| format!("write request header: {e}"))?;
        if !body.is_empty() {
            stream
                .write_all(body)
                .map_err(|e| format!("write request body: {e}"))?;
        }
        stream.flush().map_err(|e| format!("flush request: {e}"))?;

        let mut reader = BufReader::new(stream);
        let mut status_line = String::new();
        reader
            .read_line(&mut status_line)
            .map_err(|e| format!("read status line: {e}"))?;
        let status: u16 = status_line
            .split_whitespace()
            .nth(1)
            .ok_or_else(|| format!("malformed HTTP response: `{status_line}`"))?
            .parse()
            .map_err(|_| format!("invalid HTTP status code in `{status_line}`"))?;

        let mut resp_headers = BTreeMap::new();
        loop {
            let mut line = String::new();
            let n = reader
                .read_line(&mut line)
                .map_err(|e| format!("read response header: {e}"))?;
            if n == 0 {
                break;
            }
            let t = line.trim_end_matches(['\r', '\n']);
            if t.is_empty() {
                break;
            }
            if let Some((k, v)) = t.split_once(':') {
                resp_headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }
        let mut resp_body = Vec::new();
        reader
            .read_to_end(&mut resp_body)
            .map_err(|e| format!("read response body: {e}"))?;
        Ok((status, resp_headers, resp_body))
    }

    pub fn fetch_sparse_index(&self, pkg_name: &str) -> Result<Vec<SparseIndexEntry>, String> {
        let path = format!("/index/{}", sparse_index_path(pkg_name));
        let (status, _, body) = self.request("GET", &path, &[], &[])?;
        if status == 404 {
            return Ok(Vec::new());
        }
        if status != 200 {
            return Err(format!(
                "sparse index fetch for `{pkg_name}` failed (HTTP {status}): {}",
                String::from_utf8_lossy(&body)
            ));
        }
        let text = String::from_utf8(body).map_err(|_| "non-UTF-8 sparse index".to_string())?;
        let mut entries = Vec::new();
        for line in text.lines() {
            let t = line.trim();
            if t.is_empty() {
                continue;
            }
            let entry: SparseIndexEntry =
                serde_json::from_str(t).map_err(|e| format!("bad index entry for `{pkg_name}`: {e}"))?;
            entries.push(entry);
        }
        Ok(entries)
    }

    pub fn download_blob_blake3(&self, blake3_hex: &str) -> Result<Vec<u8>, String> {
        let path = format!("/api/v1/blobs/blake3/{blake3_hex}");
        let (status, _, body) = self.request("GET", &path, &[], &[])?;
        if status != 200 {
            return Err(format!(
                "blob download `{blake3_hex}` failed (HTTP {status}): {}",
                String::from_utf8_lossy(&body)
            ));
        }
        Ok(body)
    }

    pub fn publish_vpkg(
        &self,
        name: &str,
        version: &str,
        vpkg_bytes: &[u8],
        pubkey_hex: Option<&str>,
        signature_hex: Option<&str>,
        blake3_hex: &str,
        sha256_hex: &str,
        oidc_token: Option<&str>,
    ) -> Result<PublishResponse, String> {
        let mut hdrs = vec![
            ("X-Vuro-Blake3", blake3_hex.to_string()),
            ("X-Vuro-Sha256", sha256_hex.to_string()),
        ];
        if let Some(pk) = pubkey_hex {
            hdrs.push(("X-Vuro-Publisher-Pubkey", pk.to_string()));
        }
        if let Some(sig) = signature_hex {
            hdrs.push(("X-Vuro-Signature", sig.to_string()));
        }
        if let Some(tok) = oidc_token {
            hdrs.push(("Authorization", format!("Bearer {tok}")));
        }
        let path = format!("/api/v1/packages/{name}/{version}");
        let (status, _, body) = self.request("PUT", &path, &hdrs, vpkg_bytes)?;
        if status != 201 {
            return Err(format!(
                "publish `{name}@{version}` rejected (HTTP {status}): {}",
                String::from_utf8_lossy(&body)
            ));
        }
        serde_json::from_slice(&body).map_err(|e| format!("parse PublishResponse: {e}"))
    }

    pub fn fetch_checkpoint(&self) -> Result<SignedCheckpoint, String> {
        let (status, _, body) = self.request("GET", "/api/v1/log/checkpoint", &[], &[])?;
        if status != 200 {
            return Err(format!("checkpoint fetch failed (HTTP {status})"));
        }
        serde_json::from_slice(&body).map_err(|e| format!("parse checkpoint: {e}"))
    }

    pub fn fetch_inclusion_proof(&self, leaf_index: u64) -> Result<ProofResponse, String> {
        let path = format!("/api/v1/log/proof/{leaf_index}");
        let (status, _, body) = self.request("GET", &path, &[], &[])?;
        if status != 200 {
            return Err(format!("inclusion proof fetch failed (HTTP {status})"));
        }
        serde_json::from_slice(&body).map_err(|e| format!("parse proof: {e}"))
    }
}
