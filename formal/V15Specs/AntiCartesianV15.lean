/-!
SPDX-License-Identifier: Apache-2.0

# VURO v1.5 Formal Specification — Anti-Cartesian Exclusion Laws

Pure Lean 4.34 (`Init`-only, zero external deps, zero `sorry`, zero axioms)
mechanization of the four Vuro v1.5 Anti-Cartesian Exclusion Laws.
-/

namespace V15Specs.AntiCartesianV15

inductive PrimTy where
  | i32 | i64 | u32 | u64 | u8 | f32 | f64 | bool | void
  deriving DecidableEq, Repr

abbrev TyId := Nat

inductive VTy where
  | prim        : PrimTy → VTy
  | handle      : TyId → VTy
  | structRef   : TyId → VTy
  | enumRef     : TyId → VTy
  | table       : VTy → VTy
  | pool        : VTy → VTy
  | slice       : VTy → VTy
  | buffer      : VTy
  | sharedSlice : VTy → VTy
  deriving DecidableEq, Repr

inductive TypeDef where
  | flatStruct   : List VTy → TypeDef
  | flatAdt      : List (List VTy) → TypeDef
  | recursiveAdt : TyId → List (List VTy) → TypeDef
  deriving DecidableEq, Repr

abbrev TyEnv := TyId → Option TypeDef

mutual
  /-- Inductive Auto-SoA flattening relation (`FlatCols env t n`). -/
  inductive FlatCols (env : TyEnv) : VTy → Nat → Prop where
    | prim (p : PrimTy) : FlatCols env (.prim p) 1
    | handle (id : TyId) : FlatCols env (.handle id) 1
    | flatStruct (id : TyId) (fields : List VTy) (n : Nat)
        (hdef : env id = some (.flatStruct fields))
        (hfields : FlatListCols env fields n) : FlatCols env (.structRef id) n
    | flatAdt (id : TyId) (variants : List (List VTy))
        (hdef : env id = some (.flatAdt variants))
        (hvars : FlatVariantList env variants) : FlatCols env (.enumRef id) 1

  inductive FlatListCols (env : TyEnv) : List VTy → Nat → Prop where
    | nil : FlatListCols env [] 0
    | cons (t : VTy) (ts : List VTy) (n m : Nat)
        (ht : FlatCols env t n) (hts : FlatListCols env ts m) :
        FlatListCols env (t :: ts) (n + m)

  inductive FlatVariantList (env : TyEnv) : List (List VTy) → Prop where
    | nil : FlatVariantList env []
    | cons (v : List VTy) (vs : List (List VTy)) (n : Nat)
        (hv : FlatListCols env v n) (hvs : FlatVariantList env vs) :
        FlatVariantList env (v :: vs)
end

mutual
  /-- Holds when a type directly or transitively contains a recursive ADT. -/
  inductive ContainsRecursiveAdt (env : TyEnv) : VTy → Prop where
    | direct (id selfId : TyId) (variants : List (List VTy))
        (hdef : env id = some (.recursiveAdt selfId variants)) :
        ContainsRecursiveAdt env (.enumRef id)
    | inStruct (id : TyId) (fields : List VTy)
        (hdef : env id = some (.flatStruct fields))
        (hmem : ListContainsRecursiveAdt env fields) :
        ContainsRecursiveAdt env (.structRef id)
    | inFlatAdt (id : TyId) (variants : List (List VTy))
        (hdef : env id = some (.flatAdt variants))
        (hmem : VariantsContainRecursiveAdt env variants) :
        ContainsRecursiveAdt env (.enumRef id)

  inductive ListContainsRecursiveAdt (env : TyEnv) : List VTy → Prop where
    | head (t : VTy) (ts : List VTy) (ht : ContainsRecursiveAdt env t) :
        ListContainsRecursiveAdt env (t :: ts)
    | tail (t : VTy) (ts : List VTy) (hts : ListContainsRecursiveAdt env ts) :
        ListContainsRecursiveAdt env (t :: ts)

  inductive VariantsContainRecursiveAdt (env : TyEnv) : List (List VTy) → Prop where
    | head (v : List VTy) (vs : List (List VTy)) (hv : ListContainsRecursiveAdt env v) :
        VariantsContainRecursiveAdt env (v :: vs)
    | tail (v : List VTy) (vs : List (List VTy)) (hvs : VariantsContainRecursiveAdt env vs) :
        VariantsContainRecursiveAdt env (v :: vs)
end

inductive WellTypedTy (env : TyEnv) : VTy → Prop where
  | prim (p : PrimTy) : WellTypedTy env (.prim p)
  | handle (id : TyId) : WellTypedTy env (.handle id)
  | structRef (id : TyId) (fs : List VTy) (h : env id = some (.flatStruct fs)) : WellTypedTy env (.structRef id)
  | enumRef (id : TyId) (d : TypeDef) (h : env id = some d) : WellTypedTy env (.enumRef id)
  | table (t : VTy) (n : Nat) (hflat : FlatCols env t n) : WellTypedTy env (.table t)
  | pool (t : VTy) (ht : WellTypedTy env t) : WellTypedTy env (.pool t)
  | slice (t : VTy) (ht : WellTypedTy env t) : WellTypedTy env (.slice t)
  | buffer : WellTypedTy env .buffer
  | sharedSlice (p : PrimTy) : WellTypedTy env (.sharedSlice (.prim p))

theorem flatCols_no_recursive_adt {env : TyEnv} {t : VTy} {n : Nat}
    (h : FlatCols env t n) : ¬ ContainsRecursiveAdt env t :=
  @FlatCols.rec env
    (fun t _ _ => ¬ ContainsRecursiveAdt env t)
    (fun ts _ _ => ¬ ListContainsRecursiveAdt env ts)
    (fun vs _ => ¬ VariantsContainRecursiveAdt env vs)
    (fun _ hc => by cases hc)
    (fun _ hc => by cases hc)
    (fun _ _ _ hdef _ ih hc => by
      cases hc with
      | inStruct _ _ hdef' hmem =>
        rw [hdef] at hdef'; injection hdef' with hEq; injection hEq with hF; subst hF; exact ih hmem)
    (fun _ _ hdef _ ih hc => by
      cases hc with
      | direct _ _ _ hdef' => rw [hdef] at hdef'; cases hdef'
      | inFlatAdt _ _ hdef' hmem =>
        rw [hdef] at hdef'; injection hdef' with hEq; injection hEq with hV; subst hV; exact ih hmem)
    (fun hc => by cases hc)
    (fun _ _ _ _ _ _ ihH ihT hc => by cases hc with | head _ _ h => exact ihH h | tail _ _ h => exact ihT h)
    (fun hc => by cases hc)
    (fun _ _ _ _ _ ihH ihT hc => by cases hc with | head _ _ h => exact ihH h | tail _ _ h => exact ihT h)
    t n h

/-- **Anti-Cartesian Law 1**: Well-typed `Table<T>` has finite flat columns and excludes recursive ADTs. -/
theorem law1_table_excludes_recursive_adt (env : TyEnv) (t : VTy)
    (hwt : WellTypedTy env (.table t)) :
    ¬ ContainsRecursiveAdt env t ∧ ∃ n : Nat, FlatCols env t n := by
  cases hwt with
  | table _ n hflat => exact ⟨flatCols_no_recursive_adt hflat, ⟨n, hflat⟩⟩

/-- Concrete Auto-SoA witness: `Particle { pos: Vec3, vel: Vec3, mass: f32 }` has 7 columns. -/
def particleEnv : TyEnv
  | 0 => some (.flatStruct [.prim .f32, .prim .f32, .prim .f32])
  | 1 => some (.flatStruct [.structRef 0, .structRef 0, .prim .f32])
  | _ => none

theorem particle_soa_has_7_columns : FlatCols particleEnv (.structRef 1) 7 := by
  have hv : FlatCols particleEnv (.structRef 0) 3 :=
    FlatCols.flatStruct 0 _ 3 rfl
      (FlatListCols.cons _ _ 1 2 (FlatCols.prim .f32)
        (FlatListCols.cons _ _ 1 1 (FlatCols.prim .f32)
          (FlatListCols.cons _ _ 1 0 (FlatCols.prim .f32) FlatListCols.nil)))
  exact FlatCols.flatStruct 1 _ 7 rfl
    (FlatListCols.cons _ _ 3 4 hv
      (FlatListCols.cons _ _ 3 1 hv
        (FlatListCols.cons _ _ 1 0 (FlatCols.prim .f32) FlatListCols.nil)))

inductive EffectKind where | pure | io | asyncV2 deriving DecidableEq, Repr
inductive SharedWriteOp where | atomicAdd | atomicStore | nonAtomicStore deriving DecidableEq, Repr

inductive VStmt where
  | nop | pureOp | ioCall | heapAlloc | awaitSlot
  | sharedWrite : SharedWriteOp → VStmt
  | lease       : Nat → VStmt → VStmt
  | seq         : VStmt → VStmt → VStmt
  | branch      : VStmt → VStmt → VStmt
  | loop        : VStmt → VStmt
  deriving DecidableEq, Repr

structure VFn where
  isShader : Bool
  effect   : EffectKind
  body     : VStmt
  deriving DecidableEq, Repr

def NoAwait : VStmt → Prop
  | .awaitSlot => False
  | .lease _ b | .loop b => NoAwait b
  | .seq s1 s2 | .branch s1 s2 => NoAwait s1 ∧ NoAwait s2
  | _ => True

def NoIo : VStmt → Prop
  | .ioCall => False
  | .lease _ b | .loop b => NoIo b
  | .seq s1 s2 | .branch s1 s2 => NoIo s1 ∧ NoIo s2
  | _ => True

def NoHeapAlloc : VStmt → Prop
  | .heapAlloc => False
  | .lease _ b | .loop b => NoHeapAlloc b
  | .seq s1 s2 | .branch s1 s2 => NoHeapAlloc s1 ∧ NoHeapAlloc s2
  | _ => True

def NoLeaseCrossesAwait : VStmt → Prop
  | .lease _ b => NoAwait b ∧ NoLeaseCrossesAwait b
  | .seq s1 s2 | .branch s1 s2 => NoLeaseCrossesAwait s1 ∧ NoLeaseCrossesAwait s2
  | .loop b => NoLeaseCrossesAwait b
  | _ => True

def AllSharedWritesAtomic : VStmt → Prop
  | .sharedWrite op => op = .atomicAdd ∨ op = .atomicStore
  | .lease _ b | .loop b => AllSharedWritesAtomic b
  | .seq s1 s2 | .branch s1 s2 => AllSharedWritesAtomic s1 ∧ AllSharedWritesAtomic s2
  | _ => True

inductive WellFormedStmt : Bool → EffectKind → Bool → VStmt → Prop where
  | nop {l e sh} : WellFormedStmt l e sh .nop
  | pureOp {l e sh} : WellFormedStmt l e sh .pureOp
  | ioCall {l e} (hne : e ≠ .pure) : WellFormedStmt l e false .ioCall
  | heapAlloc {l e} : WellFormedStmt l e false .heapAlloc
  | awaitSlot : WellFormedStmt false .asyncV2 false .awaitSlot
  | sharedWrite {l e sh op} (h : op = .atomicAdd ∨ op = .atomicStore) : WellFormedStmt l e sh (.sharedWrite op)
  | lease {l e sh buf b} (hb : WellFormedStmt true e sh b) : WellFormedStmt l e sh (.lease buf b)
  | seq {l e sh s1 s2} (h1 : WellFormedStmt l e sh s1) (h2 : WellFormedStmt l e sh s2) : WellFormedStmt l e sh (.seq s1 s2)
  | branch {l e sh s1 s2} (h1 : WellFormedStmt l e sh s1) (h2 : WellFormedStmt l e sh s2) : WellFormedStmt l e sh (.branch s1 s2)
  | loop {l e sh b} (hb : WellFormedStmt l e sh b) : WellFormedStmt l e sh (.loop b)

structure WellFormedFn (f : VFn) : Prop where
  shader_pure : f.isShader = true → f.effect = .pure
  body_wf     : WellFormedStmt false f.effect f.isShader f.body

private theorem wf_inLease_implies_noAwait {e sh s} (h : WellFormedStmt true e sh s) : NoAwait s := by
  generalize hl : true = l at h
  induction h with
  | awaitSlot => cases hl
  | lease _ ih => exact ih rfl
  | seq _ _ ih1 ih2 | branch _ _ ih1 ih2 => exact ⟨ih1 hl, ih2 hl⟩
  | loop _ ih => exact ih hl
  | _ => trivial

private theorem wf_implies_noLeaseCrossesAwait {l e sh s} (h : WellFormedStmt l e sh s) : NoLeaseCrossesAwait s := by
  induction h with
  | lease hb ih => exact ⟨wf_inLease_implies_noAwait hb, ih⟩
  | seq _ _ ih1 ih2 | branch _ _ ih1 ih2 => exact ⟨ih1, ih2⟩
  | loop _ ih => exact ih
  | _ => trivial

/-- **Anti-Cartesian Law 2**: No valid lexical `lease` scope crosses an `await` suspension point. -/
theorem law2_lease_excludes_await (f : VFn) (hwf : WellFormedFn f) : NoLeaseCrossesAwait f.body :=
  wf_implies_noLeaseCrossesAwait hwf.body_wf

private theorem wf_shader_safe {l e s} (h : WellFormedStmt l e true s) :
    NoIo s ∧ NoAwait s ∧ NoHeapAlloc s := by
  generalize hsh : true = sh at h
  induction h with
  | ioCall | heapAlloc | awaitSlot => cases hsh
  | lease _ ih | loop _ ih => exact ih hsh
  | seq _ _ ih1 ih2 | branch _ _ ih1 ih2 =>
    have ⟨a1, b1, c1⟩ := ih1 hsh; have ⟨a2, b2, c2⟩ := ih2 hsh
    exact ⟨⟨a1, a2⟩, ⟨b1, b2⟩, ⟨c1, c2⟩⟩
  | _ => exact ⟨trivial, trivial, trivial⟩

/-- **Anti-Cartesian Law 3**: Every `@shader` kernel is pure, non-suspending, and heap-free. -/
theorem law3_shader_excludes_io_async_heap (f : VFn)
    (hshader : f.isShader = true) (hwf : WellFormedFn f) :
    f.effect = .pure ∧ NoIo f.body ∧ NoAwait f.body ∧ NoHeapAlloc f.body := by
  have hpure : f.effect = .pure := hwf.shader_pure hshader
  have hbwf : WellFormedStmt false f.effect true f.body := by rw [← hshader]; exact hwf.body_wf
  have ⟨hio, haw, hhp⟩ := wf_shader_safe hbwf
  exact ⟨hpure, hio, haw, hhp⟩

private theorem wf_all_shared_atomic {l e sh s} (h : WellFormedStmt l e sh s) : AllSharedWritesAtomic s := by
  induction h with
  | sharedWrite hatomic => exact hatomic
  | lease _ ih | loop _ ih => exact ih
  | seq _ _ ih1 ih2 | branch _ _ ih1 ih2 => exact ⟨ih1, ih2⟩
  | _ => trivial

/-- **Anti-Cartesian Law 4**: Every write to a `SharedSlice` is atomic, excluding data-race stores. -/
theorem law4_shared_slice_requires_atomic (f : VFn) (hwf : WellFormedFn f) : AllSharedWritesAtomic f.body :=
  wf_all_shared_atomic hwf.body_wf

/-- Unified master theorem bundling all four Anti-Cartesian Exclusion Laws. -/
theorem anti_cartesian_v15_sound (env : TyEnv) (t : VTy) (f : VFn)
    (hwt : WellTypedTy env (.table t)) (hwf : WellFormedFn f) :
    (¬ ContainsRecursiveAdt env t ∧ ∃ n : Nat, FlatCols env t n) ∧
    NoLeaseCrossesAwait f.body ∧
    (f.isShader = true → f.effect = .pure ∧ NoIo f.body ∧ NoAwait f.body ∧ NoHeapAlloc f.body) ∧
    AllSharedWritesAtomic f.body :=
  ⟨law1_table_excludes_recursive_adt env t hwt,
   law2_lease_excludes_await f hwf,
   fun hsh => law3_shader_excludes_io_async_heap f hsh hwf,
   law4_shared_slice_requires_atomic f hwf⟩

#print axioms law1_table_excludes_recursive_adt
#print axioms law2_lease_excludes_await
#print axioms law3_shader_excludes_io_async_heap
#print axioms law4_shared_slice_requires_atomic
#print axioms anti_cartesian_v15_sound

end V15Specs.AntiCartesianV15
