----------------------------- MODULE CodeCache -----------------------------
EXTENDS Naturals
\* A block's dependencies are its backing mapping and the bytes on both
\* pages. A candidate captured before a write may be published afterwards.
VARIABLES bytes, mapping, executable, candidate, cached, observed
vars == <<bytes,mapping,executable,candidate,cached,observed>>
Pages == 1..2
Stamp == <<mapping, bytes>>
Empty == <<>>
Init == /\ bytes = [p \in Pages |-> 0] /\ mapping = 0 /\ executable = TRUE
        /\ candidate = Empty /\ cached = Empty /\ observed = Empty
Change ==
    /\ (\/ \E p \in Pages :
              /\ bytes' = [bytes EXCEPT ![p] = 1 - @]
              /\ UNCHANGED <<mapping,executable>>
        \/ /\ mapping' = 1 - mapping /\ UNCHANGED <<bytes,executable>>
        \/ /\ executable' = ~executable /\ UNCHANGED <<bytes,mapping>>)
    /\ observed' = Empty
    /\ UNCHANGED <<candidate,cached>>
Compile ==
    /\ executable /\ candidate' = Stamp
    /\ UNCHANGED <<bytes,mapping,executable,cached,observed>>
Publish ==
    /\ candidate # Empty /\ cached' = candidate /\ candidate' = Empty
    /\ UNCHANGED <<bytes,mapping,executable,observed>>
Dispatch ==
    /\ executable /\ cached # Empty /\ cached[1] = mapping
    /\ \A p \in Pages : cached[2][p] = bytes[p]
    /\ observed' = cached
    /\ UNCHANGED <<bytes,mapping,executable,candidate,cached>>
Next == Change \/ Compile \/ Publish \/ Dispatch
Spec == Init /\ [][Next]_vars
Fresh == observed # Empty => executable /\ observed = Stamp
=============================================================================
