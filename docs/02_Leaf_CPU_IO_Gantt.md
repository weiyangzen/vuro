# 02_Leaf_CPU_IO — Read-Only Gantt Projection

> **READ-ONLY PROJECTION** generated from `docs/02_Leaf_CPU_IO_Blueprint.md` (`blueprint_id: cio`, `sha256: 37c71acade3abc33`).
> Do not edit manually or parse back as authority (b3ehive Law 1).

- Items: **8** | Accepted `[x]`: **6** | Submitted `[_]`: **0** | Open `[ ]`: **2** | Total Est LOC: **25,859**

| Layer | Mark | ID | Title | Est / Budget | Depends On | Oracle |
|:---:|:---:|:---:|---|:---:|---|---|
| `L17` | `[ ]` | `CIO-007` | Hero 2 (`Wave A`) — Equalized 100-Sandbox Isolation Race (Class A In-Process PSS+RSS+VSZ vs Class B OS/Container) & Live Red-Team Suite: benchmark 100 live isolated tenants with strictly separated isolation classes — Class A comparing Tier S1 (untrusted `.vuro` tenant source compiled by trusted `vuroc` AOT into Ring-0 `VirtualCage`), Tier S2 (untrusted third-party `.vrb` `\0asm` in Ring-1 `wasmtime`), Node V8 Isolates, Deno/V8, and Bun reporting PSS + RSS + VSZ; Class B comparing OS-process Seatbelt/seccomp workers vs Docker/Firecracker — plus live 10k-deep JSON bomb, OOM spray, UAF handle-replay, and `!Terminate` preemption red-team (`0/N` escapes) | `3,550 / loc<4400` | `[plt#PLT-001, plt#PLT-007, plt#PLT-031]` | `verify/gates/CIO-007.sh` |
| `L17` | `[ ]` | `CIO-008` | Hero 3 & Hero 4 (`Wave C`) — 1-File 4-Target Zero-`node-gyp` Demo & 5 Real-World 100%-`.vuro` OSS JS/TS Hotspots (Including Production RFC 5322/MIME & Zero-XSS HTML Email Sanitizer `.node` Kernel): 100% written in `.vuro` (zero `extern host fn` cheating, zero Rust `native_fn` stand-ins!) covering (1) production RFC 5322/MIME streaming parser & zero-XSS email HTML sanitizer (`@export(napi)`, zero-copy `Buffer` via `napi_get_typedarray_info` + `lease(buf)`, directly consumable by Node.js/TS mail backends), (2) NDJSON/CSV columnar filter & validator, (3) CommonMark/code-fence scanner, (4) 2D/3D spatial-hash ECS vs idiomatic TypedArray V8/Bun/Rust `-O3`/Zig `ReleaseFast`, and (5) 100%-`.vuro` UTF-8 + CRC32/SipHash log filter — reporting BOTH zero-copy `Buffer` throughput AND full JS-object materialized E2E FFI curves (`<1 KB` vs `>=8 KB` crossover) plus honest Tier C1/C2 build attribution | `4,250 / loc<4800` | `[plt#PLT-001, plt#PLT-007, plt#PLT-030]` | `verify/gates/CIO-008.sh` |
| `L3` | `[x]` | `CIO-001` | Implement zero-copy completion async runtime (`io_uring`/`kqueue`/`IOCP`) + Deterministic Simulation Testing (DST) oracle harness | `3,078 / loc<4000` | `[plt#PLT-001, plt#PLT-003, plt#PLT-007]` | `verify/gates/CIO-001.sh` |
| `L4` | `[x]` | `CIO-002` | Implement compile-time schema-specialized SIMD JSON/HTTP/binary codecs and UTF-8/BLAKE3 scan pipelines (beats V8 on `W3`, `W5`) | `2,732 / loc<3500` | `[CIO-001, plt#PLT-004]` | `verify/gates/CIO-002.sh` |
| `L4` | `[x]` | `CIO-003` | Optimize cold-start binary layout, dead-strip packaging, and 1,000-sandbox RSS density (beats V8 on `W1`, `W2`, `W4`) | `1,718 / loc<2500` | `[plt#PLT-004, plt#PLT-007]` | `verify/gates/CIO-003.sh` |
| `L4` | `[x]` | `CIO-004` | Build zero-copy C-ABI and Wasm Component Model native ecosystem interop layer | `2,640 / loc<3000` | `[CIO-001, plt#PLT-007]` | `verify/gates/CIO-004.sh` |
| `L5` | `[x]` | `CIO-005` | Build zero-copy Node-API (N-API v8) hot-plug bridge (`vuro-napi` `.node` addon) with `ExternalBufferLease` guards & live Node v22/Bun paired ABBA/BAAB speedup verification | `3,950 / loc<4000` | `[CIO-002, CIO-003, CIO-004, plt#PLT-009]` | `verify/gates/CIO-005.sh` |
| `L7` | `[x]` | `CIO-006` | Dogfood Phase 1: compile real `.vuro` `@export(napi)` modules directly to `.node` (retiring hand-written C11 `kernels.c` prototype) + ship single-command multi-tenant `VURO Edge Sandbox Runner` (`vuro serve`) verified live on `sansha-249` | `3,941 / loc<4500` | `[CIO-005, plt#PLT-011, plt#PLT-012, plt#PLT-013]` | `verify/gates/CIO-006.sh` |

```mermaid
flowchart LR
    CIO_001["CIO-001 [x]"]
    CIO_002["CIO-002 [x]"]
    CIO_003["CIO-003 [x]"]
    CIO_004["CIO-004 [x]"]
    CIO_005["CIO-005 [x]"]
    CIO_006["CIO-006 [x]"]
    CIO_007["CIO-007 [ ]"]
    CIO_008["CIO-008 [ ]"]
    CIO_001 --> CIO_002
    CIO_001 --> CIO_004
    CIO_002 --> CIO_005
    CIO_003 --> CIO_005
    CIO_004 --> CIO_005
    CIO_005 --> CIO_006
```
