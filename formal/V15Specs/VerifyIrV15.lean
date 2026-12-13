/-!
SPDX-License-Identifier: Apache-2.0

# VURO v1.5 Formal Specification — Alive2-Style Per-Program Translation Validation (VerifyIrV15)

Pure Lean 4.34 (`Init`-only, zero external imports, zero `sorry`, zero custom axioms)
mechanization of:
1. Exact `BitVec 32` wrapping arithmetic, bitwise, shift, comparison, Auto-SoA columnar
   read, and bounded-loop `VuroHIR` semantics (`HExpr`, `HStmt`).
2. Core algebraic, constant-folding, dead-branch, strength-reduction (`x * 2^k = x <<< k`),
   and bounded-loop optimizer soundness (`foldExpr_sound`, `optStmt_sound`).
3. `StaticProven` bounds-check elision soundness (`bounds_elision_sound`).
4. Auto-SoA column-projection and update observational equivalence (`soa_column_projection_equiv`,
   `soa_col_update_equiv`).
5. Reflective per-program translation validation harness (`checkTvExpr`, `checkTvObligation`)
   imported directly by per-program `.lean` witness files emitted by `vuro build --verify-ir`.
-/

namespace V15Specs.VerifyIrV15

abbrev BV32 := BitVec 32
abbrev Env := Nat → BV32
abbrev TableState := Nat → Nat → BV32
abbrev AoSTable := Nat → Nat → BV32

def envSet (env : Env) (slot : Nat) (v : BV32) : Env :=
  fun i => if i == slot then v else env i

inductive HUnOp where
  | neg
  | bitNot
  | boolNot
  deriving DecidableEq, Repr

inductive HBinOp where
  | add | sub | mul
  | bitAnd | bitOr | bitXor
  | shl | shrU | shrS
  | eq | ne | ltS | leS | ltU | leU
  | boolAnd | boolOr
  deriving DecidableEq, Repr

inductive HExpr where
  | const         : BV32 → HExpr
  | var           : Nat → HExpr
  | un            : HUnOp → HExpr → HExpr
  | bin           : HBinOp → HExpr → HExpr → HExpr
  | ite           : HExpr → HExpr → HExpr → HExpr
  | colGet        : Nat → HExpr → HExpr
  | checkedColGet : Nat → HExpr → Bool → HExpr
  deriving DecidableEq, Repr

inductive HStmt where
  | nop
  | set        : Nat → HExpr → HStmt
  | seq        : HStmt → HStmt → HStmt
  | ifStmt     : HExpr → HStmt → HStmt → HStmt
  | forBounded : Nat → BV32 → Nat → HStmt → HStmt
  deriving DecidableEq, Repr

def evalUn (op : HUnOp) (a : BV32) : BV32 :=
  match op with
  | .neg     => -a
  | .bitNot  => ~~~a
  | .boolNot => if a == 0#32 then 1#32 else 0#32

def evalBin (op : HBinOp) (a b : BV32) : BV32 :=
  match op with
  | .add     => a + b
  | .sub     => a - b
  | .mul     => a * b
  | .bitAnd  => a &&& b
  | .bitOr   => a ||| b
  | .bitXor  => a ^^^ b
  | .shl     => a <<< (b.toNat % 32)
  | .shrU    => a >>> (b.toNat % 32)
  | .shrS    => BitVec.sshiftRight a (b.toNat % 32)
  | .eq      => if a == b then 1#32 else 0#32
  | .ne      => if a != b then 1#32 else 0#32
  | .ltS     => if BitVec.slt a b then 1#32 else 0#32
  | .leS     => if BitVec.sle a b then 1#32 else 0#32
  | .ltU     => if BitVec.ult a b then 1#32 else 0#32
  | .leU     => if BitVec.ule a b then 1#32 else 0#32
  | .boolAnd => if a != 0#32 && b != 0#32 then 1#32 else 0#32
  | .boolOr  => if a != 0#32 || b != 0#32 then 1#32 else 0#32

def evalExpr (env : Env) (tbl : TableState) : HExpr → BV32
  | .const v => v
  | .var slot => env slot
  | .un op e => evalUn op (evalExpr env tbl e)
  | .bin op l r => evalBin op (evalExpr env tbl l) (evalExpr env tbl r)
  | .ite c t e => if evalExpr env tbl c != 0#32 then evalExpr env tbl t else evalExpr env tbl e
  | .colGet col idx => tbl col (evalExpr env tbl idx).toNat
  | .checkedColGet col idx _ => tbl col (evalExpr env tbl idx).toNat

/-- Checked semantics distinguishing runtime-guarded vs `StaticProven`-elided column reads. -/
def evalExprChecked (env : Env) (tbl : TableState) (len : Nat) : HExpr → Option BV32
  | .const v => some v
  | .var slot => some (env slot)
  | .un op e => (evalExprChecked env tbl len e).map (evalUn op)
  | .bin op l r => do
      let lv ← evalExprChecked env tbl len l
      let rv ← evalExprChecked env tbl len r
      pure (evalBin op lv rv)
  | .ite c t e => do
      let cv ← evalExprChecked env tbl len c
      if cv != 0#32 then evalExprChecked env tbl len t else evalExprChecked env tbl len e
  | .colGet col idx => do
      let iv ← evalExprChecked env tbl len idx
      if iv.toNat < len then some (tbl col iv.toNat) else none
  | .checkedColGet col idx staticProven => do
      let iv ← evalExprChecked env tbl len idx
      if staticProven then
        some (tbl col iv.toNat)
      else if iv.toNat < len then
        some (tbl col iv.toNat)
      else
        none

def evalFor (step : Env → Env) (varSlot : Nat) : BV32 → Nat → Env → Env
  | _, 0, env => env
  | cur, n + 1, env =>
      let env1 := envSet env varSlot cur
      let env2 := step env1
      evalFor step varSlot (cur + 1#32) n env2

def evalStmt (tbl : TableState) : HStmt → Env → Env
  | .nop, env => env
  | .set slot rhs, env => envSet env slot (evalExpr env tbl rhs)
  | .seq s1 s2, env => evalStmt tbl s2 (evalStmt tbl s1 env)
  | .ifStmt cond t e, env =>
      if evalExpr env tbl cond != 0#32 then evalStmt tbl t env else evalStmt tbl e env
  | .forBounded varSlot start steps body, env =>
      evalFor (evalStmt tbl body) varSlot start steps env

-- ===========================================================================
-- Core BitVec 32 Algebraic & Strength-Reduction Lemmas (Init-only, 0 sorry)
-- ===========================================================================

theorem bv32_add_zero (x : BV32) : x + 0#32 = x := by simp
theorem bv32_zero_add (x : BV32) : 0#32 + x = x := by simp
theorem bv32_sub_zero (x : BV32) : x - 0#32 = x := by simp
theorem bv32_sub_self (x : BV32) : x - x = 0#32 := by simp
theorem bv32_mul_one (x : BV32) : x * 1#32 = x := by simp
theorem bv32_one_mul (x : BV32) : 1#32 * x = x := by simp
theorem bv32_mul_zero (x : BV32) : x * 0#32 = 0#32 := by simp
theorem bv32_zero_mul (x : BV32) : 0#32 * x = 0#32 := by simp
theorem bv32_and_zero (x : BV32) : x &&& 0#32 = 0#32 := by simp
theorem bv32_zero_and (x : BV32) : 0#32 &&& x = 0#32 := by simp
theorem bv32_or_zero (x : BV32) : x ||| 0#32 = x := by simp
theorem bv32_zero_or (x : BV32) : 0#32 ||| x = x := by simp
theorem bv32_xor_zero (x : BV32) : x ^^^ 0#32 = x := by simp
theorem bv32_zero_xor (x : BV32) : 0#32 ^^^ x = x := by simp
theorem bv32_xor_self (x : BV32) : x ^^^ x = 0#32 := by simp
theorem bv32_shl_zero (x : BV32) : x <<< 0 = x := by simp
theorem bv32_shr_zero (x : BV32) : x >>> 0 = x := by simp

theorem bv32_sshiftRight_zero (x : BV32) : BitVec.sshiftRight x 0 = x := by
  simp [BitVec.sshiftRight]

theorem bv32_mul_pow2_eq_shl (x : BV32) (k : Nat) (hk : k < 32) :
    x * (1#32 <<< k) = x <<< k := by
  apply BitVec.eq_of_toNat_eq
  have hlt : 2 ^ k < 2 ^ 32 := Nat.pow_lt_pow_right (by decide) hk
  simp [BitVec.toNat_mul, BitVec.toNat_shiftLeft, Nat.shiftLeft_eq, Nat.mod_eq_of_lt hlt]

theorem bv32_pow2_mul_eq_shl (x : BV32) (k : Nat) (hk : k < 32) :
    (1#32 <<< k) * x = x <<< k := by
  rw [BitVec.mul_comm]
  exact bv32_mul_pow2_eq_shl x k hk

theorem bv32_mul_two_eq_shl1 (x : BV32) : x * 2#32 = x <<< 1 := by
  simpa using bv32_mul_pow2_eq_shl x 1 (by decide)

theorem bv32_mul_four_eq_shl2 (x : BV32) : x * 4#32 = x <<< 2 := by
  simpa using bv32_mul_pow2_eq_shl x 2 (by decide)

theorem bv32_mul_eight_eq_shl3 (x : BV32) : x * 8#32 = x <<< 3 := by
  simpa using bv32_mul_pow2_eq_shl x 3 (by decide)

theorem bv32_mul_sixteen_eq_shl4 (x : BV32) : x * 16#32 = x <<< 4 := by
  simpa using bv32_mul_pow2_eq_shl x 4 (by decide)

-- ===========================================================================
-- Verified HIR Optimization Passes (Factored, Fast, Zero-Explosion Proofs)
-- ===========================================================================

def pow2Shift? (v : BV32) : Option BV32 :=
  if v == 2#32 then some 1#32
  else if v == 4#32 then some 2#32
  else if v == 8#32 then some 3#32
  else if v == 16#32 then some 4#32
  else none

private theorem pow2Shift_mul_sound (x v s : BV32) (h : pow2Shift? v = some s) :
    x * v = x <<< (s.toNat % 32) := by
  unfold pow2Shift? at h
  split at h
  · rename_i hv; have hv' := eq_of_beq hv; injection h with hs; subst hv'; subst hs
    simpa using bv32_mul_two_eq_shl1 x
  · split at h
    · rename_i hv; have hv' := eq_of_beq hv; injection h with hs; subst hv'; subst hs
      simpa using bv32_mul_four_eq_shl2 x
    · split at h
      · rename_i hv; have hv' := eq_of_beq hv; injection h with hs; subst hv'; subst hs
        simpa using bv32_mul_eight_eq_shl3 x
      · split at h
        · rename_i hv; have hv' := eq_of_beq hv; injection h with hs; subst hv'; subst hs
          simpa using bv32_mul_sixteen_eq_shl4 x
        · cases h

def foldAdd (l r : HExpr) : HExpr :=
  if l == .const 0#32 then r
  else if r == .const 0#32 then l
  else .bin .add l r

private theorem foldAdd_sound (env : Env) (tbl : TableState) (l r : HExpr) :
    evalExpr env tbl (foldAdd l r) = evalExpr env tbl l + evalExpr env tbl r := by
  unfold foldAdd
  split
  · rename_i h; have h' := eq_of_beq h; subst h'; simp [evalExpr]
  · split
    · rename_i h; have h' := eq_of_beq h; subst h'; simp [evalExpr]
    · rfl

def foldSub (l r : HExpr) : HExpr :=
  if r == .const 0#32 then l
  else if l == r then .const 0#32
  else .bin .sub l r

private theorem foldSub_sound (env : Env) (tbl : TableState) (l r : HExpr) :
    evalExpr env tbl (foldSub l r) = evalExpr env tbl l - evalExpr env tbl r := by
  unfold foldSub
  split
  · rename_i h; have h' := eq_of_beq h; subst h'; simp [evalExpr]
  · split
    · rename_i h; have h' := eq_of_beq h; subst h'; simp [evalExpr]
    · rfl

def foldMul (l r : HExpr) : HExpr :=
  if l == .const 0#32 || r == .const 0#32 then .const 0#32
  else if l == .const 1#32 then r
  else if r == .const 1#32 then l
  else
    match r with
    | .const v =>
        match pow2Shift? v with
        | some s => .bin .shl l (.const s)
        | none   => .bin .mul l (.const v)
    | _ =>
        match l with
        | .const v =>
            match pow2Shift? v with
            | some s => .bin .shl r (.const s)
            | none   => .bin .mul (.const v) r
        | _ => .bin .mul l r

private theorem foldMul_sound (env : Env) (tbl : TableState) (l r : HExpr) :
    evalExpr env tbl (foldMul l r) = evalExpr env tbl l * evalExpr env tbl r := by
  unfold foldMul
  split
  · rename_i h
    rcases Bool.or_eq_true_iff.mp h with hl | hr
    · have h' := eq_of_beq hl; subst h'; simp [evalExpr]
    · have h' := eq_of_beq hr; subst h'; simp [evalExpr]
  · split
    · rename_i h; have h' := eq_of_beq h; subst h'; simp [evalExpr]
    · split
      · rename_i h; have h' := eq_of_beq h; subst h'; simp [evalExpr]
      · cases r with
        | const v =>
          cases hps : pow2Shift? v with
          | none => simp [hps, evalExpr, evalBin]
          | some s =>
            simp only [hps, evalExpr, evalBin]
            exact (pow2Shift_mul_sound (evalExpr env tbl l) v s hps).symm
        | _ =>
          cases l with
          | const v =>
            cases hps : pow2Shift? v with
            | none => simp [hps, evalExpr, evalBin]
            | some s =>
              simp only [hps, evalExpr, evalBin]
              rw [BitVec.mul_comm v]
              exact (pow2Shift_mul_sound _ v s hps).symm
          | _ => rfl

def foldBitAnd (l r : HExpr) : HExpr :=
  if l == .const 0#32 || r == .const 0#32 then .const 0#32
  else .bin .bitAnd l r

private theorem foldBitAnd_sound (env : Env) (tbl : TableState) (l r : HExpr) :
    evalExpr env tbl (foldBitAnd l r) = evalExpr env tbl l &&& evalExpr env tbl r := by
  unfold foldBitAnd
  split
  · rename_i h
    rcases Bool.or_eq_true_iff.mp h with hl | hr
    · have h' := eq_of_beq hl; subst h'; simp [evalExpr]
    · have h' := eq_of_beq hr; subst h'; simp [evalExpr]
  · rfl

def foldBitOr (l r : HExpr) : HExpr :=
  if l == .const 0#32 then r
  else if r == .const 0#32 then l
  else .bin .bitOr l r

private theorem foldBitOr_sound (env : Env) (tbl : TableState) (l r : HExpr) :
    evalExpr env tbl (foldBitOr l r) = evalExpr env tbl l ||| evalExpr env tbl r := by
  unfold foldBitOr
  split
  · rename_i h; have h' := eq_of_beq h; subst h'; simp [evalExpr]
  · split
    · rename_i h; have h' := eq_of_beq h; subst h'; simp [evalExpr]
    · rfl

def foldBitXor (l r : HExpr) : HExpr :=
  if l == .const 0#32 then r
  else if r == .const 0#32 then l
  else if l == r then .const 0#32
  else .bin .bitXor l r

private theorem foldBitXor_sound (env : Env) (tbl : TableState) (l r : HExpr) :
    evalExpr env tbl (foldBitXor l r) = evalExpr env tbl l ^^^ evalExpr env tbl r := by
  unfold foldBitXor
  split
  · rename_i h; have h' := eq_of_beq h; subst h'; simp [evalExpr]
  · split
    · rename_i h; have h' := eq_of_beq h; subst h'; simp [evalExpr]
    · split
      · rename_i h; have h' := eq_of_beq h; subst h'; simp [evalExpr]
      · rfl

def foldShift (op : HBinOp) (l r : HExpr) : HExpr :=
  if r == .const 0#32 then l else .bin op l r

def foldBin (op : HBinOp) (l r : HExpr) : HExpr :=
  match l, r with
  | .const a, .const b => .const (evalBin op a b)
  | _, _ =>
      match op with
      | .add    => foldAdd l r
      | .sub    => foldSub l r
      | .mul    => foldMul l r
      | .bitAnd => foldBitAnd l r
      | .bitOr  => foldBitOr l r
      | .bitXor => foldBitXor l r
      | .shl    => foldShift .shl l r
      | .shrU   => foldShift .shrU l r
      | .shrS   => foldShift .shrS l r
      | _       => .bin op l r

private theorem foldShift_shl_sound (env : Env) (tbl : TableState) (l r : HExpr) :
    evalExpr env tbl (foldShift .shl l r) = evalBin .shl (evalExpr env tbl l) (evalExpr env tbl r) := by
  unfold foldShift; split
  · rename_i h; have h' := eq_of_beq h; subst h'; simp [evalExpr, evalBin]
  · rfl

private theorem foldShift_shrU_sound (env : Env) (tbl : TableState) (l r : HExpr) :
    evalExpr env tbl (foldShift .shrU l r) = evalBin .shrU (evalExpr env tbl l) (evalExpr env tbl r) := by
  unfold foldShift; split
  · rename_i h; have h' := eq_of_beq h; subst h'; simp [evalExpr, evalBin]
  · rfl

private theorem foldShift_shrS_sound (env : Env) (tbl : TableState) (l r : HExpr) :
    evalExpr env tbl (foldShift .shrS l r) = evalBin .shrS (evalExpr env tbl l) (evalExpr env tbl r) := by
  unfold foldShift; split
  · rename_i h; have h' := eq_of_beq h; subst h'; simp [evalExpr, evalBin]
  · rfl

private theorem foldBin_nonconst_sound (env : Env) (tbl : TableState) (op : HBinOp) (l r : HExpr) :
    evalExpr env tbl (match op with
      | .add    => foldAdd l r
      | .sub    => foldSub l r
      | .mul    => foldMul l r
      | .bitAnd => foldBitAnd l r
      | .bitOr  => foldBitOr l r
      | .bitXor => foldBitXor l r
      | .shl    => foldShift .shl l r
      | .shrU   => foldShift .shrU l r
      | .shrS   => foldShift .shrS l r
      | _       => .bin op l r) = evalBin op (evalExpr env tbl l) (evalExpr env tbl r) := by
  cases op with
  | add    => exact foldAdd_sound env tbl l r
  | sub    => exact foldSub_sound env tbl l r
  | mul    => exact foldMul_sound env tbl l r
  | bitAnd => exact foldBitAnd_sound env tbl l r
  | bitOr  => exact foldBitOr_sound env tbl l r
  | bitXor => exact foldBitXor_sound env tbl l r
  | shl    => exact foldShift_shl_sound env tbl l r
  | shrU   => exact foldShift_shrU_sound env tbl l r
  | shrS   => exact foldShift_shrS_sound env tbl l r
  | _      => rfl

theorem foldBin_sound (env : Env) (tbl : TableState) (op : HBinOp) (l r : HExpr) :
    evalExpr env tbl (foldBin op l r) = evalBin op (evalExpr env tbl l) (evalExpr env tbl r) := by
  cases l with
  | const a =>
    cases r with
    | const b => rfl
    | _ => exact foldBin_nonconst_sound env tbl op (.const a) _
  | _ => exact foldBin_nonconst_sound env tbl op _ r

def foldExpr : HExpr → HExpr
  | .const v => .const v
  | .var slot => .var slot
  | .un op e =>
      match foldExpr e with
      | .const v => .const (evalUn op v)
      | e'       => .un op e'
  | .bin op l r => foldBin op (foldExpr l) (foldExpr r)
  | .ite c t e =>
      let c' := foldExpr c
      let t' := foldExpr t
      let e' := foldExpr e
      match c' with
      | .const v => if v != 0#32 then t' else e'
      | _ => if t' == e' then t' else .ite c' t' e'
  | .colGet col idx => .colGet col (foldExpr idx)
  | .checkedColGet col idx sp => .checkedColGet col (foldExpr idx) sp

theorem foldExpr_sound (env : Env) (tbl : TableState) (e : HExpr) :
    evalExpr env tbl (foldExpr e) = evalExpr env tbl e := by
  induction e with
  | const v => rfl
  | var s => rfl
  | un op e ih =>
    simp only [foldExpr]
    cases h : foldExpr e <;> simp [evalExpr, ← ih, h]
  | bin op l r ihl ihr =>
    simp only [foldExpr, evalExpr]
    rw [foldBin_sound, ihl, ihr]
  | ite c t e ihc iht ihe =>
    simp only [foldExpr, evalExpr]
    rw [← ihc, ← iht, ← ihe]
    cases hc : foldExpr c with
    | const v =>
      simp only [evalExpr]
      by_cases hv : (v != 0#32) = true <;> simp [hv]
    | _ =>
      by_cases hte : foldExpr t == foldExpr e
      · have hEq : foldExpr t = foldExpr e := eq_of_beq hte
        simp [hEq]
      · simp [hte, evalExpr]
  | colGet col idx ih =>
    simp only [foldExpr, evalExpr, ih]
  | checkedColGet col idx sp ih =>
    simp only [foldExpr, evalExpr, ih]

def optStmt : HStmt → HStmt
  | .nop => .nop
  | .set slot rhs => .set slot (foldExpr rhs)
  | .seq s1 s2 =>
      match optStmt s1, optStmt s2 with
      | .nop, s2' => s2'
      | s1', .nop => s1'
      | s1', s2'  => .seq s1' s2'
  | .ifStmt cond t e =>
      let c' := foldExpr cond
      let t' := optStmt t
      let e' := optStmt e
      match c' with
      | .const v => if v != 0#32 then t' else e'
      | _ => if t' == e' then t' else .ifStmt c' t' e'
  | .forBounded varSlot start steps body =>
      match steps with
      | 0 => .nop
      | n + 1 => .forBounded varSlot start (n + 1) (optStmt body)

private theorem evalFor_congr {f g : Env → Env} (h : ∀ e, f e = g e)
    (varSlot : Nat) (start : BV32) (steps : Nat) (env : Env) :
    evalFor f varSlot start steps env = evalFor g varSlot start steps env := by
  induction steps generalizing start env with
  | zero => rfl
  | succ n ih =>
    simp only [evalFor, h]
    exact ih (start + 1#32) (g (envSet env varSlot start))

theorem optStmt_sound (tbl : TableState) (s : HStmt) (env : Env) :
    evalStmt tbl (optStmt s) env = evalStmt tbl s env := by
  induction s generalizing env with
  | nop => rfl
  | set slot rhs =>
    simp only [optStmt, evalStmt, foldExpr_sound]
  | seq s1 s2 ih1 ih2 =>
    simp only [optStmt]
    cases h1 : optStmt s1 <;> cases h2 : optStmt s2 <;>
      simp [evalStmt, ← ih1, ← ih2, h1, h2]
  | ifStmt cond t e iht ihe =>
    simp only [optStmt, evalStmt]
    rw [← foldExpr_sound env tbl cond]
    cases hc : foldExpr cond with
    | const v =>
      simp only [evalExpr]
      by_cases hv : (v != 0#32) = true <;> simp [hv, iht, ihe]
    | _ =>
      by_cases hte : optStmt t == optStmt e
      · have hEq : optStmt t = optStmt e := eq_of_beq hte
        simp only [hte, ↓reduceIte]
        split
        · exact iht env
        · rw [hEq]; exact ihe env
      · simp only [hte, Bool.false_eq_true, ↓reduceIte, evalStmt]
        split
        · exact iht env
        · exact ihe env
  | forBounded varSlot start steps body ih =>
    cases steps with
    | zero => rfl
    | succ n =>
      simp only [optStmt, evalStmt]
      exact evalFor_congr ih varSlot start (n + 1) env

-- ===========================================================================
-- Bounds-Check Elision Soundness (when StaticProven holds)
-- ===========================================================================

/-- When linear-interval analysis proves `idx < len` (`StaticProven`), eliding the runtime
    bounds check produces the exact same checked result as executing the bounds check. -/
theorem bounds_elision_sound (env : Env) (tbl : TableState) (len col : Nat) (idx : HExpr)
    (hidx : evalExprChecked env tbl len idx = some (evalExpr env tbl idx))
    (hproven : (evalExpr env tbl idx).toNat < len) :
    evalExprChecked env tbl len (.checkedColGet col idx true) =
    evalExprChecked env tbl len (.checkedColGet col idx false) := by
  simp [evalExprChecked, hidx, hproven]

-- ===========================================================================
-- Auto-SoA Column-Projection & Mutation Equivalence
-- ===========================================================================

def toSoA (aos : AoSTable) : TableState := fun col row => aos row col

def aosSet (aos : AoSTable) (row col : Nat) (v : BV32) : AoSTable :=
  fun r c => if r == row && c == col then v else aos r c

def soaSet (soa : TableState) (col row : Nat) (v : BV32) : TableState :=
  fun c r => if c == col && r == row then v else soa c r

theorem soa_column_projection_equiv (aos : AoSTable) (col row : Nat) :
    toSoA aos col row = aos row col := rfl

theorem soa_col_update_equiv (aos : AoSTable) (col row : Nat) (v : BV32) (c r : Nat) :
    soaSet (toSoA aos) col row v c r = toSoA (aosSet aos row col v) c r := by
  simp only [soaSet, toSoA, aosSet]
  cases hc : (c == col) <;> cases hr : (r == row) <;> rfl

-- ===========================================================================
-- Reflective Per-Program Translation Validation Harness
-- ===========================================================================

def ExprEquiv (pre post : HExpr) : Prop :=
  ∀ (env : Env) (tbl : TableState), evalExpr env tbl pre = evalExpr env tbl post

def StmtEquiv (pre post : HStmt) (retSlot : Nat) : Prop :=
  ∀ (env : Env) (tbl : TableState), evalStmt tbl pre env retSlot = evalStmt tbl post env retSlot

def checkTvExpr (pre post : HExpr) : Bool :=
  decide (foldExpr pre = foldExpr post)

theorem checkTvExpr_sound (pre post : HExpr) (h : checkTvExpr pre post = true) :
    ExprEquiv pre post := by
  intro env tbl
  have hEq : foldExpr pre = foldExpr post := of_decide_eq_true h
  rw [← foldExpr_sound env tbl pre, ← foldExpr_sound env tbl post, hEq]

def checkTvObligation (pre post : HStmt) : Bool :=
  decide (optStmt pre = optStmt post)

theorem checkTvObligation_sound (pre post : HStmt) (retSlot : Nat)
    (h : checkTvObligation pre post = true) :
    StmtEquiv pre post retSlot := by
  intro env tbl
  have hEq : optStmt pre = optStmt post := of_decide_eq_true h
  have hEnv : evalStmt tbl pre env = evalStmt tbl post env := by
    rw [← optStmt_sound tbl pre env, ← optStmt_sound tbl post env, hEq]
  exact congrFun hEnv retSlot

/-- Master soundness theorem bundling expression optimization, statement/loop optimization,
    `StaticProven` bounds-check elision, Auto-SoA projection equivalence, and reflective TV. -/
theorem verify_ir_v15_master_sound (env : Env) (tbl : TableState) (aos : AoSTable)
    (len col row : Nat) (e idx : HExpr) (s pre post : HStmt) (retSlot : Nat)
    (hidx : evalExprChecked env tbl len idx = some (evalExpr env tbl idx))
    (hproven : (evalExpr env tbl idx).toNat < len)
    (htv : checkTvObligation pre post = true) :
    evalExpr env tbl (foldExpr e) = evalExpr env tbl e ∧
    evalStmt tbl (optStmt s) env = evalStmt tbl s env ∧
    evalExprChecked env tbl len (.checkedColGet col idx true) =
      evalExprChecked env tbl len (.checkedColGet col idx false) ∧
    toSoA aos col row = aos row col ∧
    StmtEquiv pre post retSlot :=
  ⟨foldExpr_sound env tbl e,
   optStmt_sound tbl s env,
   bounds_elision_sound env tbl len col idx hidx hproven,
   soa_column_projection_equiv aos col row,
   checkTvObligation_sound pre post retSlot htv⟩

#print axioms bv32_mul_pow2_eq_shl
#print axioms foldExpr_sound
#print axioms optStmt_sound
#print axioms bounds_elision_sound
#print axioms soa_col_update_equiv
#print axioms checkTvExpr_sound
#print axioms checkTvObligation_sound
#print axioms verify_ir_v15_master_sound

end V15Specs.VerifyIrV15
