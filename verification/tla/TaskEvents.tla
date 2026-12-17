-------------------------- MODULE TaskEvents --------------------------
EXTENDS Naturals
\* WaitEvent binds a task before yielding. USER readiness cannot consume
\* its task event. A retry after the consume step must skip that step.
CONSTANT Tasks
VARIABLES phase, sent, taken, pending, ready, result, yielded
vars == <<phase,sent,taken,pending,ready,result,yielded>>
Zero == [t \in Tasks |-> 0]
Init == /\ sent = Zero /\ taken = Zero /\ pending = Zero
        /\ phase = [t \in Tasks |-> "waiting"]
        /\ result = [t \in Tasks |-> 65536] \* outside the WORD range
        /\ ready = FALSE /\ yielded = {}
Post(t) ==
    /\ sent[t] < 2
    /\ sent' = [sent EXCEPT ![t] = @ + 1]
    /\ pending' = [pending EXCEPT ![t] = @ + 1]
    /\ UNCHANGED <<phase,taken,ready,result,yielded>>
Hint == /\ ready' = ~ready
        /\ UNCHANGED <<phase,sent,taken,pending,result,yielded>>
Yield(t) ==
    /\ phase[t] = "waiting" /\ pending[t] = 0 /\ t \notin yielded
    /\ yielded' = yielded \cup {t}
    /\ UNCHANGED <<phase,sent,taken,pending,ready,result>>
Take(t) ==
    /\ phase[t] = "waiting" /\ pending[t] > 0
    /\ taken' = [taken EXCEPT ![t] = @ + 1]
    /\ pending' = [pending EXCEPT ![t] = @ - 1]
    /\ phase' = [phase EXCEPT ![t] = "consumed"]
    /\ UNCHANGED <<sent,ready,result,yielded>>
Resume(t) ==
    /\ phase[t] = "consumed"
    /\ result' = [result EXCEPT ![t] = IF t \in yielded THEN 255 ELSE 0]
    /\ phase' = [phase EXCEPT ![t] = "returned"]
    /\ UNCHANGED <<sent,taken,pending,ready,yielded>>
Advance(t) == Take(t) \/ Resume(t)
Next == Hint \/ \E t \in Tasks : Post(t) \/ Yield(t) \/ Advance(t)
Spec == Init /\ [][Next]_vars /\ \A t \in Tasks : WF_vars(Advance(t))
Accounting == \A t \in Tasks :
    /\ sent[t] = pending[t] + taken[t]
    /\ taken[t] = (IF phase[t] = "waiting" THEN 0 ELSE 1)
    /\ (phase[t] = "returned" => result[t] = (IF t \in yielded THEN 255 ELSE 0))
    /\ (phase[t] # "returned" => result[t] = 65536)
Progress == \A t \in Tasks : (sent[t] > 0) ~> (phase[t] = "returned")
========================================================================
