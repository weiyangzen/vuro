<!-- SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception -->
# Vuro v2.0 Open-Source Language & Toolchain Specification

- **Specification Version**: `2.0.0-frozen`
- **Baseline Compatibility**: `Vuro v1.6.0` (`vuro_rt_v1`, `VRB2`, `HitlSignedReceipt@0.3.0`, `VuroHostABI v2`)
- **License**: `Apache-2.0 WITH LLVM-exception`
- **Formal Soundness Reference**: `formal/V20Specs/Vuro2SoundSpec.lean` & `formal/Proofs/Vuro2Sound.lean` (`Vuro2Sound.vuro2_monomorph_async_sound`)

---

## 1. Constitutional Non-Regression & ABI Freeze (`v1.6.0 -> v2.0.0`)

Every valid `Vuro v1.6.0` source module compiles and executes identically under `Vuro v2.0.0` with zero behavioral, memory-layout, or wire-format drift:

1. **`vuro_rt_v1` Runtime ABI (Frozen)**:
   - All Auto-SoA `Table<T>` column buffers are aligned to at least `16` bytes (`SIMD128` / NEON / AVX2 vector alignment) with dense contiguous primitive lanes (`i32`, `i64`, `u32`, `u64`, `u8`, `f32`, `f64`, `bool`, and 8-byte generational `Handle<T>`).
   - Generational `Pool<T>` handles remain 64-bit value pairs `(idx: u32, gen: u32)` with monotonic generation increments on free, guaranteeing Use-After-Free and ABA immunity without tracing GC.
   - Integer arithmetic preserves deterministic checked/wrapping/saturating cast semantics identically across `RefEval`, `Wasm32`, `ISO C11`, and `Native AOT`.
2. **`VRB2` Capability Envelope (Frozen)**:
   - Fixed `112`-byte little-endian header (`magic = "VRB2"`, `version = 2`, `target_isa in {1,2,3,4}`, `flags & ~0x0007 == 0`, `effect_mask & ~0x01ff == 0`, SHA-256 `merkle_root`, SHA-384 `sri_sha384`).
   - Mandatory RFC 8032 Ed25519 + `VEAT` (`52`-byte fixed prefix) capability trailer whenever `VRB_FLAG_CAPABILITY_SIGNED (0x0001)` is set.
3. **`HitlSignedReceipt@0.3.0` Open Seam (Frozen)**:
   - Canonical WIT package `vuro:hitl-signed-receipt@0.3.0` (`platform/open_idls/specs/v0_3/HitlSignedReceipt.wit`) and frozen coexistence with `v0.2.0` and `v0.1.0` remain immutable.
   - Domain separation tags (`vuro.hitl.receipt.v3\0`, `vuro.hitl.receipt.v2\0`) and asymmetric-only signature policy (`symmetric_mac_allowed = false`) remain enforced.
4. **`VuroHostABI v2` Async Reactor ABI (Frozen)**:
   - `ReactorCompletion` remains a `#[repr(C)]` `24`-byte value forwarded across `ShmRing` (`VURO_MSG_REACTOR_COMPLETION = 0x5243_5031`), driven by `kqueue` (macOS/BSD), `io_uring`/`epoll` (Linux), and `IOCP` (Windows).
5. **CLI Target Compatibility (Frozen + Additive)**:
   - All 9 `v1.6.0` targets remain first-class: `wasm`, `vrb`, `js`, `c`, `wgsl`, `glsl`, `ptx`, `node`, `check`.
   - Four additive `v2.0` standalone native machine-code AOT targets are standardized:
     - `--target native-macos-arm64` (`aarch64-apple-darwin`, Mach-O)
     - `--target native-win-x64` (`x86_64-pc-windows-msvc`, PE/COFF)
     - `--target native-linux-x64` (`x86_64-unknown-linux-gnu`, ELF64)
     - `--target native-linux-arm64` (`aarch64-unknown-linux-gnu`, ELF64)

---

## 2. Lexical Structure & Additive Keywords

### 2.1 Frozen `v1.6.0` Keyword Set (18 Keywords)

```text
module  struct  enum    fn      extern  let     mut     inout
if      else    for     in      while   match   return  lease
effect  pre
```

### 2.2 Additive `v2.0.0` Contextual & Reserved Keywords (10 Keywords)

```text
trait   impl    where   type    async   await   scope   use
pub     mod
```

- All `v1.6.0` programs that do not use the 10 new keywords as identifiers parse identically without modification.
- Attributes remain `@shader(workgroup = N)`, `@export("target")`, `@verify(tv | static_only)`, `@fast_math`.
- Comments support `//` line comments and nested `/* ... */` block comments.

---

## 3. Formal `Vuro v2.0` Grammar Extensions (EBNF)

```ebnf
ModuleFile      ::= [ "module" Path ";" ] { UseDecl | Item } ;

UseDecl         ::= [ Visibility ] "use" Path [ "as" Ident ] ";" ;
Visibility      ::= "pub" [ "(" "pkg" ")" ] ;

Item            ::= [ Visibility ] ( StructDef | EnumDef | TraitDef | ImplDef
                                   | FnDef | ExternFnDef | TypeAlias ) ;

TypeParams      ::= "<" TypeParam { "," TypeParam } [ "," ] ">" ;
TypeParam       ::= Ident [ ":" TraitBounds ] ;
TraitBounds     ::= TraitRef { "+" TraitRef } ;
TraitRef        ::= Path [ "<" TypeList ">" ] ;
WhereClause     ::= "where" WherePred { "," WherePred } [ "," ] ;
WherePred       ::= TypeExpr ":" TraitBounds ;

StructDef       ::= "struct" Ident [ TypeParams ] [ WhereClause ]
                    "{" { FieldDef "," } [ FieldDef ] "}" ;
FieldDef        ::= [ Visibility ] Ident ":" TypeExpr ;

EnumDef         ::= "enum" Ident [ TypeParams ] [ WhereClause ]
                    "{" { VariantDef "," } [ VariantDef ] "}" ;
VariantDef      ::= Ident [ "(" TypeList ")" ] ;

TraitDef        ::= "trait" Ident [ TypeParams ] [ ":" TraitBounds ] [ WhereClause ]
                    "{" { TraitItem } "}" ;
TraitItem       ::= "type" Ident [ ":" TraitBounds ] ";"
                  | TraitFnSig ";" ;
TraitFnSig      ::= [ "async" ] "fn" Ident [ TypeParams ] "(" [ ParamList ] ")"
                    [ "->" TypeExpr ] [ EffectClause ] [ WhereClause ] ;

ImplDef         ::= "impl" [ TypeParams ] [ TraitRef "for" ] TypeExpr [ WhereClause ]
                    "{" { ImplItem } "}" ;
ImplItem        ::= "type" Ident "=" TypeExpr ";"
                  | FnDef ;

FnDef           ::= { Attr } [ "async" ] "fn" Ident [ TypeParams ]
                    "(" [ ParamList ] ")" [ "->" TypeExpr ]
                    [ EffectClause ] { PreClause } [ WhereClause ] Block ;

EffectClause    ::= "effect" "(" ( "pure" | "io" | "async" ) ")" ;
PreClause       ::= "pre" "(" Expr ")" ;

TypeExpr        ::= Path [ "<" TypeList ">" ]
                  | TypeExpr "::" Ident
                  | "fn" "(" [ TypeList ] ")" "->" TypeExpr ;

Stmt            ::= LetStmt | AssignStmt | IfStmt | ForStmt | WhileStmt
                  | MatchStmt | ReturnStmt | LeaseStmt | PreStmt
                  | ScopeStmt | ExprStmt ;

ScopeStmt       ::= "scope" [ "(" Ident ")" ] Block ;

Expr            ::= ... (* v1.6.0 expressions *)
                  | "await" Expr
                  | Expr "." "await"
                  | Ident "::" "<" TypeList ">" "(" [ ArgList ] ")"
                  | TypeExpr "::" Ident "(" [ ArgList ] ")" ;
```

---

## 4. Generics, Traits, Coherence & Zero-GC Monomorphization

### 4.1 Constraint-Based Type Inference & Trait Solver

1. **Hindley-Milner + Constraint Unification**:
   - Type variables `?T0, ?T1, ...` arise at generic call sites, struct/enum constructors, and local `let` bindings without explicit annotations.
   - Bidirectional unification resolves type equations (`t1 = t2`), associated type projections (`T::Item -> ConcreteTy`), and trait obligations (`T: Add + Numeric`) simultaneously.
   - Ambiguous unconstrained type variables fail deterministically at compile time with `E_TYPE_AMBIGUOUS`.
2. **Trait Coherence & Orphan Rule**:
   - **Orphan Rule (`E_TRAIT_ORPHAN`)**: An `impl<...> Trait for Target` block is accepted only if either `Trait` or the nominal head constructor of `Target` is defined in the current package.
   - **Non-Overlap Rule (`E_TRAIT_OVERLAP`)**: Two `impl` blocks for the same `Trait` whose target heads unify under alpha-renaming are rejected statically; no ad-hoc specialization ambiguities are permitted.
   - **Associated Types (`E_ASSOC_TYPE_MISSING`)**: Every associated type declared on `Trait` must be concretely bound by every `impl` block and satisfy its declared trait bounds.
3. **Method Resolution**:
   - Method calls `x.m(args)` and trait-qualified calls `Trait::m(x, args)` resolve deterministically at compile time to a unique monomorphized static function symbol (`<impl_ty>__<trait>__<method>__<mangled_args>`).
   - **Zero Vtables & Zero Heap Boxing**: Dynamic trait objects (`dyn Trait`) are intentionally excluded from Vuro `v2.0` hot paths; all trait dispatch compiles to direct static calls with zero runtime indirection or GC allocation.

### 4.2 Bounded Monomorphization (`MAX_MONO_DEPTH = 16`)

1. Monomorphization maintains an active instantiation stack `stack: Vec<(Symbol, Vec<ConcreteTy>)>` and a canonical memoization map `(Symbol, Vec<ConcreteTy>) -> MangledName`.
2. Recursive instantiations that encounter an identical `(Symbol, Vec<ConcreteTy>)` already on the stack reuse the memoized mangled symbol (enabling monomorphic recursion on a fixed concrete type, e.g., `fact::<i32>`).
3. Polymorphic recursion that constructs strictly growing nested type instantiations (`f::<T>` calling `f::<Box2<T>>`) terminates statically as soon as specialization depth exceeds `MAX_MONO_DEPTH = 16`, emitting `E_MONO_DEPTH` with the full instantiation chain.
4. **Formal Preservation (`V2-PLT-01`)**:
   - Every well-typed generic function `f<T: B>` with effect `e` monomorphized at concrete type `tau` satisfying `B` produces a concrete `HirFn` with identical substituted signature, preserved effect `e`, and zero residual type variables.

### 4.3 Polymorphic Auto-SoA `Table<T>` Layout Lowering

1. A generic struct `struct Vec2<T> { x: T, y: T }` or nested `struct Body<T> { pos: Vec2<T>, mass: T }` instantiates into a concrete `HirStruct` (`Vec2__f32`, `Body__f32`) before SoA flattening.
2. `compute_soa_layout` recursively flattens every nested non-recursive struct into contiguous column descriptors aligned to `16` bytes (`vuro_rt_v1` SIMD alignment invariant):
   - Column stride per element equals `col.byte_size` (tightly packed within each column buffer).
   - Each column base address in linear memory / native heap is aligned to `align_up(base, 16)`.
   - Total row width `total_row_bytes` and `max_align` are deterministic across `Wasm32`, `ISO C11`, and `Native AOT`.
3. **Anti-Cartesian Law 1 (Post-Monomorphization)**:
   - Instantiating `Table<T>` where the concrete `T` directly or transitively contains a recursive ADT or non-flat container fails statically with `E_RECURSIVE_IN_TABLE`.

---

## 5. Stackless `async`/`await` & Structured Concurrency

### 5.1 Effect Lattice (`pure <= io <= async`)

The algebraic effect lattice is totally ordered:

```text
pure (rank 0)  <=  io (rank 1)  <=  async (rank 2)
```

- `effect(pure)` functions may only call `effect(pure)` functions.
- `effect(io)` functions may call `effect(pure)` and `effect(io)` functions.
- `async fn` implicitly has `effect(async)` (rank 2) and may invoke `pure`, `io`, and `async` functions and execute `await` expressions.
- Non-`async` functions (`pure` or `io`) cannot contain `await` expressions (`E_AWAIT_OUTSIDE_ASYNC`).

### 5.2 Stackless CFG-to-Enum State-Machine Lowering

Every `async fn f(params...) -> R` lowers at compile time into a concrete, stack-allocated state machine:

```text
enum __Fsm_f {
    State0 { params... },
    State1 { live_across_await_1... },
    ...
    StateK { live_across_await_k... },
    Completed,
    Cancelled,
}
```

1. **Live-Variable Analysis Across Suspension Points**:
   - Only variables live across an `await` boundary are stored in that state variant.
   - Frame size is `size_of(__Fsm_f)`, statically known at compile time (`0` heap allocations per poll step, `0` stackful coroutine stacks).
2. **Poll Contract**:
   - `poll(fsm: &mut __Fsm_f, cx: &mut PollContext) -> Poll<R>` transitions monotonically from `State0` through suspension states to `Completed(R)` or `Cancelled`.
   - Polling a `Completed` or `Cancelled` state machine is idempotent and never re-executes side effects or double-frees owned handles.
3. **Linear Handle Conservation Across `await` & Cancellation**:
   - Every linear resource handle (`SocketHandle`, `FileHandle`, `PoolHandle`, `ChannelTx`, `TimerHandle`) held in a local variable at a suspension point `State_i` is tracked in the state's `live_handles` set.
   - **Normal Resume**: Linear handles remain live across `State_i -> State_{i+1}` until explicitly consumed (closed/moved) or dropped at scope exit; use-after-consume is rejected statically (`E_LINEAR_USE_AFTER_MOVE`), and dropping without consuming or registering drop cleanup fails statically (`E_LINEAR_HANDLE_LEAK`).
   - **Cancellation Path**: When a state machine in `State_i` is cancelled (by parent `scope` cancellation, peer failure, or timeout), the compiler-synthesized `drop_cancel(__Fsm_f)` transitions `State_i -> Cancelled` and deterministically closes/drops every handle in `State_i.live_handles` in strict reverse-acquisition (LIFO) order — guaranteeing `0` leaked handles and `0` double-frees.

### 5.3 Structured Concurrency (`scope { ... }` / `TaskGroup`)

1. Detached orphan background tasks that outlive their lexical parent are disallowed in core `Vuro v2.0`.
2. Every spawned child future lives inside a lexical `scope(g) { ... }` (`TaskGroup`):
   - `g.spawn(future)` binds the child's lifetime strictly within `scope(g)`.
   - Normal exit of `scope(g)` awaits completion of all spawned children.
   - Early cancellation (`g.cancel()`), deadline expiry (`scope_timeout(ms)`), or error propagation cancels all unfinished children, drives their `drop_cancel` handlers, closes all OS descriptors/tokens registered in `NetReactor`, and only then exits the `scope` block.
3. **OS Reactor & Wasm Integration**:
   - Native execution binds directly to `platform/async_net_tls::NetReactor` (`kqueue` on macOS/BSD, `io_uring`/`epoll` on Linux, `IOCP` on Windows) using generational `SocketToken` handles so cancelled/closed sockets can never suffer fd-reuse ABA bugs.
   - Wasm execution drives the identical state-machine `poll` interface through a non-blocking poll-queue / Promise-bridge host table.

---

## 6. Four Anti-Cartesian Exclusion Laws (`v2.0`)

All four exclusion laws are machine-checked in `formal/Proofs/Vuro2Sound.lean` and enforced statically by the compiler pipeline:

| Law | Forbidden Cartesian Combination | Diagnostic Code | Static Guarantee |
|---|---|---|---|
| **Law 1** | `Table<T>` x Recursive ADT (including post-monomorphization `Table<G<Rec>>`) | `E_RECURSIVE_IN_TABLE` | Every `Table<T>` flattens into finite 16B-aligned SoA columns |
| **Law 2** | Lexical `lease(buf)` x `await` suspension point | `E_LEASE_ACROSS_AWAIT` | Zero pinned buffer borrows suspended across yields/cancellation |
| **Law 3** | `@shader` kernel x (`effect(io)` / `async` / `await` / heap alloc) | `E_SHADER_FORBIDDEN_EFFECT` | Every `@shader` is pure, non-suspending, and allocation-free |
| **Law 4** | `SharedSlice<T>` x non-atomic direct store (`sh[i] = v`) | `E_SHARED_NON_ATOMIC_WRITE` | Every shared write uses explicit `atomic_store` / `atomic_add` |

---

## 7. Multi-File Module Graph, `vuro.toml` & Incremental Cache

### 7.1 `vuro.toml` Package Manifest Schema

```toml
[package]
name = "my_app"
version = "0.1.0"
edition = "2026"
license = "Apache-2.0"
entry = "src/main.vuro"

[dependencies]
math_core = { path = "../math_core" }

[build]
target = "wasm"
cache_dir = ".vuro_cache"
```

### 7.2 Module Resolution, Visibility & Cycle Rejection

1. **Import Syntax**: `use pkg::mod_a::sym;` or `use mod_a::mod_b;` resolves against the package root `src/` (mapping `a::b` to `src/a/b.vuro` or `src/a/b/mod.vuro`) and declared `[dependencies]`.
2. **Visibility**:
   - Items are private to their defining module by default.
   - `pub` exports an item to all dependent modules and downstream packages.
   - `pub(pkg)` exports an item across modules within the same package only.
   - Referencing a non-visible symbol emits `E_VISIBILITY_DENIED` with defining module and visibility span.
3. **Acyclic Dependency DAG**:
   - Module imports form a strict Directed Acyclic Graph (topologically sorted in Kahn/DFS postorder).
   - Any cyclic import chain `A -> B -> ... -> A` is rejected statically with `E_IMPORT_CYCLE` reporting the exact minimal cycle path.

### 7.3 Content-Addressed BLAKE3 Incremental Compilation Cache

1. Each module `M` computes two cryptographic BLAKE3-256 digests:
   - `source_hash(M) = BLAKE3(canonical_source_bytes(M))`
   - `interface_hash(M) = BLAKE3(canonical_exported_signatures_and_layouts(M))`
   - `build_key(M) = BLAKE3(compiler_abi_tag || source_hash(M) || sorted(dep_name || interface_hash(dep)))`
2. **Early-Cutoff Invalidation**:
   - Editing a leaf module's function body without altering its exported interface changes `source_hash(M)` while preserving `interface_hash(M)`, so zero downstream modules recompile.
   - Editing an exported signature invalidates only the transitive reverse-dependency cone whose `build_key` changes.
3. **Byte-Exact Determinism**:
   - Incremental rebuild output is guaranteed byte-for-byte identical to a clean cold build (`hash(incremental) == hash(clean)`).

---

## 8. Unified Diagnostics Schema & Open-Source Hygiene

Every compiler diagnostic serializes to deterministic JSON containing `code`, `severity`, `span { file, line, col, start, end }`, `message`, and optional `fix_hint`:

- `E_MONO_DEPTH`: Polymorphic recursion exceeded `MAX_MONO_DEPTH = 16`.
- `E_TRAIT_UNSATISFIED`: Concrete type does not implement required trait bound.
- `E_TRAIT_ORPHAN`: Trait impl violates orphan coherence rule.
- `E_TRAIT_OVERLAP`: Conflicting/overlapping trait implementations.
- `E_ASSOC_TYPE_MISSING`: Missing or mismatched associated type in trait impl.
- `E_RECURSIVE_IN_TABLE`: Anti-Cartesian Law 1 violation.
- `E_LEASE_ACROSS_AWAIT`: Anti-Cartesian Law 2 violation.
- `E_SHADER_FORBIDDEN_EFFECT`: Anti-Cartesian Law 3 violation.
- `E_SHARED_NON_ATOMIC_WRITE`: Anti-Cartesian Law 4 violation.
- `E_AWAIT_OUTSIDE_ASYNC`: `await` used in non-`async` function.
- `E_LINEAR_HANDLE_LEAK`: Linear handle live at exit without close/consume.
- `E_LINEAR_USE_AFTER_MOVE`: Linear handle accessed after consume/cancel.
- `E_IMPORT_CYCLE`: Cyclic module dependency detected.
- `E_VISIBILITY_DENIED`: Access to private or `pub(pkg)` symbol from disallowed scope.

All `Vuro v2.0` compiler crates, formal specs, and runtime libraries strictly follow `Apache-2.0 WITH LLVM-exception` (or compatible permissive licenses: `Apache-2.0`, `MIT`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `CC0-1.0`) with zero `GPL`/`AGPL`/`LGPL` dependencies and zero hardcoded host paths.
