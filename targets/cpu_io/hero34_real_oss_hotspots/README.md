# CIO-008 — Hero 3 (1-File 4-Target Zero-`node-gyp`) & Hero 4 (5 Real-World 100%-`.vuro` OSS JS/TS Hotspots)

`SPDX-License-Identifier: Apache-2.0` | Ring-0 (`0` external crates, `0` npm packages, `0` `extern` host stubs).

## Deliverables

1. **Hero 3 — 1-File 4-Target Zero-`node-gyp` Demo (`hero3_four_target/`)**
   - `particles_4target.vuro`: ONE `.vuro` source compiled by the real `vuro` CLI (`vuro build`) into ALL 4 targets simultaneously:
     1. Native ARM64 executable (`--target native --opt O3`, Tier C2 `cc -O3` honestly credited)
     2. Zero-`node-gyp` Node-API v8 `.node` addon (`--target napi --opt O3`, Tier C2 `cc -O3`)
     3. Pure-Rust zero-LLVM WebAssembly + VRB2 (`--target wasm`, Tier C1, `<= 10 KB`)
     4. Validated WebGPU Compute Shader (`--target wgsl`, Ring-0 general `VuroHIR -> WGSL`)
   - `run_hero3_demo.mjs`: Live 4-target build, VRB2 SHA-256 verification, and bit-exact IEEE-754 parity verifier (`RefEval == Native == N-API .node == Wasm32` + WGSL structural check).

2. **Hero 4 — 5 Real-World 100%-`.vuro` OSS JS/TS Hotspots (`kernels/*.vuro`)**
   - `01_rfc5322_mime_html_sanitizer.vuro`: Production RFC 5322/MIME header & boundary parser (`scan_headers`, `find_body_offset`, `count_mime_parts`) + byte-level zero-XSS HTML email sanitizer (`sanitize_html_into`, `sanitize_html_bytes`) verified against a 15-vector XSS/MIME adversarial corpus (`0` XSS residues).
   - `02_ndjson_csv_filter.vuro`: Streaming RFC 4180 CSV & NDJSON structural validator + numeric threshold filter.
   - `03_commonmark_fence_scanner.vuro`: CommonMark ATX heading, fenced code-block (`` ``` `` / `~~~`), inline code, and link delimiter scanner.
   - `04_spatial_hash_ecs.vuro`: 2D Auto-SoA spatial-hash ECS (`Table<Entity>` + `reduce_sum` + zero-copy `Slice<f32>`/`Slice<u32>` bucket step).
   - `05_utf8_crc32_log_filter.vuro`: Strict RFC 3629 UTF-8 validator + bit-exact IEEE 802.3 CRC32 (`0xCBF43926`) + FNV-1a streaming log filter.

3. **Fair ABBA/BAAB (`N = 16 >= 15`) FFI Curve & Parity Harness (`bench/`)**
   - `js_peers.mjs` / `bun_peer.mjs`: Idiomatic TypedArray JS implementations shared identically by Node.js `v22.14.0` and Bun `1.2.21`.
   - `rust_peer.rs`: Standalone zero-dependency native peer (`rustc -C opt-level=3`).
   - `run_hero34.mjs`: Compiles all 5 `.vuro` kernels via `vuro build`, verifies `0` `extern` declarations, 4-way `RefEval == C11 == Wasm32 == N-API` parity, 15/15 XSS zero-residue proof, and full `256 B` / `8 KB` / `64 KB` ABBA/BAAB curves comparing zero-copy `.node`, materialized JS-object E2E `.node`, `.wasm`, Node.js, Bun, and Rust.

## Honest Build & FFI Attribution

- **Tier C1**: Pure-Rust zero-LLVM Wasm32 emitter (`<= 10 KB` per module, sub-millisecond emit).
- **Tier C2**: ISO C11 + inline Node-API v8 compiled by system `cc -O3` (zero `node-gyp`, `cc -O3` explicitly credited).
- **FFI Crossover**: At `256 B` (`< 1 KB`), N-API call & JS-object marshaling overhead can make materialized E2E calls slower than in-process V8/JSC (`< 1.0x`). At `8 KB` and `64 KB`, zero-copy `Buffer`/`TypedArray` `.node` addons amortize FFI overhead and approach native `rustc -O3` speed.

## Verification

```bash
bash verify/gates/CIO-008.sh
```
