// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Self-hostable `vuro-pm-server` binary (`V2-PM-01`).

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;
use vuro_pm_registry::{
    blake3_hex, canonical_publish_message, canonical_yank_message, decode_hex_exact,
    ed25519_pubkey_from_seed, ed25519_sign_bytes, pack_vpkg_map, sha256_hex,
    spawn_registry_server, sparse_index_path, verify_checkpoint, verify_inclusion_proof,
    OidcTrustPolicy, ProofResponse, PublishResponse, RegistryCore, YankResponse,
};

fn usage() -> ! {
    eprintln!(
        "Usage:\n  vuro-pm-server --data-dir <DIR> [--bind 127.0.0.1:0] [--origin vuro.pm] [--port-file <PATH>] [--registry-seed-hex <64-HEX>] [--oidc-pubkey-hex <64-HEX>]\n  vuro-pm-server --probe-live <HOST:PORT> --registry-pubkey <64-HEX>"
    );
    std::process::exit(2);
}

fn http_req(
    host_port: &str,
    method: &str,
    path: &str,
    headers: &[(&str, String)],
    body: &[u8],
) -> Result<(u16, Vec<u8>), String> {
    let mut s = TcpStream::connect(host_port).map_err(|e| format!("connect {host_port}: {e}"))?;
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host_port}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    s.write_all(head.as_bytes()).map_err(|e| e.to_string())?;
    s.write_all(body).map_err(|e| e.to_string())?;
    s.flush().map_err(|e| e.to_string())?;
    let mut r = BufReader::new(s);
    let mut line = String::new();
    r.read_line(&mut line).map_err(|e| e.to_string())?;
    let status: u16 = line
        .split_whitespace()
        .nth(1)
        .ok_or("bad HTTP response")?
        .parse()
        .map_err(|_| "bad status code")?;
    loop {
        let mut h = String::new();
        r.read_line(&mut h).map_err(|e| e.to_string())?;
        if h.trim().is_empty() {
            break;
        }
    }
    let mut out = Vec::new();
    r.read_to_end(&mut out).map_err(|e| e.to_string())?;
    Ok((status, out))
}

fn run_live_probe(host_port: &str, reg_pk: &str) -> Result<String, String> {
    let pub_a = [0x21u8; 32];
    let pub_b = [0x31u8; 32];
    let make_pkg = |name: &str, ver: &str| -> (Vec<u8>, String, String) {
        let toml = format!(
            "[package]\nname = \"{name}\"\nversion = \"{ver}\"\nedition = \"2026\"\nlicense = \"Apache-2.0\"\nentry = \"src/lib.vuro\"\neffects = [\"pure\"]\n"
        );
        let src = format!("module {}::lib;\nfn ok(x: i32) -> i32 effect(pure) {{ return x; }}\n", name.replace('-', "_"));
        let files = BTreeMap::from([("vuro.toml".into(), toml.into_bytes()), ("src/lib.vuro".into(), src.into_bytes())]);
        let (b, _) = pack_vpkg_map(&files).unwrap();
        let b3 = blake3_hex(&b);
        let s2 = sha256_hex(&b);
        (b, b3, s2)
    };
    let sign_pub = |seed: &[u8; 32], name: &str, ver: &str, b3: &str, s2: &str| {
        let pk = hex::encode(ed25519_pubkey_from_seed(seed));
        let msg = canonical_publish_message(name, ver, b3, s2, &["pure".into()], &BTreeMap::new());
        let sig = hex::encode(ed25519_sign_bytes(seed, &msg));
        vec![
            ("X-Vuro-Publisher-Pubkey", pk),
            ("X-Vuro-Signature", sig),
            ("X-Vuro-Blake3", b3.to_string()),
            ("X-Vuro-Sha256", s2.to_string()),
        ]
    };

    // 1. Publish vuro-probe@1.0.0
    let (vpkg, b3, s2) = make_pkg("vuro-probe", "1.0.0");
    let hdrs = sign_pub(&pub_a, "vuro-probe", "1.0.0", &b3, &s2);
    let (st, raw) = http_req(host_port, "PUT", "/api/v1/packages/vuro-probe/1.0.0", &hdrs, &vpkg)?;
    if st != 201 {
        return Err(format!("publish expected 201, got {st}: {}", String::from_utf8_lossy(&raw)));
    }
    let pr: PublishResponse = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
    verify_checkpoint(&pr.checkpoint, Some(reg_pk))?;

    // 2. Fetch sparse index & immutable blob
    let (st_i, idx_b) = http_req(host_port, "GET", &format!("/index/{}", sparse_index_path("vuro-probe")), &[], &[])?;
    if st_i != 200 || !String::from_utf8_lossy(&idx_b).contains(&b3) {
        return Err(format!("sparse index fetch failed ({st_i})"));
    }
    let (st_b, blob) = http_req(host_port, "GET", &format!("/api/v1/blobs/blake3/{b3}"), &[], &[])?;
    if st_b != 200 || blake3_hex(&blob) != b3 {
        return Err(format!("blob fetch/hash check failed ({st_b})"));
    }

    // 3. Reject immutable overwrite (HTTP 409)
    let (st_ow, _) = http_req(host_port, "PUT", "/api/v1/packages/vuro-probe/1.0.0", &hdrs, &vpkg)?;
    if st_ow != 409 {
        return Err(format!("overwrite expected 409, got {st_ow}"));
    }

    // 4. Reject typosquat Levenshtein <= 2 (HTTP 422)
    let mut typo_rejected = 0u32;
    for typo in ["vuro-prbe", "vuro-prob", "vuro_probe"] {
        let (tv, tb3, ts2) = make_pkg(typo, "1.0.0");
        let th = sign_pub(&pub_b, typo, "1.0.0", &tb3, &ts2);
        let (st_t, _) = http_req(host_port, "PUT", &format!("/api/v1/packages/{typo}/1.0.0"), &th, &tv)?;
        if st_t != 422 {
            return Err(format!("typosquat `{typo}` expected 422, got {st_t}"));
        }
        typo_rejected += 1;
    }

    // 5. Yank & verify RFC 6962 Merkle inclusion proof
    let reason = "probe-yank";
    let ymsg = canonical_yank_message("vuro.pm", "vuro-probe", "1.0.0", reason);
    let yhdrs = vec![
        ("X-Vuro-Publisher-Pubkey", hex::encode(ed25519_pubkey_from_seed(&pub_a))),
        ("X-Vuro-Signature", hex::encode(ed25519_sign_bytes(&pub_a, &ymsg))),
    ];
    let (st_y, yraw) = http_req(host_port, "POST", "/api/v1/packages/vuro-probe/1.0.0/yank", &yhdrs, format!("{{\"reason\":\"{reason}\"}}").as_bytes())?;
    if st_y != 200 {
        return Err(format!("yank expected 200, got {st_y}"));
    }
    let yr: YankResponse = serde_json::from_slice(&yraw).map_err(|e| e.to_string())?;
    let (st_p, praw) = http_req(host_port, "GET", &format!("/api/v1/log/proof/{}", pr.leaf_index), &[], &[])?;
    if st_p != 200 {
        return Err(format!("proof fetch expected 200, got {st_p}"));
    }
    let proof: ProofResponse = serde_json::from_slice(&praw).map_err(|e| e.to_string())?;
    verify_checkpoint(&proof.checkpoint, Some(reg_pk))?;
    let raw_leaf = hex::decode(&proof.raw_leaf_hex).map_err(|e| e.to_string())?;
    if !verify_inclusion_proof(&raw_leaf, &proof.inclusion_proof, &proof.checkpoint.root_hash) {
        return Err("Merkle inclusion proof verification failed".into());
    }

    Ok(serde_json::json!({
        "status": "ok",
        "published_blake3": b3,
        "blob_verified": true,
        "overwrite_status": st_ow,
        "typosquats_rejected": typo_rejected,
        "yanked": yr.yanked,
        "merkle_tree_size": proof.checkpoint.tree_size,
        "merkle_inclusion_verified": true,
        "bypasses": 0
    })
    .to_string())
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let mut data_dir: Option<PathBuf> = None;
    let mut bind = "127.0.0.1:8787".to_string();
    let mut origin = "vuro.pm".to_string();
    let mut port_file: Option<PathBuf> = None;
    let mut seed = [0x42u8; 32];
    let mut oidc_pubkey: Option<[u8; 32]> = None;
    let mut probe_live: Option<String> = None;
    let mut probe_reg_pk: Option<String> = None;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--probe-live" => {
                i += 1;
                probe_live = Some(args.get(i).unwrap_or_else(|| usage()).clone());
            }
            "--registry-pubkey" => {
                i += 1;
                probe_reg_pk = Some(args.get(i).unwrap_or_else(|| usage()).clone());
            }
            "--data-dir" => {
                i += 1;
                data_dir = Some(PathBuf::from(args.get(i).unwrap_or_else(|| usage())));
            }
            "--bind" => {
                i += 1;
                bind = args.get(i).unwrap_or_else(|| usage()).clone();
            }
            "--origin" => {
                i += 1;
                origin = args.get(i).unwrap_or_else(|| usage()).clone();
            }
            "--port-file" => {
                i += 1;
                port_file = Some(PathBuf::from(args.get(i).unwrap_or_else(|| usage())));
            }
            "--registry-seed-hex" => {
                i += 1;
                let h = args.get(i).unwrap_or_else(|| usage());
                seed = decode_hex_exact::<32>(h).unwrap_or_else(|e| {
                    eprintln!("invalid --registry-seed-hex: {e}");
                    std::process::exit(2);
                });
            }
            "--oidc-pubkey-hex" => {
                i += 1;
                let h = args.get(i).unwrap_or_else(|| usage());
                oidc_pubkey = Some(decode_hex_exact::<32>(h).unwrap_or_else(|e| {
                    eprintln!("invalid --oidc-pubkey-hex: {e}");
                    std::process::exit(2);
                }));
            }
            "--help" | "-h" => usage(),
            other => {
                eprintln!("unknown flag `{other}`");
                usage();
            }
        }
        i += 1;
    }

    if let Some(addr) = probe_live {
        let pk = probe_reg_pk.unwrap_or_else(|| usage());
        match run_live_probe(&addr, &pk) {
            Ok(json) => {
                println!("{json}");
                return;
            }
            Err(e) => {
                eprintln!("FAIL: live probe failed: {e}");
                std::process::exit(1);
            }
        }
    }

    let data_dir = data_dir.unwrap_or_else(|| usage());
    let oidc_policy = oidc_pubkey.map(OidcTrustPolicy::new);
    let core = RegistryCore::open(&data_dir, &origin, seed, oidc_policy).unwrap_or_else(|e| {
        eprintln!("failed to initialize registry: {e}");
        std::process::exit(1);
    });
    let pubkey_hex = core.registry_pubkey_hex();
    let server = spawn_registry_server(&bind, core).unwrap_or_else(|e| {
        eprintln!("failed to start HTTP server: {e}");
        std::process::exit(1);
    });

    let info = serde_json::json!({
        "status": "listening",
        "addr": server.addr.to_string(),
        "url": server.base_url(),
        "origin": origin,
        "registry_pubkey": pubkey_hex,
    });
    if let Some(pf) = &port_file {
        if let Err(e) = fs::write(pf, format!("{}\n", info)) {
            eprintln!("failed writing port-file: {e}");
            std::process::exit(1);
        }
    }
    println!("{info}");

    // Serve until terminated by SIGTERM/SIGINT
    loop {
        thread::sleep(Duration::from_secs(60));
    }
}
