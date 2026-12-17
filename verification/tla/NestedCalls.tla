---------------------------- MODULE NestedCalls ----------------------------
EXTENDS Naturals, Sequences, FiniteSets
\* Abstract nested host calls. One waiting STA pumps commands for a
\* reentrant guest callback. Close seals admission, then cancels inside-out.
CONSTANT Depth
Ids == 1..Depth
VARIABLES stack, stage, sealed, delivered, cancelled, acknowledged
vars == <<stack,stage,sealed,delivered,cancelled,acknowledged>>
Top(i) == Len(stack) > 0 /\ stack[Len(stack)] = i
Live == {stack[k] : k \in 1..Len(stack)}
Zero == [i \in Ids |-> 0]
Init ==
    /\ stack = <<1>> /\ sealed = FALSE
    /\ stage = [i \in Ids |-> IF i = 1 THEN "request" ELSE "unused"]
    /\ delivered = Zero /\ cancelled = Zero /\ acknowledged = Zero
Dispatch(i) ==
    /\ ~sealed /\ Top(i) /\ stage[i] = "request"
    /\ stage' = [stage EXCEPT ![i] = "waiting"]
    /\ UNCHANGED <<stack,sealed,delivered,cancelled,acknowledged>>
Pump(i) ==
    /\ ~sealed /\ Top(i) /\ stage[i] = "waiting"
    /\ i < Depth /\ stage[i+1] = "unused"
    /\ stack' = Append(stack, i+1)
    /\ stage' = [stage EXCEPT ![i+1] = "request"]
    /\ UNCHANGED <<sealed,delivered,cancelled,acknowledged>>
Seal ==
    /\ ~sealed /\ sealed' = TRUE
    /\ UNCHANGED <<stack,stage,delivered,cancelled,acknowledged>>
Terminal(i) ==
    /\ Top(i) /\ (stage[i] = "waiting" \/ (sealed /\ stage[i] = "request"))
    /\ delivered' = IF sealed THEN delivered ELSE [delivered EXCEPT ![i] = @ + 1]
    /\ cancelled' = IF sealed THEN [cancelled EXCEPT ![i] = @ + 1] ELSE cancelled
    /\ stage' = [stage EXCEPT ![i] = "terminal"]
    /\ UNCHANGED <<stack,sealed,acknowledged>>
Ack(i) ==
    /\ Top(i) /\ stage[i] = "terminal"
    /\ acknowledged' = [acknowledged EXCEPT ![i] = @ + 1]
    /\ stage' = [stage EXCEPT ![i] = "acked"]
    /\ UNCHANGED <<stack,sealed,delivered,cancelled>>
Retire(i) ==
    /\ Top(i) /\ stage[i] = "acked"
    /\ stack' = SubSeq(stack,1,Len(stack)-1)
    /\ stage' = [stage EXCEPT ![i] = "done"]
    /\ UNCHANGED <<sealed,delivered,cancelled,acknowledged>>
Service(i) == Dispatch(i) \/ Terminal(i) \/ Ack(i) \/ Retire(i)
Next == Seal \/ (\E i \in Ids : Pump(i) \/ Service(i))
        \/ (stack = <<>> /\ UNCHANGED vars)
Spec == Init /\ [][Next]_vars /\ \A i \in Ids : WF_vars(Service(i))
OneResult ==
    /\ Len(stack) = Cardinality(Live)
    /\ \A i \in Ids :
        /\ (i \in Live) = (stage[i] \notin {"unused","done"})
        /\ (i \in Live /\ ~Top(i) => stage[i] = "waiting")
        /\ delivered[i] + cancelled[i] <= 1
        /\ acknowledged[i] <= delivered[i] + cancelled[i]
        /\ (stage[i] = "done" => acknowledged[i] = 1)
Responds == \A i \in Ids : (i \in Live) ~> (stage[i] = "done")
=============================================================================
