module
prelude
public import Trusted.MirSemantics

@[expose] public section
namespace Spec
open Trusted.MirAst Trusted.MirSemantics

def query (zf sf ofl : Bool) : Query :=
  { args := [.bool zf, .bool sf, .bool ofl] }

-- A strict positive difference is nonzero with matching sign and overflow.
def expected (zf sf ofl : Bool) : TerminalOut :=
  .returned ⟨.bool (!(!zf && (sf == ofl))), ⟨[]⟩⟩

noncomputable def signedBranch (p : Program) : Prop :=
  ∀ zf sf ofl : Bool,
    let entry := entryProgForBody p 0
    let q := query zf sf ofl
    let ret := expected zf sf ofl
    SatisfiesPost entry q (fun out => out = ret) ∧
      (¬ Diverges entry q) ∧ Behavior entry q ret

noncomputable def specs : Specs := ⟨fun _ _ => True, signedBranch⟩
end Spec
end
