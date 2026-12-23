import V20Specs.Vuro2SoundSpec
import VuroFormal

/-!
SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception

# Vuro v2.0 Formal Soundness Proofs (`V2-PLT-01`)

Machine-checked Lean 4.34 proofs (`0 sorry`, `0` warnings, standard axioms only) certifying
`Vuro2Sound.vuro2_monomorph_async_sound`, audited by
`b3ehive verify-lean oracle --project formal Vuro2Sound.vuro2_monomorph_async_sound`.
-/

namespace Vuro2Sound

open Specs.EffectSoundness
open Specs.HandleSafety
open V20Specs.Vuro2SoundSpec

/-! ## 1. Monomorphization Type, Effect & SoA Layout Preservation Proofs -/

/-- Compile-time monomorphization preserves static typing and exact effect bounds. -/
theorem monomorph_preserves_types_and_effects : MonomorphPreservesTypesAndEffectsSpec := by
  intro tenv bs Γ σ l sh eff expr ty hsat hwt
  induction hwt with
  | nop =>
      simpa [monomorphExpr, substTy] using (MonoWT.nop (tenv := tenv) (Γ := monomorphCtx σ Γ))
  | litPrim p =>
      simpa [monomorphExpr, substTy] using (MonoWT.litPrim (tenv := tenv) (Γ := monomorphCtx σ Γ) p)
  | var x t hx =>
      refine MonoWT.var x (substTy σ t) ?_
      simp [monomorphCtx, hx]
  | traitMethod tr tv arg ret hbound _ ih =>
      simp only [monomorphExpr]
      simp only [substTy] at ih
      exact MonoWT.directStaticCall tr (σ tv) (monomorphExpr σ arg) (substTy σ ret)
        (hsat ⟨tv, tr⟩ hbound) ih
  | ioCall he =>
      simpa [monomorphExpr, substTy] using (MonoWT.ioCall (tenv := tenv) (Γ := monomorphCtx σ Γ) he)
  | heapAlloc t =>
      simpa [monomorphExpr, substTy] using (MonoWT.heapAlloc (tenv := tenv) (Γ := monomorphCtx σ Γ) (substTy σ t))
  | awaitExpr he _ _ _ ih =>
      exact MonoWT.awaitExpr he _ _ ih
  | sharedWrite hatomic =>
      simpa [monomorphExpr, substTy] using (MonoWT.sharedWrite (tenv := tenv) (Γ := monomorphCtx σ Γ) hatomic)
  | lease _ ih =>
      exact MonoWT.lease ih
  | seq _ _ ih1 ih2 =>
      exact MonoWT.seq ih1 ih2
  | branch _ _ ih1 ih2 =>
      exact MonoWT.branch ih1 ih2
  | loop _ ih =>
      simpa [monomorphExpr, substTy] using MonoWT.loop ih
  | tableOp t =>
      simpa [monomorphExpr, substTy] using (MonoWT.tableOp (tenv := tenv) (Γ := monomorphCtx σ Γ) (substTy σ t))

/-- `align16` always produces a 16-byte aligned upper bound (`vuro_rt_v1` SIMD column invariant). -/
private theorem align16_spec (n : Nat) : align16 n % 16 = 0 ∧ n ≤ align16 n := by
  unfold align16
  constructor
  · exact Nat.mul_mod_left ((n + 15) / 16) 16
  · have hdiv := Nat.div_add_mod (n + 15) 16
    have hlt : (n + 15) % 16 < 16 := Nat.mod_lt (n + 15) (by decide)
    omega

/-- Polymorphic struct SoA layout flattening is preserved by monomorphization. -/
theorem monomorph_preserves_soa_layout : MonomorphPreservesSoaLayoutSpec := by
  constructor
  · intro env id ps σ args n hdef hcols
    exact MonoFlatCols.flatStruct id args (ps.fields.map (substTy σ)) n hdef hcols
  · exact align16_spec

/-! ## 2. Stackless `async`/`await` Linear Handle Conservation Proofs -/

private theorem nodup_erase {α : Type} [DecidableEq α] {x : α} {xs : List α}
    (hnd : xs.Nodup) : (xs.erase x).Nodup := by
  induction xs with
  | nil => exact List.nodup_nil
  | cons a tl ih =>
      rw [List.nodup_cons] at hnd
      rcases hnd with ⟨ha, htl⟩
      by_cases hax : a = x
      · subst hax
        simp [List.erase_cons_head, htl]
      · have hne : (a == x) = false := beq_false_of_ne hax
        rw [List.erase_cons, hne]
        simp only [Bool.false_eq_true, ↓reduceIte, List.nodup_cons]
        refine ⟨?_, ih htl⟩
        intro hmem
        exact ha (List.mem_of_mem_erase hmem)

private theorem mem_erase_iff_of_nodup {α : Type} [DecidableEq α] {a x : α} {xs : List α}
    (hnd : xs.Nodup) : a ∈ xs.erase x ↔ a ≠ x ∧ a ∈ xs := by
  induction xs with
  | nil => simp
  | cons b tl ih =>
      rw [List.nodup_cons] at hnd
      rcases hnd with ⟨hb, htl⟩
      by_cases hbx : b = x
      · subst hbx
        simp only [List.erase_cons_head, List.mem_cons]
        constructor
        · intro ha
          refine ⟨?_, Or.inr ha⟩
          intro hEq
          subst hEq
          exact hb ha
        · rintro ⟨hne, rfl | ha⟩
          · exact absurd rfl hne
          · exact ha
      · have hne : (b == x) = false := beq_false_of_ne hbx
        rw [List.erase_cons, hne]
        simp only [Bool.false_eq_true, ↓reduceIte, List.mem_cons, ih htl]
        constructor
        · rintro (rfl | ⟨hax, ha⟩)
          · exact ⟨hbx, Or.inl rfl⟩
          · exact ⟨hax, Or.inr ha⟩
        · rintro ⟨hax, rfl | ha⟩
          · exact Or.inl rfl
          · exact Or.inr ⟨hax, ha⟩

private theorem exec_preserves_store_matches_live :
    ∀ {live out : List HandleId} {ops : List AsyncOp} {st : HandleStore},
      live.Nodup →
      LinearAsyncWT live ops out →
      StoreMatchesLive st live →
      StoreMatchesLive (execAsyncOps st ops) out := by
  intro live out ops st hnd hwt hmatch
  induction hwt generalizing st with
  | nil _ => exact hmatch
  | acquire h live out ops hfresh _ ih =>
      refine ih (List.nodup_cons.mpr ⟨hfresh, hnd⟩) ?_
      intro id
      simp only [execAsyncOp, updateHandle, List.mem_cons]
      by_cases hid : id = h
      · subst hid
        simp
      · simp [hid, hmatch id]
  | useLive _ _ _ _ _ _ ih =>
      exact ih hnd hmatch
  | consume h live out ops _ _ ih =>
      refine ih (nodup_erase hnd) ?_
      intro id
      simp only [execAsyncOp, updateHandle, mem_erase_iff_of_nodup hnd]
      by_cases hid : id = h
      · subst hid
        simp
      · simp [hid, hmatch id]
  | pureWork _ _ _ _ ih =>
      exact ih hnd hmatch
  | suspend _ _ _ _ _ _ ih =>
      exact ih hnd hmatch

private theorem drop_handles_never_creates_live (st : HandleStore) (hs : List HandleId) :
    ∀ id : HandleId, dropHandlesOnCancel st hs id = .live → st id = .live := by
  induction hs generalizing st with
  | nil =>
      intro id h
      exact h
  | cons x tl ih =>
      intro id hid
      simp only [dropHandlesOnCancel] at hid
      have hstep := ih _ id hid
      split at hstep
      · simp only [updateHandle] at hstep
        by_cases hix : id = x
        · subst hix
          simp at hstep
        · simp [hix] at hstep
          exact hstep
      · exact hstep

private theorem drop_handles_clears_listed (st : HandleStore) (hs : List HandleId) :
    ∀ id ∈ hs, dropHandlesOnCancel st hs id ≠ .live := by
  induction hs generalizing st with
  | nil =>
      intro id hmem
      cases hmem
  | cons x tl ih =>
      intro id hmem
      simp only [dropHandlesOnCancel]
      rcases List.mem_cons.mp hmem with rfl | htl
      · intro hlive
        have hstep := drop_handles_never_creates_live _ tl id hlive
        split at hstep
        · simp [updateHandle] at hstep
        · rename_i hnot
          exact hnot hstep
      · exact ih _ id htl

private theorem drop_handles_preserves_consumed (st : HandleStore) (hs : List HandleId) :
    ∀ id : HandleId, st id = .consumed → dropHandlesOnCancel st hs id = .consumed := by
  induction hs generalizing st with
  | nil =>
      intro id h
      exact h
  | cons x tl ih =>
      intro id hcons
      simp only [dropHandlesOnCancel]
      refine ih _ id ?_
      split
      · rename_i hlive
        simp only [updateHandle]
        by_cases hix : id = x
        · subst hix
          rw [hcons] at hlive
          cases hlive
        · simp [hix, hcons]
      · exact hcons

private theorem drop_handles_preserves_dropped (st : HandleStore) (hs : List HandleId) :
    ∀ id : HandleId, st id = .droppedOnCancel → dropHandlesOnCancel st hs id = .droppedOnCancel := by
  induction hs generalizing st with
  | nil =>
      intro id h
      exact h
  | cons y ys' ihy =>
      intro id h0
      simp only [dropHandlesOnCancel]
      refine ihy _ id ?_
      split
      · rename_i hy
        simp only [updateHandle]
        by_cases hiy : id = y
        · subst hiy
          rw [h0] at hy
          cases hy
        · simp [hiy, h0]
      · exact h0

private theorem drop_handles_marks_live_dropped (st : HandleStore) (hs : List HandleId) :
    ∀ id ∈ hs, st id = .live → dropHandlesOnCancel st hs id = .droppedOnCancel := by
  induction hs generalizing st with
  | nil =>
      intro id hmem
      cases hmem
  | cons x tl ih =>
      intro id hmem hlive
      simp only [dropHandlesOnCancel]
      by_cases hix : id = x
      · subst hix
        simp only [hlive, ↓reduceIte]
        exact drop_handles_preserves_dropped (updateHandle st id .droppedOnCancel) tl id
          (by simp [updateHandle])
      · have htl : id ∈ tl := by
          rcases List.mem_cons.mp hmem with rfl | hrest
          · exact absurd rfl hix
          · exact hrest
        refine ih _ id htl ?_
        split
        · simp [updateHandle, hix, hlive]
        · exact hlive

/-- Full stackless `async`/`await` linear handle conservation across resume and cancellation. -/
theorem await_preserves_linear_handles : AwaitPreservesLinearHandlesSpec := by
  refine ⟨?_, ?_, ?_, ?_⟩
  · intro live out ops st hnd hwt hmatch
    exact exec_preserves_store_matches_live hnd hwt hmatch
  · intro ops st hwt hmatch h
    have hend := exec_preserves_store_matches_live List.nodup_nil hwt hmatch h
    intro hlive
    exact absurd (hend.mpr hlive) (by simp)
  · intro pc live st hmatch
    refine ⟨rfl, ?_, ?_, ?_⟩
    · intro h hlive
      have hst_live : st h = .live := drop_handles_never_creates_live st live.reverse h hlive
      have hmem_rev : h ∈ live.reverse := List.mem_reverse.mpr ((hmatch h).mpr hst_live)
      exact drop_handles_clears_listed st live.reverse h hmem_rev hlive
    · intro h hcons
      exact drop_handles_preserves_consumed st live.reverse h hcons
    · intro h hlive
      have hmem_rev : h ∈ live.reverse := List.mem_reverse.mpr ((hmatch h).mpr hlive)
      exact drop_handles_marks_live_dropped st live.reverse h hmem_rev hlive
  · intro st
    exact ⟨rfl, rfl⟩

/-! ## 3. Conservative `v1.6.0` Embedding Proofs -/

private theorem substTy_embed_eq (σ : TyVar → MonoTy) : ∀ m : MonoTy, substTy σ (embedMonoTy m) = m
  | .prim _ => by simp [embedMonoTy, substTy]
  | .handle _ => by simp [embedMonoTy, substTy]
  | .structRef _ args => by
      simp only [embedMonoTy, substTy, List.map_map]
      congr 1
      have h : List.map (substTy σ ∘ embedMonoTy) args = List.map (fun x => x) args :=
        List.map_congr_left (fun x hx => by
          have : sizeOf x < sizeOf args := List.sizeOf_lt_of_mem hx
          exact substTy_embed_eq σ x)
      simpa using h
  | .enumRef _ args => by
      simp only [embedMonoTy, substTy, List.map_map]
      congr 1
      have h : List.map (substTy σ ∘ embedMonoTy) args = List.map (fun x => x) args :=
        List.map_congr_left (fun x hx => by
          have : sizeOf x < sizeOf args := List.sizeOf_lt_of_mem hx
          exact substTy_embed_eq σ x)
      simpa using h
  | .table t => by simp [embedMonoTy, substTy, substTy_embed_eq σ t]
  | .pool t => by simp [embedMonoTy, substTy, substTy_embed_eq σ t]
  | .slice t => by simp [embedMonoTy, substTy, substTy_embed_eq σ t]
  | .buffer => by simp [embedMonoTy, substTy]
  | .sharedSlice t => by simp [embedMonoTy, substTy, substTy_embed_eq σ t]
termination_by m => sizeOf m

private theorem substTy_ground_irrel (σ₁ σ₂ : TyVar → MonoTy) :
    ∀ t : V2Ty, IsGroundTy t → substTy σ₁ t = substTy σ₂ t
  | .prim _, _ => by simp [substTy]
  | .tyVar _, h => by simp [IsGroundTy] at h
  | .handle _, _ => by simp [substTy]
  | .structRef id args, h => by
      simp only [IsGroundTy] at h
      simp only [substTy]
      congr 1
      exact List.map_congr_left (fun x hx => by
        have : sizeOf x < sizeOf args := List.sizeOf_lt_of_mem hx
        exact substTy_ground_irrel σ₁ σ₂ x (h x hx))
  | .enumRef id args, h => by
      simp only [IsGroundTy] at h
      simp only [substTy]
      congr 1
      exact List.map_congr_left (fun x hx => by
        have : sizeOf x < sizeOf args := List.sizeOf_lt_of_mem hx
        exact substTy_ground_irrel σ₁ σ₂ x (h x hx))
  | .table t, h => by
      simp only [IsGroundTy] at h
      simp [substTy, substTy_ground_irrel σ₁ σ₂ t h]
  | .pool t, h => by
      simp only [IsGroundTy] at h
      simp [substTy, substTy_ground_irrel σ₁ σ₂ t h]
  | .slice t, h => by
      simp only [IsGroundTy] at h
      simp [substTy, substTy_ground_irrel σ₁ σ₂ t h]
  | .buffer, _ => by simp [substTy]
  | .sharedSlice t, h => by
      simp only [IsGroundTy] at h
      simp [substTy, substTy_ground_irrel σ₁ σ₂ t h]
termination_by t _ => sizeOf t

private theorem monomorphExpr_v16_irrel (σ₁ σ₂ : TyVar → MonoTy) :
    ∀ e : PolyExpr, IsV16Expr e → monomorphExpr σ₁ e = monomorphExpr σ₂ e
  | .nop, _ => rfl
  | .litPrim _, _ => rfl
  | .var _, _ => rfl
  | .traitMethod _ _ _ _, h => False.elim h
  | .ioCall, _ => rfl
  | .heapAlloc t, h => by simp [monomorphExpr, substTy_ground_irrel σ₁ σ₂ t h]
  | .awaitExpr _, h => False.elim h
  | .sharedWrite _, _ => rfl
  | .lease buf b, h => by simp [monomorphExpr, monomorphExpr_v16_irrel σ₁ σ₂ b h]
  | .seq e1 e2, ⟨h1, h2⟩ => by
      simp [monomorphExpr, monomorphExpr_v16_irrel σ₁ σ₂ e1 h1, monomorphExpr_v16_irrel σ₁ σ₂ e2 h2]
  | .branch e1 e2, ⟨h1, h2⟩ => by
      simp [monomorphExpr, monomorphExpr_v16_irrel σ₁ σ₂ e1 h1, monomorphExpr_v16_irrel σ₁ σ₂ e2 h2]
  | .loop b, h => by simp [monomorphExpr, monomorphExpr_v16_irrel σ₁ σ₂ b h]
  | .tableOp t, h => by simp [monomorphExpr, substTy_ground_irrel σ₁ σ₂ t h]

/-- Conservative `v1.6.0` embedding soundness theorem. -/
theorem v16_compat_embedding_sound : V16CompatEmbeddingSoundSpec := by
  refine ⟨substTy_embed_eq, substTy_ground_irrel, monomorphExpr_v16_irrel, ?_⟩
  intro tenv Γ σ l sh eff e t hwt
  exact monomorph_preserves_types_and_effects tenv [] Γ σ l sh eff e t
    (fun _ h => by cases h) hwt

/-! ## 4. Four Anti-Cartesian Exclusion Laws for Vuro v2.0 -/

private theorem mono_flatCols_no_rec_adt {env : MonoTyEnv} {t : MonoTy} {n : Nat}
    (h : MonoFlatCols env t n) : ¬ MonoContainsRecAdt env t :=
  @MonoFlatCols.rec env
    (fun t _ _ => ¬ MonoContainsRecAdt env t)
    (fun ts _ _ => ¬ MonoListContainsRecAdt env ts)
    (fun vs _ => ¬ MonoVariantsContainRecAdt env vs)
    (fun _ hc => by cases hc)
    (fun _ hc => by cases hc)
    (fun _ _ _ _ hdef _ ih hc => by
      cases hc with
      | inStruct _ _ _ hdef' hmem =>
          rw [hdef] at hdef'
          injection hdef' with hEq
          injection hEq with hF
          subst hF
          exact ih hmem)
    (fun _ _ _ hdef _ ih hc => by
      cases hc with
      | direct _ _ _ _ hdef' => rw [hdef] at hdef'; cases hdef'
      | inFlatAdt _ _ _ hdef' hmem =>
          rw [hdef] at hdef'
          injection hdef' with hEq
          injection hEq with hV
          subst hV
          exact ih hmem)
    (fun hc => by cases hc)
    (fun _ _ _ _ _ _ ihH ihT hc => by
      cases hc with
      | head _ _ h => exact ihH h
      | tail _ _ h => exact ihT h)
    (fun hc => by cases hc)
    (fun _ _ _ _ _ ihH ihT hc => by
      cases hc with
      | head _ _ h => exact ihH h
      | tail _ _ h => exact ihT h)
    t n h

private theorem monoWT_inLease_implies_noAwait {tenv : TraitEnv} {Γ : MonoCtx} {e : Effect}
    {sh : Bool} {expr : MonoExpr} {t : MonoTy}
    (h : MonoWT tenv Γ true e sh expr t) : MonoNoAwait expr := by
  generalize hl : true = l at h
  induction h with
  | awaitExpr => cases hl
  | directStaticCall _ _ _ _ _ _ ih => exact ih hl
  | lease _ ih => exact ih rfl
  | seq _ _ ih1 ih2 | branch _ _ ih1 ih2 => exact ⟨ih1 hl, ih2 hl⟩
  | loop _ ih => exact ih hl
  | _ => trivial

private theorem monoWT_noLeaseCrossesAwait {tenv : TraitEnv} {Γ : MonoCtx} {l : Bool} {e : Effect}
    {sh : Bool} {expr : MonoExpr} {t : MonoTy}
    (h : MonoWT tenv Γ l e sh expr t) : MonoNoLeaseCrossesAwait expr := by
  induction h with
  | lease hb ih => exact ⟨monoWT_inLease_implies_noAwait hb, ih⟩
  | directStaticCall _ _ _ _ _ _ ih => exact ih
  | awaitExpr _ _ _ _ ih => exact ih
  | seq _ _ ih1 ih2 | branch _ _ ih1 ih2 => exact ⟨ih1, ih2⟩
  | loop _ ih => exact ih
  | _ => trivial

private theorem monoWT_shader_safe {tenv : TraitEnv} {Γ : MonoCtx} {l : Bool} {e : Effect}
    {expr : MonoExpr} {t : MonoTy}
    (h : MonoWT tenv Γ l e true expr t) :
    MonoNoIo expr ∧ MonoNoAwait expr ∧ MonoNoHeapAlloc expr := by
  generalize hsh : true = sh at h
  induction h with
  | ioCall | heapAlloc | awaitExpr => cases hsh
  | directStaticCall _ _ _ _ _ _ ih => exact ih hsh
  | lease _ ih | loop _ ih => exact ih hsh
  | seq _ _ ih1 ih2 | branch _ _ ih1 ih2 =>
      have ⟨a1, b1, c1⟩ := ih1 hsh
      have ⟨a2, b2, c2⟩ := ih2 hsh
      exact ⟨⟨a1, a2⟩, ⟨b1, b2⟩, ⟨c1, c2⟩⟩
  | _ => exact ⟨trivial, trivial, trivial⟩

private theorem monoWT_all_shared_atomic {tenv : TraitEnv} {Γ : MonoCtx} {l : Bool} {e : Effect}
    {sh : Bool} {expr : MonoExpr} {t : MonoTy}
    (h : MonoWT tenv Γ l e sh expr t) : MonoAllSharedAtomic expr := by
  induction h with
  | sharedWrite hatomic => exact hatomic
  | directStaticCall _ _ _ _ _ _ ih => exact ih
  | awaitExpr _ _ _ _ ih => exact ih
  | lease _ ih | loop _ ih => exact ih
  | seq _ _ ih1 ih2 | branch _ _ ih1 ih2 => exact ⟨ih1, ih2⟩
  | _ => trivial

/-- All four Anti-Cartesian Exclusion Laws certified over monomorphized Vuro v2.0 HIR. -/
theorem v20_anti_cartesian_laws_sound : V20AntiCartesianLawsSpec := by
  refine ⟨?_, ?_, ?_, ?_⟩
  · intro env t hwt
    cases hwt with
    | mk n hflat => exact ⟨mono_flatCols_no_rec_adt hflat, ⟨n, hflat⟩⟩
  · intro tenv Γ f hwf
    exact monoWT_noLeaseCrossesAwait hwf.body_wt
  · intro tenv Γ f hsh hwf
    have hpure : f.effect = .pure := hwf.shader_pure hsh
    have hbwf : MonoWT tenv Γ false f.effect true f.body f.retTy := by
      rw [← hsh]
      exact hwf.body_wt
    have ⟨hio, haw, hhp⟩ := monoWT_shader_safe hbwf
    exact ⟨hpure, hio, haw, hhp⟩
  · intro tenv Γ f hwf
    exact monoWT_all_shared_atomic hwf.body_wt

/-! ## 5. Master Certification Theorem (`V2-PLT-01` Oracle Target) -/

/--
Master formal soundness theorem for Vuro v2.0 (`V2-PLT-01`), certifying:
1. Monomorphization preserves typing and capability effects (`monomorph_preserves_types_and_effects`)
2. Monomorphization preserves Auto-SoA flattening & 16B alignment (`monomorph_preserves_soa_layout`)
3. Stackless `async`/`await` conserves linear handles on resume & cancellation (`await_preserves_linear_handles`)
4. `v1.6.0` embedding is conservative (`v16_compat_embedding_sound`)
5. All four Anti-Cartesian Exclusion Laws hold (`v20_anti_cartesian_laws_sound`)
6. Core `v1.6.0` effect commutativity & generational handle ABA immunity remain intact (`VuroFormal.core_soundness`)
-/
theorem vuro2_monomorph_async_sound : Vuro2SoundnessContract :=
  ⟨monomorph_preserves_types_and_effects,
   monomorph_preserves_soa_layout,
   await_preserves_linear_handles,
   v16_compat_embedding_sound,
   v20_anti_cartesian_laws_sound,
   VuroFormal.core_soundness.1,
   VuroFormal.core_soundness.2⟩

end Vuro2Sound
