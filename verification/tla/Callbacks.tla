---------------------------- MODULE Callbacks ----------------------------
EXTENDS Naturals, Sequences, FiniteSets
\* One registration, N distinct invocations. A frame can relinquish its
\* source receipt to teardown even if the host already accepted its ACK.
CONSTANT N
Ids == 1..N
VARIABLES stack, phase, stopped, restored, released, acked, pops
vars == <<stack, phase, stopped, restored, released, acked, pops>>
Zero == [i \in Ids |-> 0]
Inc(f,i) == [f EXCEPT ![i] = @ + 1]
Top(i) == Len(stack) > 0 /\ stack[Len(stack)] = i
Active == {stack[j] : j \in 1..Len(stack)}
Init ==
    /\ stack = <<>> /\ pops = <<>> /\ stopped = FALSE
    /\ phase = [i \in Ids |-> "new"]
    /\ restored = Zero /\ released = Zero /\ acked = Zero

Enter(i) ==
    /\ ~stopped /\ phase[i] = "new"
    /\ \A j \in Active : phase[j] = "guest"
    /\ stack' = Append(stack,i)
    /\ phase' = [phase EXCEPT ![i] = "guest"]
    /\ UNCHANGED <<restored,released,acked,pops,stopped>>

Stop == /\ ~stopped /\ stopped' = TRUE
        /\ UNCHANGED <<stack,phase,restored,released,acked,pops>>

\* Validation failure keeps the exact owner until quiescent teardown.
Fail(i) ==
    /\ ~stopped /\ Top(i) /\ phase[i] = "guest"
    /\ phase' = [phase EXCEPT ![i] = "failed"]
    /\ UNCHANGED <<stack,restored,released,acked,pops,stopped>>

Restore(i) ==
    /\ Top(i) /\ (phase[i] = "guest" \/ (stopped /\ phase[i] = "failed"))
    /\ restored' = Inc(restored,i)
    /\ phase' = [phase EXCEPT ![i] = "cleanup"]
    /\ UNCHANGED <<stack,released,acked,pops,stopped>>

Release(i) ==
    /\ Top(i) /\ phase[i] = "cleanup"
    /\ released' = Inc(released,i)
    /\ phase' = [phase EXCEPT ![i] = "clean"]
    /\ UNCHANGED <<stack,restored,acked,pops,stopped>>

Ack(i) ==
    /\ (Top(i) /\ phase[i] = "clean" /\ ~stopped) \/ phase[i] = "pending"
    /\ acked[i] = 0
    /\ acked' = Inc(acked,i)
    /\ UNCHANGED <<stack,phase,restored,released,pops,stopped>>

Pop(i) ==
    /\ Top(i) /\ phase[i] = "clean" /\ (stopped \/ acked[i] = 1)
    /\ stack' = SubSeq(stack,1,Len(stack)-1)
    /\ pops' = Append(pops,i)
    /\ phase' = [phase EXCEPT ![i] = IF stopped THEN "pending" ELSE "done"]
    /\ UNCHANGED <<restored,released,acked,stopped>>

Drain(i) ==
    /\ phase[i] = "pending" /\ acked[i] = 1
    /\ phase' = [phase EXCEPT ![i] = "done"]
    /\ UNCHANGED <<stack,restored,released,acked,pops,stopped>>

Step(i) == Restore(i) \/ Release(i) \/ Ack(i) \/ Pop(i) \/ Drain(i)
Finished == stopped /\ \A i \in Ids : phase[i] \in {"new","done"}
Next == Stop \/ (\E i \in Ids : Enter(i) \/ Fail(i) \/ Step(i))
        \/ (Finished /\ UNCHANGED vars)
\* Failed cleanup/ACK attempts stutter. Progress assumes eventual shutdown
\* and eventual success of continuously enabled cleanup actions.
Spec == Init /\ [][Next]_vars /\ WF_vars(Stop) /\ \A i \in Ids : WF_vars(Step(i))
Ownership ==
    /\ Len(stack) = Cardinality(Active)
    /\ \A i \in Ids :
        /\ (i \in Active) = (phase[i] \in {"guest","failed","cleanup","clean"})
        /\ acked[i] <= released[i] /\ released[i] <= restored[i] /\ restored[i] <= 1
        /\ (phase[i] = "done" => acked[i] = 1)
        /\ (phase[i] = "pending" => stopped /\ released[i] = 1)
        /\ Cardinality({j \in 1..Len(pops) : pops[j] = i}) =
             (IF phase[i] \in {"pending","done"} THEN 1 ELSE 0)
Lifo == \A i \in Active : phase[i] # "guest" => Top(i)
Drained == <>Finished
=============================================================================
