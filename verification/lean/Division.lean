import Std

namespace Compat16

-- For an n-bit destination, use radix = 2^n. The quotient overflows
-- precisely when the high half of the dividend reaches the divisor.
theorem divFits (x d radix : Nat) (hd : 0 < d) (hr : 0 < radix) :
    x / d < radix ↔ x / radix < d := by
  rw [Nat.div_lt_iff_lt_mul hd, Nat.div_lt_iff_lt_mul hr, Nat.mul_comm]

theorem divWriteback (x d radix : Nat) (hd : 0 < d) (hwidth : d < radix)
    (hhi : x / radix < d) :
    x / d < radix ∧ x % d < radix ∧ d * (x / d) + x % d = x := by
  exact ⟨(divFits x d radix hd (by omega)).mpr hhi,
    Nat.lt_trans (Nat.mod_lt x hd) hwidth, Nat.div_add_mod x d⟩

-- With bound = 2^(n-1), negative quotients have one extra representable
-- magnitude. Int.tdiv truncates toward zero, matching IDIV.
theorem idivFits (x d : Int) (bound : Nat) (hd : d ≠ 0) :
    let q := x.tdiv d
    (-(bound : Int) ≤ q ∧ q < (bound : Int)) ↔
      x.natAbs < (if q < 0 then bound + 1 else bound) * d.natAbs := by
  intro q
  have hq : x.natAbs / d.natAbs = q.natAbs := (Int.natAbs_tdiv x d).symm
  rw [← Nat.div_lt_iff_lt_mul (show 0 < d.natAbs by omega), hq]
  split <;> omega

theorem idivRemainder (x d : Int) (hd : d ≠ 0) :
    (x.tmod d).natAbs < d.natAbs ∧
    (0 ≤ x → 0 ≤ x.tmod d) ∧ (x ≤ 0 → x.tmod d ≤ 0) := by
  constructor
  · rw [Int.natAbs_tmod]
    exact Nat.mod_lt _ (by omega)
  · refine ⟨Int.tmod_nonneg d, ?_⟩
    intro hx
    have h := Int.tmod_nonneg d (show 0 ≤ -x by omega)
    rw [Int.neg_tmod] at h
    omega

theorem idivReconstruct (x d : Int) : d * (x.tdiv d) + x.tmod d = x := by
  rw [Int.tmod_def, Int.mul_comm]
  omega

-- The underlying signed 64-bit division would overflow before the guest
-- range check. This exceptional pair cannot fit a 32-bit guest quotient.
theorem idivMin : ¬ ((-(2^63) : Int).tdiv (-1) < 2^31) := by decide

#print axioms divWriteback
#print axioms idivFits
#print axioms idivRemainder
#print axioms idivReconstruct
#print axioms idivMin
end Compat16
