# 01_PLT_Vuro2_Core — Read-Only Gantt Projection

> **READ-ONLY PROJECTION** generated from `docs/blueprints_v2/01_PLT_Vuro2_Core_Blueprint.md` (`blueprint_id: PLT_Vuro2_Core`, `sha256: 8d0ed82cf2e4556f`).
> Do not edit manually or parse back as authority (b3ehive Law 1).

- Items: **4** | Accepted `[x]`: **4** | Submitted `[_]`: **0** | Open `[ ]`: **0** | Total Est LOC: **15,300**

| Layer | Mark | ID | Title | Est / Budget | Depends On | Oracle |
|:---:|:---:|:---:|---|:---:|---|---|
| `L1` | `[x]` | `V2-PLT-01` | Lean 4.34 Formal Soundness for Monomorphization & Linear Ownership Across `await` (`formal/V20Specs/Vuro2SoundSpec.lean` + `formal/Proofs/Vuro2Sound.lean`): machine-proves (`0 sorry`, external `leanchecker`, standard axiom allowlist only) that (1) compile-time trait/generic monomorphization preserves static typing and effect sets (`monomorph_preserves_types_and_effects`), (2) stackless `async` state-machine transformation preserves linear handle affine/consume invariants across suspension points (`await_preserves_linear_handles` — zero double-free or leaked handle on cancellation!), and (3) `v1.6.0` subset embedding is conservative (`v16_compat_embedding_sound`). Gate PASS runs `lake build` (`0` warnings) + `b3ehive verify-lean oracle lean:Vuro2Sound.vuro2_monomorph_async_sound`. | `2,850 / loc<3800` | `[Vuro_V2_Master#V2-M-01]` | `lean:Vuro2Sound.vuro2_monomorph_async_sound` |
| `L1` | `[x]` | `V2-PLT-02` | Generics Monomorphization, Trait/Constraint Solver & Polymorphic SoA `Table<T>` HIR: extends `platform/vuro_v15_unified` with type parameters `<T: Trait>`, associated types, deterministic trait coherence (orphan rule), compile-time monomorphization producing zero-GC concrete HIR specializations (`0` vtables/heap boxing in hot paths), and polymorphic `Table<T>` SoA layout generation. Gate PASS compiles 40 generic/trait/SoA test programs to Wasm & C11 verifying identical runtime outputs, `0` heap allocations in monomorphized tight loops, and rejection of 20 incoherent/unsatisfied-bound negative tests. | `4,250 / loc<4800` | `[V2-PLT-01]` | `verify/gates/V2-PLT-02.sh` |
| `L2` | `[x]` | `V2-PLT-03` | Native Stackless `async`/`await` State-Machine Lowering & Structured Concurrency Runtime: lowers `async fn` and `await` expressions in HIR into deterministic zero-heap enum state machines checked by `linear_contract_checker` across every suspension boundary (proving linear handles are dropped/cancelled cleanly on `TaskGroup` cancellation or timeout!), and wires polling directly into `platform/async_net_tls` (`kqueue` macOS / `IOCP` Windows / `io_uring`+`epoll` Linux) plus Wasm Promise/WASI-poll bridge. Gate PASS runs 500 concurrent TCP/timer/channel tasks with mid-flight cancellation verifying `0` leaked linear handles, `0` heap allocations per poll step, and parity between native reactor and Wasm. | `4,350 / loc<4800` | `[V2-PLT-02]` | `verify/gates/V2-PLT-03.sh` |
| `L2` | `[x]` | `V2-PLT-04` | Multi-File Module Graph, `vuro.toml` Manifest Resolver & Content-Addressed Incremental Compilation Cache: replaces single-file compilation assumptions with a full DAG module loader (`use pkg::mod::sym;`), visibility rules (`pub`/`pub(pkg)`), cycle rejection, and content-addressed BLAKE3 incremental HIR/monomorphization disk cache (`~/.cache/vuro/build/`). Gate PASS compiles a 50-module generic+async workspace cold in `< 150 ms` and single-leaf edit incrementally in `< 20 ms` P95 with byte-identical output vs clean build. | `3,850 / loc<4600` | `[V2-PLT-02, V2-PLT-03]` | `verify/gates/V2-PLT-04.sh` |

```mermaid
flowchart LR
    V2_PLT_01["V2-PLT-01 [x]"]
    V2_PLT_02["V2-PLT-02 [x]"]
    V2_PLT_03["V2-PLT-03 [x]"]
    V2_PLT_04["V2-PLT-04 [x]"]
    V2_PLT_01 --> V2_PLT_02
    V2_PLT_02 --> V2_PLT_03
    V2_PLT_02 --> V2_PLT_04
    V2_PLT_03 --> V2_PLT_04
```
