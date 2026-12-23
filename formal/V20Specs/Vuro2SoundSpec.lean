import Specs.EffectSoundness
import Specs.HandleSafety

/-!
SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception

# Vuro v2.0 Formal Soundness Specification (`V2-PLT-01`)

Pure Lean 4.34 (`Init`-only + existing `Specs.EffectSoundness` and `Specs.HandleSafety`)
formal specification for Vuro v2.0 covering:
1. Generics & Trait Monomorphization Type, Effect, and SoA Layout Preservation
2. Stackless `async`/`await` State-Machine Linear Ownership Conservation (Resume + Cancellation)
3. Conservative `v1.6.0` Subset Embedding Soundness
4. All Four `v2.0` Anti-Cartesian Exclusion Laws
-/

namespace V20Specs.Vuro2SoundSpec

open Specs.EffectSoundness
open Specs.HandleSafety

/-! ## 1. Polymorphic & Ground Types, Traits, and Auto-SoA Flattening -/

inductive PrimTy where
  | i32 | i64 | u32 | u64 | u8 | f32 | f64 | bool | void
  deriving DecidableEq, Repr

abbrev TyVar := Nat
abbrev TyId := Nat
abbrev TraitId := Nat
abbrev VarId := Nat
abbrev HandleId := Nat

/-- Polymorphic Vuro v2.0 types (may contain type variables). -/
inductive V2Ty where
  | prim        : PrimTy → V2Ty
  | tyVar       : TyVar → V2Ty
  | handle      : TyId → V2Ty
  | structRef   : TyId → List V2Ty → V2Ty
  | enumRef     : TyId → List V2Ty → V2Ty
  | table       : V2Ty → V2Ty
  | pool        : V2Ty → V2Ty
  | slice       : V2Ty → V2Ty
  | buffer      : V2Ty
  | sharedSlice : V2Ty → V2Ty

/-- Ground monomorphized Vuro v2.0 types (structurally free of `tyVar`). -/
inductive MonoTy where
  | prim        : PrimTy → MonoTy
  | handle      : TyId → MonoTy
  | structRef   : TyId → List MonoTy → MonoTy
  | enumRef     : TyId → List MonoTy → MonoTy
  | table       : MonoTy → MonoTy
  | pool        : MonoTy → MonoTy
  | slice       : MonoTy → MonoTy
  | buffer      : MonoTy
  | sharedSlice : MonoTy → MonoTy

/-- Total ground substitution mapping polymorphic types to ground monomorphic types. -/
def substTy (σ : TyVar → MonoTy) : V2Ty → MonoTy
  | .prim p            => .prim p
  | .tyVar v           => σ v
  | .handle id         => .handle id
  | .structRef id args => .structRef id (args.map (substTy σ))
  | .enumRef id args   => .enumRef id (args.map (substTy σ))
  | .table t           => .table (substTy σ t)
  | .pool t            => .pool (substTy σ t)
  | .slice t           => .slice (substTy σ t)
  | .buffer            => .buffer
  | .sharedSlice t     => .sharedSlice (substTy σ t)

/-- Embed a ground type back into `V2Ty` (exact injection of `v1.6.0` monomorphic types). -/
def embedMonoTy : MonoTy → V2Ty
  | .prim p            => .prim p
  | .handle id         => .handle id
  | .structRef id args => .structRef id (args.map embedMonoTy)
  | .enumRef id args   => .enumRef id (args.map embedMonoTy)
  | .table t           => .table (embedMonoTy t)
  | .pool t            => .pool (embedMonoTy t)
  | .slice t           => .slice (embedMonoTy t)
  | .buffer            => .buffer
  | .sharedSlice t     => .sharedSlice (embedMonoTy t)

/-- Predicate asserting a `V2Ty` contains no type variables (`v1.6.0` monomorphic subset). -/
def IsGroundTy : V2Ty → Prop
  | .prim _            => True
  | .tyVar _           => False
  | .handle _          => True
  | .structRef _ args  => ∀ t ∈ args, IsGroundTy t
  | .enumRef _ args    => ∀ t ∈ args, IsGroundTy t
  | .table t           => IsGroundTy t
  | .pool t            => IsGroundTy t
  | .slice t           => IsGroundTy t
  | .buffer            => True
  | .sharedSlice t     => IsGroundTy t

/-- Trait bound `v : tr` requiring `σ v` to implement trait `tr`. -/
structure TraitBound where
  tvar  : TyVar
  trait : TraitId
  deriving DecidableEq, Repr

/-- Trait implementation witness environment: `tenv tr m = true` iff `impl tr for m` exists. -/
abbrev TraitEnv := TraitId → MonoTy → Bool

/-- A substitution satisfies a bound list when every bound holds in `tenv`. -/
def SatisfiesBounds (tenv : TraitEnv) (σ : TyVar → MonoTy) (bs : List TraitBound) : Prop :=
  ∀ b ∈ bs, tenv b.trait (σ b.tvar) = true

/-- Ground type definitions for SoA layout verification (flat struct, flat ADT, recursive ADT). -/
inductive MonoTypeDef where
  | flatStruct   : List MonoTy → MonoTypeDef
  | flatAdt      : List (List MonoTy) → MonoTypeDef
  | recursiveAdt : TyId → List (List MonoTy) → MonoTypeDef

abbrev MonoTyEnv := TyId → List MonoTy → Option MonoTypeDef

/-- Polymorphic struct definition before monomorphization. -/
structure PolyStructDef where
  fields : List V2Ty

/-- Alignment-aware primitive byte size under frozen `vuro_rt_v1` ABI. -/
def primByteSize : PrimTy → Nat
  | .u8 | .bool         => 1
  | .i32 | .u32 | .f32  => 4
  | .i64 | .u64 | .f64  => 8
  | .void               => 0

/-- 16-byte SIMD column alignment helper (`vuro_rt_v1` invariant). -/
def align16 (n : Nat) : Nat :=
  ((n + 15) / 16) * 16

mutual
  /-- Inductive Auto-SoA flattening relation on ground monomorphized types (`MonoFlatCols`). -/
  inductive MonoFlatCols (env : MonoTyEnv) : MonoTy → Nat → Prop where
    | prim (p : PrimTy) : MonoFlatCols env (.prim p) 1
    | handle (id : TyId) : MonoFlatCols env (.handle id) 1
    | flatStruct (id : TyId) (args : List MonoTy) (fields : List MonoTy) (n : Nat)
        (hdef : env id args = some (.flatStruct fields))
        (hfields : MonoFlatListCols env fields n) :
        MonoFlatCols env (.structRef id args) n
    | flatAdt (id : TyId) (args : List MonoTy) (variants : List (List MonoTy))
        (hdef : env id args = some (.flatAdt variants))
        (hvars : MonoFlatVariants env variants) :
        MonoFlatCols env (.enumRef id args) 1

  inductive MonoFlatListCols (env : MonoTyEnv) : List MonoTy → Nat → Prop where
    | nil : MonoFlatListCols env [] 0
    | cons (t : MonoTy) (ts : List MonoTy) (n m : Nat)
        (ht : MonoFlatCols env t n) (hts : MonoFlatListCols env ts m) :
        MonoFlatListCols env (t :: ts) (n + m)

  inductive MonoFlatVariants (env : MonoTyEnv) : List (List MonoTy) → Prop where
    | nil : MonoFlatVariants env []
    | cons (v : List MonoTy) (vs : List (List MonoTy)) (n : Nat)
        (hv : MonoFlatListCols env v n) (hvs : MonoFlatVariants env vs) :
        MonoFlatVariants env (v :: vs)
end

mutual
  /-- Holds when a ground type directly or transitively contains a recursive ADT. -/
  inductive MonoContainsRecAdt (env : MonoTyEnv) : MonoTy → Prop where
    | direct (id selfId : TyId) (args : List MonoTy) (variants : List (List MonoTy))
        (hdef : env id args = some (.recursiveAdt selfId variants)) :
        MonoContainsRecAdt env (.enumRef id args)
    | inStruct (id : TyId) (args : List MonoTy) (fields : List MonoTy)
        (hdef : env id args = some (.flatStruct fields))
        (hmem : MonoListContainsRecAdt env fields) :
        MonoContainsRecAdt env (.structRef id args)
    | inFlatAdt (id : TyId) (args : List MonoTy) (variants : List (List MonoTy))
        (hdef : env id args = some (.flatAdt variants))
        (hmem : MonoVariantsContainRecAdt env variants) :
        MonoContainsRecAdt env (.enumRef id args)

  inductive MonoListContainsRecAdt (env : MonoTyEnv) : List MonoTy → Prop where
    | head (t : MonoTy) (ts : List MonoTy) (ht : MonoContainsRecAdt env t) :
        MonoListContainsRecAdt env (t :: ts)
    | tail (t : MonoTy) (ts : List MonoTy) (hts : MonoListContainsRecAdt env ts) :
        MonoListContainsRecAdt env (t :: ts)

  inductive MonoVariantsContainRecAdt (env : MonoTyEnv) : List (List MonoTy) → Prop where
    | head (v : List MonoTy) (vs : List (List MonoTy)) (hv : MonoListContainsRecAdt env v) :
        MonoVariantsContainRecAdt env (v :: vs)
    | tail (v : List MonoTy) (vs : List (List MonoTy)) (hvs : MonoVariantsContainRecAdt env vs) :
        MonoVariantsContainRecAdt env (v :: vs)
end

/-- Polymorphic flat-struct flattening predicate parameterized by a bound-safe substitution. -/
def PolyStructFlat (env : MonoTyEnv) (id : TyId) (ps : PolyStructDef) (σ : TyVar → MonoTy)
    (args : List MonoTy) : Prop :=
  env id args = some (.flatStruct (ps.fields.map (substTy σ)))

/-! ## 2. Polymorphic & Monomorphic Expressions, Effects, and Anti-Cartesian Laws -/

inductive SharedWriteOp where
  | atomicAdd
  | atomicStore
  | nonAtomicStore
  deriving DecidableEq, Repr

/-- Polymorphic Vuro v2.0 core IR expressions/statements. -/
inductive PolyExpr where
  | nop
  | litPrim     : PrimTy → PolyExpr
  | var         : VarId → PolyExpr
  | traitMethod : TraitId → TyVar → PolyExpr → V2Ty → PolyExpr
  | ioCall      : PolyExpr
  | heapAlloc   : V2Ty → PolyExpr
  | awaitExpr   : PolyExpr → PolyExpr
  | sharedWrite : SharedWriteOp → PolyExpr
  | lease       : Nat → PolyExpr → PolyExpr
  | seq         : PolyExpr → PolyExpr → PolyExpr
  | branch      : PolyExpr → PolyExpr → PolyExpr
  | loop        : PolyExpr → PolyExpr
  | tableOp     : V2Ty → PolyExpr

/-- Monomorphized concrete Vuro v2.0 HIR expressions/statements (zero type variables, zero vtables). -/
inductive MonoExpr where
  | nop
  | litPrim          : PrimTy → MonoExpr
  | var              : VarId → MonoExpr
  | directStaticCall : TraitId → MonoTy → MonoExpr → MonoTy → MonoExpr
  | ioCall           : MonoExpr
  | heapAlloc        : MonoTy → MonoExpr
  | awaitExpr        : MonoExpr → MonoExpr
  | sharedWrite      : SharedWriteOp → MonoExpr
  | lease            : Nat → MonoExpr → MonoExpr
  | seq              : MonoExpr → MonoExpr → MonoExpr
  | branch           : MonoExpr → MonoExpr → MonoExpr
  | loop             : MonoExpr → MonoExpr
  | tableOp          : MonoTy → MonoExpr

/-- Compile-time monomorphization lowering from `PolyExpr` to zero-GC `MonoExpr`. -/
def monomorphExpr (σ : TyVar → MonoTy) : PolyExpr → MonoExpr
  | .nop                       => .nop
  | .litPrim p                 => .litPrim p
  | .var x                     => .var x
  | .traitMethod tr tv arg ret => .directStaticCall tr (σ tv) (monomorphExpr σ arg) (substTy σ ret)
  | .ioCall                    => .ioCall
  | .heapAlloc t               => .heapAlloc (substTy σ t)
  | .awaitExpr e               => .awaitExpr (monomorphExpr σ e)
  | .sharedWrite op            => .sharedWrite op
  | .lease buf body            => .lease buf (monomorphExpr σ body)
  | .seq e1 e2                 => .seq (monomorphExpr σ e1) (monomorphExpr σ e2)
  | .branch e1 e2              => .branch (monomorphExpr σ e1) (monomorphExpr σ e2)
  | .loop b                    => .loop (monomorphExpr σ b)
  | .tableOp t                 => .tableOp (substTy σ t)

abbrev PolyCtx := VarId → Option V2Ty
abbrev MonoCtx := VarId → Option MonoTy

def monomorphCtx (σ : TyVar → MonoTy) (Γ : PolyCtx) : MonoCtx :=
  fun x => (Γ x).map (substTy σ)

/-- Typing & Anti-Cartesian judgment for polymorphic Vuro v2.0 expressions. -/
inductive PolyWT (bs : List TraitBound) (Γ : PolyCtx) :
    Bool → Effect → Bool → PolyExpr → V2Ty → Prop where
  | nop {l e sh} : PolyWT bs Γ l e sh .nop (.prim .void)
  | litPrim {l e sh} (p : PrimTy) : PolyWT bs Γ l e sh (.litPrim p) (.prim p)
  | var {l e sh} (x : VarId) (t : V2Ty) (hx : Γ x = some t) :
      PolyWT bs Γ l e sh (.var x) t
  | traitMethod {l e sh} (tr : TraitId) (tv : TyVar) (arg : PolyExpr) (ret : V2Ty)
      (hbound : ⟨tv, tr⟩ ∈ bs)
      (harg : PolyWT bs Γ l e sh arg (.tyVar tv)) :
      PolyWT bs Γ l e sh (.traitMethod tr tv arg ret) ret
  | ioCall {l e} (he : Effect.le .io e) :
      PolyWT bs Γ l e false .ioCall (.prim .void)
  | heapAlloc {l e} (t : V2Ty) :
      PolyWT bs Γ l e false (.heapAlloc t) (.pool t)
  | awaitExpr {e} (he : Effect.le .async e) (body : PolyExpr) (t : V2Ty)
      (hbody : PolyWT bs Γ false e false body t) :
      PolyWT bs Γ false e false (.awaitExpr body) t
  | sharedWrite {l e sh op} (hatomic : op = .atomicAdd ∨ op = .atomicStore) :
      PolyWT bs Γ l e sh (.sharedWrite op) (.prim .void)
  | lease {l e sh buf body t}
      (hbody : PolyWT bs Γ true e sh body t) :
      PolyWT bs Γ l e sh (.lease buf body) t
  | seq {l e sh e1 e2 t1 t2}
      (h1 : PolyWT bs Γ l e sh e1 t1)
      (h2 : PolyWT bs Γ l e sh e2 t2) :
      PolyWT bs Γ l e sh (.seq e1 e2) t2
  | branch {l e sh e1 e2 t}
      (h1 : PolyWT bs Γ l e sh e1 t)
      (h2 : PolyWT bs Γ l e sh e2 t) :
      PolyWT bs Γ l e sh (.branch e1 e2) t
  | loop {l e sh b t}
      (hb : PolyWT bs Γ l e sh b t) :
      PolyWT bs Γ l e sh (.loop b) (.prim .void)
  | tableOp {l e sh} (t : V2Ty) :
      PolyWT bs Γ l e sh (.tableOp t) (.table t)

/-- Typing & Anti-Cartesian judgment for monomorphized ground HIR expressions. -/
inductive MonoWT (tenv : TraitEnv) (Γ : MonoCtx) :
    Bool → Effect → Bool → MonoExpr → MonoTy → Prop where
  | nop {l e sh} : MonoWT tenv Γ l e sh .nop (.prim .void)
  | litPrim {l e sh} (p : PrimTy) : MonoWT tenv Γ l e sh (.litPrim p) (.prim p)
  | var {l e sh} (x : VarId) (t : MonoTy) (hx : Γ x = some t) :
      MonoWT tenv Γ l e sh (.var x) t
  | directStaticCall {l e sh} (tr : TraitId) (m : MonoTy) (arg : MonoExpr) (ret : MonoTy)
      (himpl : tenv tr m = true)
      (harg : MonoWT tenv Γ l e sh arg m) :
      MonoWT tenv Γ l e sh (.directStaticCall tr m arg ret) ret
  | ioCall {l e} (he : Effect.le .io e) :
      MonoWT tenv Γ l e false .ioCall (.prim .void)
  | heapAlloc {l e} (t : MonoTy) :
      MonoWT tenv Γ l e false (.heapAlloc t) (.pool t)
  | awaitExpr {e} (he : Effect.le .async e) (body : MonoExpr) (t : MonoTy)
      (hbody : MonoWT tenv Γ false e false body t) :
      MonoWT tenv Γ false e false (.awaitExpr body) t
  | sharedWrite {l e sh op} (hatomic : op = .atomicAdd ∨ op = .atomicStore) :
      MonoWT tenv Γ l e sh (.sharedWrite op) (.prim .void)
  | lease {l e sh buf body t}
      (hbody : MonoWT tenv Γ true e sh body t) :
      MonoWT tenv Γ l e sh (.lease buf body) t
  | seq {l e sh e1 e2 t1 t2}
      (h1 : MonoWT tenv Γ l e sh e1 t1)
      (h2 : MonoWT tenv Γ l e sh e2 t2) :
      MonoWT tenv Γ l e sh (.seq e1 e2) t2
  | branch {l e sh e1 e2 t}
      (h1 : MonoWT tenv Γ l e sh e1 t)
      (h2 : MonoWT tenv Γ l e sh e2 t) :
      MonoWT tenv Γ l e sh (.branch e1 e2) t
  | loop {l e sh b t}
      (hb : MonoWT tenv Γ l e sh b t) :
      MonoWT tenv Γ l e sh (.loop b) (.prim .void)
  | tableOp {l e sh} (t : MonoTy) :
      MonoWT tenv Γ l e sh (.tableOp t) (.table t)

/-- Monomorphic function definition with Anti-Cartesian shader/effect invariant. -/
structure MonoFn where
  isShader : Bool
  effect   : Effect
  body     : MonoExpr
  retTy    : MonoTy

structure WellFormedMonoFn (tenv : TraitEnv) (Γ : MonoCtx) (f : MonoFn) : Prop where
  shader_pure : f.isShader = true → f.effect = .pure
  body_wt     : MonoWT tenv Γ false f.effect f.isShader f.body f.retTy

/-- Well-typed ground `Table<T>` requires finite Auto-SoA flattening. -/
inductive WellTypedMonoTable (env : MonoTyEnv) : MonoTy → Prop where
  | mk (t : MonoTy) (n : Nat) (hflat : MonoFlatCols env t n) : WellTypedMonoTable env t

/-! ### Anti-Cartesian Structural Predicates on Ground HIR -/

def MonoNoAwait : MonoExpr → Prop
  | .awaitExpr _                  => False
  | .directStaticCall _ _ arg _   => MonoNoAwait arg
  | .lease _ b | .loop b          => MonoNoAwait b
  | .seq e1 e2 | .branch e1 e2    => MonoNoAwait e1 ∧ MonoNoAwait e2
  | _                             => True

def MonoNoIo : MonoExpr → Prop
  | .ioCall                       => False
  | .directStaticCall _ _ arg _   => MonoNoIo arg
  | .awaitExpr b                  => MonoNoIo b
  | .lease _ b | .loop b          => MonoNoIo b
  | .seq e1 e2 | .branch e1 e2    => MonoNoIo e1 ∧ MonoNoIo e2
  | _                             => True

def MonoNoHeapAlloc : MonoExpr → Prop
  | .heapAlloc _                  => False
  | .directStaticCall _ _ arg _   => MonoNoHeapAlloc arg
  | .awaitExpr b                  => MonoNoHeapAlloc b
  | .lease _ b | .loop b          => MonoNoHeapAlloc b
  | .seq e1 e2 | .branch e1 e2    => MonoNoHeapAlloc e1 ∧ MonoNoHeapAlloc e2
  | _                             => True

def MonoNoLeaseCrossesAwait : MonoExpr → Prop
  | .lease _ b                    => MonoNoAwait b ∧ MonoNoLeaseCrossesAwait b
  | .directStaticCall _ _ arg _   => MonoNoLeaseCrossesAwait arg
  | .awaitExpr b                  => MonoNoLeaseCrossesAwait b
  | .loop b                       => MonoNoLeaseCrossesAwait b
  | .seq e1 e2 | .branch e1 e2    => MonoNoLeaseCrossesAwait e1 ∧ MonoNoLeaseCrossesAwait e2
  | _                             => True

def MonoAllSharedAtomic : MonoExpr → Prop
  | .sharedWrite op               => op = .atomicAdd ∨ op = .atomicStore
  | .directStaticCall _ _ arg _   => MonoAllSharedAtomic arg
  | .awaitExpr b                  => MonoAllSharedAtomic b
  | .lease _ b | .loop b          => MonoAllSharedAtomic b
  | .seq e1 e2 | .branch e1 e2    => MonoAllSharedAtomic e1 ∧ MonoAllSharedAtomic e2
  | _                             => True

/-! ## 3. Stackless `async`/`await` State Machine & Linear Handle Conservation -/

/-- Exact ownership lifecycle of a linear resource handle (socket, file, timer, pool token). -/
inductive HandleLifecycle where
  | unallocated
  | live
  | consumed
  | droppedOnCancel
  deriving DecidableEq, Repr

abbrev HandleStore := HandleId → HandleLifecycle

def updateHandle (st : HandleStore) (h : HandleId) (lc : HandleLifecycle) : HandleStore :=
  fun id => if id = h then lc else st id

/-- Primitive linear-resource step inside an `async fn` CFG. -/
inductive AsyncOp where
  | acquire (h : HandleId)
  | useLive (h : HandleId)
  | consume (h : HandleId)
  | pureWork
  | suspend (capturedLive : List HandleId)
  deriving DecidableEq, Repr

/-- Stackless enum state machine state generated by the `async fn` lowering pass. -/
inductive FsmPhase where
  | active    (pc : Nat) (liveHandles : List HandleId)
  | completed
  | cancelled
  deriving DecidableEq, Repr

/-- Static linear typing relation over an `async fn` op stream tracking exact live handles. -/
inductive LinearAsyncWT : List HandleId → List AsyncOp → List HandleId → Prop where
  | nil (live : List HandleId) : LinearAsyncWT live [] live
  | acquire (h : HandleId) (live out : List HandleId) (ops : List AsyncOp)
      (hfresh : h ∉ live)
      (hrest : LinearAsyncWT (h :: live) ops out) :
      LinearAsyncWT live (.acquire h :: ops) out
  | useLive (h : HandleId) (live out : List HandleId) (ops : List AsyncOp)
      (hmem : h ∈ live)
      (hrest : LinearAsyncWT live ops out) :
      LinearAsyncWT live (.useLive h :: ops) out
  | consume (h : HandleId) (live out : List HandleId) (ops : List AsyncOp)
      (hmem : h ∈ live)
      (hrest : LinearAsyncWT (live.erase h) ops out) :
      LinearAsyncWT live (.consume h :: ops) out
  | pureWork (live out : List HandleId) (ops : List AsyncOp)
      (hrest : LinearAsyncWT live ops out) :
      LinearAsyncWT live (.pureWork :: ops) out
  | suspend (live captured out : List HandleId) (ops : List AsyncOp)
      (hcap : captured = live)
      (hrest : LinearAsyncWT live ops out) :
      LinearAsyncWT live (.suspend captured :: ops) out

/-- Store agrees with the static live handle list `live` (all and only `live` handles are `.live`). -/
def StoreMatchesLive (st : HandleStore) (live : List HandleId) : Prop :=
  ∀ h : HandleId, (h ∈ live ↔ st h = .live)

/-- Single operational step of the lowered stackless FSM during normal polling. -/
def execAsyncOp (st : HandleStore) : AsyncOp → HandleStore
  | .acquire h   => updateHandle st h .live
  | .useLive _   => st
  | .consume h   => updateHandle st h .consumed
  | .pureWork    => st
  | .suspend _   => st

/-- Execute a sequence of lowered FSM operations to normal completion. -/
def execAsyncOps (st : HandleStore) : List AsyncOp → HandleStore
  | []        => st
  | op :: ops => execAsyncOps (execAsyncOp st op) ops

/-- Compiler-synthesized LIFO drop handler run on `TaskGroup` cancellation or timeout. -/
def dropHandlesOnCancel (st : HandleStore) : List HandleId → HandleStore
  | []      => st
  | h :: hs =>
      let st' := if st h = .live then updateHandle st h .droppedOnCancel else st
      dropHandlesOnCancel st' hs

/-- Cancel an FSM in any `FsmPhase`: active states drop all live handles in reverse LIFO order;
    completed/cancelled states are idempotent no-ops (zero double-free). -/
def cancelFsm (st : HandleStore) : FsmPhase → FsmPhase × HandleStore
  | .active _ live => (.cancelled, dropHandlesOnCancel st live.reverse)
  | .completed     => (.completed, st)
  | .cancelled     => (.cancelled, st)

/-- Poll step on a terminal (`completed` or `cancelled`) FSM is an exact no-op. -/
def pollTerminal (st : HandleStore) : FsmPhase → FsmPhase × HandleStore
  | .completed => (.completed, st)
  | .cancelled => (.cancelled, st)
  | p          => (p, st)

/-- Every handle in `st` is non-live (`0` leaked handles). -/
def ZeroLeakedHandles (st : HandleStore) : Prop :=
  ∀ h : HandleId, st h ≠ .live

/-! ## 4. `v1.6.0` Conservative Subset Predicate -/

/-- Predicate characterizing expressions belonging strictly to the frozen `v1.6.0` subset. -/
def IsV16Expr : PolyExpr → Prop
  | .nop                 => True
  | .litPrim _           => True
  | .var _               => True
  | .traitMethod _ _ _ _ => False
  | .ioCall              => True
  | .heapAlloc t         => IsGroundTy t
  | .awaitExpr _         => False
  | .sharedWrite _       => True
  | .lease _ b           => IsV16Expr b
  | .seq e1 e2           => IsV16Expr e1 ∧ IsV16Expr e2
  | .branch e1 e2        => IsV16Expr e1 ∧ IsV16Expr e2
  | .loop b              => IsV16Expr b
  | .tableOp t           => IsGroundTy t

/-! ## 5. Formal Soundness Specification Contracts (`V2-PLT-01`) -/

/-- **Contract 1**: Compile-time monomorphization preserves static typing and exact effect bounds,
    eliminating all type variables and trait dispatch into direct static calls. -/
def MonomorphPreservesTypesAndEffectsSpec : Prop :=
  ∀ (tenv : TraitEnv) (bs : List TraitBound) (Γ : PolyCtx) (σ : TyVar → MonoTy)
    (l sh : Bool) (eff : Effect) (expr : PolyExpr) (ty : V2Ty),
    SatisfiesBounds tenv σ bs →
    PolyWT bs Γ l eff sh expr ty →
    MonoWT tenv (monomorphCtx σ Γ) l eff sh (monomorphExpr σ expr) (substTy σ ty)

/-- **Contract 2**: Polymorphic `Table<Struct<T>>` monomorphization preserves Auto-SoA flattening
    and 16-byte SIMD column alignment (`align16 n % 16 = 0` and `n ≤ align16 n`). -/
def MonomorphPreservesSoaLayoutSpec : Prop :=
  (∀ (env : MonoTyEnv) (id : TyId) (ps : PolyStructDef) (σ : TyVar → MonoTy)
     (args : List MonoTy) (n : Nat),
     PolyStructFlat env id ps σ args →
     MonoFlatListCols env (ps.fields.map (substTy σ)) n →
     MonoFlatCols env (.structRef id args) n) ∧
  (∀ n : Nat, align16 n % 16 = 0 ∧ n ≤ align16 n)

/-- **Contract 3**: Stackless `async`/`await` lowering conserves linear handles across:
    (a) normal execution & suspension/resume boundaries (exact live set conservation, zero leaks at exit),
    (b) mid-flight cancellation at ANY suspension point (`ZeroLeakedHandles`, zero double-free on
        already-consumed handles), and
    (c) terminal phase idempotence (`cancelFsm` on `completed`/`cancelled` is a no-op). -/
def AwaitPreservesLinearHandlesSpec : Prop :=
  (∀ (live out : List HandleId) (ops : List AsyncOp) (st : HandleStore),
    live.Nodup →
    LinearAsyncWT live ops out →
    StoreMatchesLive st live →
    StoreMatchesLive (execAsyncOps st ops) out) ∧
  (∀ (ops : List AsyncOp) (st : HandleStore),
    LinearAsyncWT [] ops [] →
    StoreMatchesLive st [] →
    ZeroLeakedHandles (execAsyncOps st ops)) ∧
  (∀ (pc : Nat) (live : List HandleId) (st : HandleStore),
    StoreMatchesLive st live →
    let res := cancelFsm st (.active pc live)
    res.1 = .cancelled ∧
    ZeroLeakedHandles res.2 ∧
    (∀ h : HandleId, st h = .consumed → res.2 h = .consumed) ∧
    (∀ h : HandleId, st h = .live → res.2 h = .droppedOnCancel)) ∧
  (∀ (st : HandleStore),
    cancelFsm st .completed = (.completed, st) ∧
    cancelFsm st .cancelled = (.cancelled, st))

/-- **Contract 4**: `v1.6.0` conservative embedding: ground types and `v1.6.0` expressions are
    invariant under substitution (`substTy σ (embedMonoTy m) = m`, `monomorphExpr σ₁ e = monomorphExpr σ₂ e`),
    and monomorphization under any substitution preserves `v1.6.0` typing without trait assumptions. -/
def V16CompatEmbeddingSoundSpec : Prop :=
  (∀ (σ : TyVar → MonoTy) (m : MonoTy), substTy σ (embedMonoTy m) = m) ∧
  (∀ (σ₁ σ₂ : TyVar → MonoTy) (t : V2Ty), IsGroundTy t → substTy σ₁ t = substTy σ₂ t) ∧
  (∀ (σ₁ σ₂ : TyVar → MonoTy) (e : PolyExpr), IsV16Expr e → monomorphExpr σ₁ e = monomorphExpr σ₂ e) ∧
  (∀ (tenv : TraitEnv) (Γ : PolyCtx) (σ : TyVar → MonoTy) (l sh : Bool) (eff : Effect)
     (e : PolyExpr) (t : V2Ty),
     PolyWT [] Γ l eff sh e t →
     MonoWT tenv (monomorphCtx σ Γ) l eff sh (monomorphExpr σ e) (substTy σ t))

/-- **Contract 5**: All four Anti-Cartesian Exclusion Laws hold over ground monomorphized `v2.0` IR. -/
def V20AntiCartesianLawsSpec : Prop :=
  (∀ (env : MonoTyEnv) (t : MonoTy),
    WellTypedMonoTable env t →
    ¬ MonoContainsRecAdt env t ∧ ∃ n : Nat, MonoFlatCols env t n) ∧
  (∀ (tenv : TraitEnv) (Γ : MonoCtx) (f : MonoFn),
    WellFormedMonoFn tenv Γ f →
    MonoNoLeaseCrossesAwait f.body) ∧
  (∀ (tenv : TraitEnv) (Γ : MonoCtx) (f : MonoFn),
    f.isShader = true →
    WellFormedMonoFn tenv Γ f →
    f.effect = .pure ∧ MonoNoIo f.body ∧ MonoNoAwait f.body ∧ MonoNoHeapAlloc f.body) ∧
  (∀ (tenv : TraitEnv) (Γ : MonoCtx) (f : MonoFn),
    WellFormedMonoFn tenv Γ f →
    MonoAllSharedAtomic f.body)

/-- Master formal contract for `V2-PLT-01` (`Vuro2Sound.vuro2_monomorph_async_sound`). -/
def Vuro2SoundnessContract : Prop :=
  MonomorphPreservesTypesAndEffectsSpec ∧
  MonomorphPreservesSoaLayoutSpec ∧
  AwaitPreservesLinearHandlesSpec ∧
  V16CompatEmbeddingSoundSpec ∧
  V20AntiCartesianLawsSpec ∧
  EffectSoundnessSpec ∧
  HandleSafetySpec

end V20Specs.Vuro2SoundSpec
