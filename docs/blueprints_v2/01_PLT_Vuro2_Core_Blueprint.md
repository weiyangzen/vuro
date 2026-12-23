# Platform: Vuro v2.0 Formal Language Core, Generics, Stackless Async & Incremental Compiler (`PLT_Vuro2_Core`)

```yaml
blueprint_id: PLT_Vuro2_Core
role: platform
same_name_gantt: docs/blueprints_v2/01_PLT_Vuro2_Core_Gantt.md
stable_id_pattern: "^V2-PLT-[0-9]{2}$"
revision: b3ehive-v3.3-v2_0
budget_enforcement: empirical
```

## Purpose

Upgrades `platform/vuro_v15_unified`, `platform/linear_contract_checker`, and `platform/async_net_tls` into Vuro `v2.0`'s formally verified, zero-GC polymorphic & stackless-async compiler platform — preserving 100% `v1.6.0` compatibility.

## Checklist

### L1 — Lean 4.34 Formal Soundness & Monomorphized Generics/Traits

- [ ] [V2-PLT-01] Lean 4.34 Formal Soundness for Monomorphization & Linear Ownership Across `await` (`formal/V20Specs/Vuro2SoundSpec.lean` + `formal/Proofs/Vuro2Sound.lean`): machine-proves (`0 sorry`, external `leanchecker`, standard axiom allowlist only) that (1) compile-time trait/generic monomorphization preserves static typing and effect sets (`monomorph_preserves_types_and_effects`), (2) stackless `async` state-machine transformation preserves linear handle affine/consume invariants across suspension points (`await_preserves_linear_handles` — zero double-free or leaked handle on cancellation!), and (3) `v1.6.0` subset embedding is conservative (`v16_compat_embedding_sound`). Gate PASS runs `lake build` (`0` warnings) + `b3ehive verify-lean oracle lean:Vuro2Sound.vuro2_monomorph_async_sound`.
  - layer: L1
  - depends_on: [Vuro_V2_Master#V2-M-01]
  - owned_paths: formal/V20Specs/Vuro2SoundSpec.lean, formal/Proofs/Vuro2Sound.lean, verify/gates/V2-PLT-01.sh
  - oracle: lean:Vuro2Sound.vuro2_monomorph_async_sound
  - tier: T2
  - budget: loc<3800
  - est_loc: 2850
  - estimate_basis: 850 retained (extends existing formal/Specs/HandleSafety & EffectSoundness) + 2,000 new (monomorphization + stackless await suspension linear-state proofs)
  - capability: vuro2_lean4_generics_async_formal_soundness
  - canon: [C-VURO2-FORMAL, C-VURO-V16]

- [ ] [V2-PLT-02] Generics Monomorphization, Trait/Constraint Solver & Polymorphic SoA `Table<T>` HIR: extends `platform/vuro_v15_unified` with type parameters `<T: Trait>`, associated types, deterministic trait coherence (orphan rule), compile-time monomorphization producing zero-GC concrete HIR specializations (`0` vtables/heap boxing in hot paths), and polymorphic `Table<T>` SoA layout generation. Gate PASS compiles 40 generic/trait/SoA test programs to Wasm & C11 verifying identical runtime outputs, `0` heap allocations in monomorphized tight loops, and rejection of 20 incoherent/unsatisfied-bound negative tests.
  - layer: L1
  - depends_on: [V2-PLT-01]
  - owned_paths: platform/vuro_v20_generics/, verify/gates/V2-PLT-02.sh
  - oracle: verify/gates/V2-PLT-02.sh
  - tier: T3
  - budget: loc<4800
  - est_loc: 4250
  - estimate_basis: 1,650 retained (vuro_v15_unified type/HIR core hooks) + 2,600 new (constraint solver, orphan check, monomorphizer & polymorphic SoA Table<T> lowering)
  - capability: vuro2_generics_traits_monomorphization_hir
  - canon: [C-VURO2-FORMAL, C-VURO-V16]

### L2 — Stackless `async`/`await` Lowering & Multi-File Incremental Compiler

- [ ] [V2-PLT-03] Native Stackless `async`/`await` State-Machine Lowering & Structured Concurrency Runtime: lowers `async fn` and `await` expressions in HIR into deterministic zero-heap enum state machines checked by `linear_contract_checker` across every suspension boundary (proving linear handles are dropped/cancelled cleanly on `TaskGroup` cancellation or timeout!), and wires polling directly into `platform/async_net_tls` (`kqueue` macOS / `IOCP` Windows / `io_uring`+`epoll` Linux) plus Wasm Promise/WASI-poll bridge. Gate PASS runs 500 concurrent TCP/timer/channel tasks with mid-flight cancellation verifying `0` leaked linear handles, `0` heap allocations per poll step, and parity between native reactor and Wasm.
  - layer: L2
  - depends_on: [V2-PLT-02]
  - owned_paths: platform/vuro_v20_async/, verify/gates/V2-PLT-03.sh
  - oracle: verify/gates/V2-PLT-03.sh
  - tier: T3
  - budget: loc<4800
  - est_loc: 4350
  - estimate_basis: 1,950 retained (async_net_tls reactor & linear_contract_checker hooks) + 2,400 new (stackless coroutine FSM lowering, drop-on-cancel & TaskGroup structured concurrency)
  - capability: vuro2_structured_async_await_statemachine
  - canon: [C-VURO2-FORMAL, C-VURO-V16]

- [ ] [V2-PLT-04] Multi-File Module Graph, `vuro.toml` Manifest Resolver & Content-Addressed Incremental Compilation Cache: replaces single-file compilation assumptions with a full DAG module loader (`use pkg::mod::sym;`), visibility rules (`pub`/`pub(pkg)`), cycle rejection, and content-addressed BLAKE3 incremental HIR/monomorphization disk cache (`~/.cache/vuro/build/`). Gate PASS compiles a 50-module generic+async workspace cold in `< 150 ms` and single-leaf edit incrementally in `< 20 ms` P95 with byte-identical output vs clean build.
  - layer: L2
  - depends_on: [V2-PLT-02, V2-PLT-03]
  - owned_paths: platform/vuro_v20_modules_incr/, verify/gates/V2-PLT-04.sh
  - oracle: verify/gates/V2-PLT-04.sh
  - tier: T3
  - budget: loc<4600
  - est_loc: 3850
  - estimate_basis: 950 retained (vuro_v15_unified CLI/frontend driver) + 2,900 new (multi-file resolver, visibility checker, BLAKE3 incremental cache & byte-identical rebuild gate)
  - capability: vuro2_multifile_incremental_package_compiler
  - canon: [C-VURO-V16, C-OPEN-LICENSE]
