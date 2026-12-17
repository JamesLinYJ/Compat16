module
prelude
public import Expected
import Anneal.MirWp

namespace Proof
open Trusted.MirAst Trusted.MirSemantics Anneal.MirWp

-- Reduce the captured MIR for every combination of three flag bits.
theorem execute (z s o : Bool) :
    execProg (entryProgForBody Captured.program 0) 32 (Spec.query z s o)
      (fun out => out = Spec.expected z s o) := by
  cases z <;> cases s <;> cases o <;> rfl

theorem correct : Spec.signedBranch Captured.program := by
  intro z s o
  have ⟨post, terminates, out, returned, result⟩ :=
    wellFormed_and_spec_of_wp (entryProgForBody Captured.program 0)
      (Spec.query z s o) 32 (fun v => v = Spec.expected z s o)
      (wpProg_of_execProg (execute z s o))
  exact ⟨post, terminates, result ▸ returned⟩

public theorem verify : Expected.claim := by
  refine ⟨rfl, rfl, rfl, rfl, rfl, rfl, ?_, correct⟩
  intro id body found
  cases id with
  | zero =>
    have same : Captured.program.bodies[0] = body := Option.some.inj found
    subst body
    refine ⟨found, rfl, ?_⟩
    intro args valid _
    have shape : checkArgsMatch args [.bool, .bool, .bool] = true := valid
    let ⟨a, xs, ha, va, rest⟩ := checkArgsMatch_cons_iff.mp shape
    let ⟨b, ys, hb, vb, tail⟩ := checkArgsMatch_cons_iff.mp rest
    let ⟨c, zs, hc, vc, last⟩ := checkArgsMatch_cons_iff.mp tail
    let ⟨z, hz⟩ := checkVal_bool_iff.mp va
    let ⟨s, hs⟩ := checkVal_bool_iff.mp vb
    let ⟨o, ho⟩ := checkVal_bool_iff.mp vc
    rw [ha, hb, hc, checkArgsMatch_nil_iff.mp last, hz, hs, ho]
    exact (correct z s o).1.1
  | succ id => cases found
end Proof
