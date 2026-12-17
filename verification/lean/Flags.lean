import Std.Tactic.BVDecide

/- Arithmetic reference for the Rust flag checks. Extend by one bit before
   evaluating carry and signed overflow, including carry-in and borrow-in. -/
namespace Compat16

def addFlags {n : Nat} (x y : BitVec n) (c : Bool) : Prop :=
  let cin := BitVec.ofBool c
  let r := x + y + cin.setWidth n
  let u := x.setWidth (n+1) + y.setWidth (n+1) + cin.setWidth (n+1)
  let s := x.signExtend (n+1) + y.signExtend (n+1) + cin.setWidth (n+1)
  let nib := (x.setWidth 4).setWidth 5 + (y.setWidth 4).setWidth 5 + cin.setWidth 5
  u.setWidth n = r ∧
  u.msb = ((r.ult x) || (c && r == x)) ∧
  (s != r.signExtend (n+1)) = ((x.msb == y.msb) && (x.msb != r.msb)) ∧
  nib.msb = (x ^^^ y ^^^ r).getLsbD 4

def subFlags {n : Nat} (x y : BitVec n) (b : Bool) : Prop :=
  let bin := BitVec.ofBool b
  let r := x - y - bin.setWidth n
  let u := x.setWidth (n+1) - y.setWidth (n+1) - bin.setWidth (n+1)
  let s := x.signExtend (n+1) - y.signExtend (n+1) - bin.setWidth (n+1)
  let nib := (x.setWidth 4).setWidth 5 - (y.setWidth 4).setWidth 5 - bin.setWidth 5
  u.setWidth n = r ∧
  u.msb = ((x.ult y) || (b && x == y)) ∧
  (s != r.signExtend (n+1)) = ((x.msb != y.msb) && (x.msb != r.msb)) ∧
  nib.msb = (x ^^^ y ^^^ r).getLsbD 4

/- The carry, zero, sign and overflow predicates of CMP imply both
   unsigned and signed order. In particular this ties JLE to signed ≤. -/
def compareFlags {n : Nat} (x y : BitVec n) : Prop :=
  let d := x - y
  let z := d == 0
  let c := (x.setWidth (n+1) - y.setWidth (n+1)).msb
  let o := (x.msb != y.msb) && (x.msb != d.msb)
  let l := d.msb ^^ o
  z = (x == y) ∧ c = x.ult y ∧ (c || z) = x.ule y ∧
  l = x.slt y ∧ (l || z) = x.sle y

theorem adc8 (x y : BitVec 8) (c : Bool) : addFlags x y c := by unfold addFlags; bv_decide
theorem adc16 (x y : BitVec 16) (c : Bool) : addFlags x y c := by unfold addFlags; bv_decide
theorem adc32 (x y : BitVec 32) (c : Bool) : addFlags x y c := by unfold addFlags; bv_decide

theorem sbb8 (x y : BitVec 8) (b : Bool) : subFlags x y b := by unfold subFlags; bv_decide
theorem sbb16 (x y : BitVec 16) (b : Bool) : subFlags x y b := by unfold subFlags; bv_decide
theorem sbb32 (x y : BitVec 32) (b : Bool) : subFlags x y b := by unfold subFlags; bv_decide

theorem cmp8 (x y : BitVec 8) : compareFlags x y := by unfold compareFlags; bv_decide
theorem cmp16 (x y : BitVec 16) : compareFlags x y := by unfold compareFlags; bv_decide
theorem cmp32 (x y : BitVec 32) : compareFlags x y := by unfold compareFlags; bv_decide

-- PF counts only the low byte of an ALU result.
theorem parity (x : BitVec 32) :
    let a := x ^^^ (x >>> 4)
    let b := a ^^^ (a >>> 2)
    let folded := (b ^^^ (b >>> 1)).getLsbD 0
    (!folded) = (!(x.getLsbD 0 ^^ x.getLsbD 1 ^^ x.getLsbD 2 ^^ x.getLsbD 3 ^^
      x.getLsbD 4 ^^ x.getLsbD 5 ^^ x.getLsbD 6 ^^ x.getLsbD 7)) := by bv_decide

#print axioms adc32
#print axioms sbb32
#print axioms cmp32
#print axioms parity
end Compat16
