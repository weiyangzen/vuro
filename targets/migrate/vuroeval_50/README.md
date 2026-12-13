<!-- SPDX-License-Identifier: Apache-2.0 -->
# VuroEval-50, Hero 5 Split-Screen Proof & `<4 KB` `docs/llms.txt` (`MIG-013`)

Zero-dependency (Apache-2.0, stdlib Python 3.11 + native `vuro` + `node` + `rustc`) Wave B evaluation suite for **Vuro v1.5**:

1. **`docs/llms.txt`** (`3,985` bytes `< 4,096` bytes): Self-contained AI/LLM quick-reference covering all 18 keywords, bidirectional inference, `Table<T>` Auto-SoA, `Pool<T>`/`Handle<T>`, `Slice<T>`, `Buffer<u8>`, `SharedSlice<T>`, flat ADTs & exhaustive `match`, monomorphized generics, lambda-lifted closures, `reduce_sum`/`reduce_max`, `effect(pure|io)`, lexical `lease(buf)`, `pre(...)`, `@shader`/`@export`/`@verify`, the 4 Anti-Cartesian Exclusion Laws, CLI commands, and 3 live-compiled worked examples.
2. **Hero 5 Split-Screen Showcase (`hero5/`)**: 4 realistic paired bug classes (buggy `.vuro`, fixed `.vuro`, and live Node v22 TypeScript `.mts` counterexamples):
   - Bug 1: Off-by-one `i + 1 <= len` -> `E_BOUNDS_PROVEN_OOB` in `< 1 ms` vs TS/Node silent `NaN`.
   - Bug 2: Mutation/detach under `lease(buf)` -> `E_LEASE_MUTATION_OR_DETACH` in `< 1 ms` vs TS/Node `ArrayBuffer.transfer()` silent `undefined`/`NaN`.
   - Bug 3: Non-atomic `SharedSlice<T>` write -> `E_SHARED_NON_ATOMIC_WRITE` in `< 1 ms` vs TS/Node `SharedArrayBuffer` multi-worker lost updates.
   - Bug 4: 3-hop `effect(pure)` calling `effect(io)` -> `E_TRANSITIVE_IMPURE_CALL` with full call chain in `< 1 ms` vs TS/Node silent side-effect leak.
3. **`VuroEval-50` 50-Task Multi-Language Benchmark (`tasks_50.json` + `eval_harness.py`)**:
   - 5 categories x 10 tasks (`VE-01..VE-50`): `numeric_linear_bounds`, `auto_soa_ecs_sim`, `byte_buffer_parsers`, `flat_adt_generics_closures`, `sandbox_lease_shared_shader`.
   - Every task carries real reference implementations in Vuro, TypeScript, Rust, and Zig + exact oracle outputs verified live across `vuro check --json`, `vuro verify-ir --json`, `vuro run --backend ref`, `vuro build --target wasm` + Node.js `WebAssembly.instantiate`, `vuro build --target wgsl` (`@shader` tasks), Node v22 TypeScript, and `rustc -O`.
4. **Symmetric `pass@3` 4-LLM x 4-Language Harness (`run_vuroeval50.py`)**:
   - Evaluates Claude (`ANTHROPIC_API_KEY`), GPT (`OPENAI_API_KEY`), Gemini (`GEMINI_API_KEY`), and DeepSeek (`DEEPSEEK_API_KEY`) across Vuro, TypeScript, Rust, and Zig with symmetric compiler-feedback loops and unedited append-only JSONL transcripts.
   - **Zero Fabrication Policy**: When API keys are absent, live scores are NEVER invented; the harness records `"live_frontier_llm_runs": "PENDING_API_KEYS"` honestly while `--self-test` verifies all compiler feedback loops and JSONL schema deterministically.

## Quick Commands

```bash
bash verify/gates/MIG-013.sh
python3 targets/migrate/vuroeval_50/hero5/verify_hero5.py
python3 targets/migrate/vuroeval_50/eval_harness.py
python3 targets/migrate/vuroeval_50/run_vuroeval50.py --self-test --out-dir /tmp/vuroeval_st
# When frontier API keys are exported in the environment:
python3 targets/migrate/vuroeval_50/run_vuroeval50.py --live --out-dir /tmp/vuroeval_live
```
