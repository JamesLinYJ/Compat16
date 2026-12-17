------------------------ MODULE DpmiMemory ------------------------
EXTENDS Naturals, FiniteSets

\* Two nested EXEC clients, two linear pages and an aliased DOS block.
\* A pending call keeps the address of its register buffer across a callback.
\* Neither reservation nor release has to erase the backing RAM.
Clients == 1..2
Pages == 1..2
Kinds == {"absent", "private", "readonly", "alias"}
VARIABLES active, owner, kind, locks, writer, pins, pending
vars == <<active, owner, kind, locks, writer, pins, pending>>

Init ==
    /\ active = 1
    /\ owner = [p \in Pages |-> 0]
    /\ kind = [p \in Pages |-> "absent"]
    /\ locks = [p \in Pages |-> 0]
    /\ writer = [p \in Pages |-> 0]
    /\ pins = 0
    /\ pending = [c \in Clients |-> 0]

Reserve(p) ==
    /\ owner[p] = 0
    /\ owner' = [owner EXCEPT ![p] = active]
    /\ UNCHANGED <<active, kind, locks, writer, pins, pending>>

Pin(k) == IF k = "alias" THEN 1 ELSE 0
Remap(p, k) ==
    /\ owner[p] = active
    /\ k # kind[p]
    /\ k = "absent" => locks[p] = 0
    /\ kind' = [kind EXCEPT ![p] = k]
    /\ pins' = pins + Pin(k) - Pin(kind[p])
    /\ writer' = IF kind[p] \in {"absent","alias"} /\ k \in {"private","readonly"}
                 THEN [writer EXCEPT ![p] = 0] ELSE writer
    /\ UNCHANGED <<active, owner, locks, pending>>

Lock(p, n) ==
    /\ owner[p] = active
    /\ kind[p] # "absent"
    /\ n = locks[p]+1 \/ n+1 = locks[p]
    /\ locks' = [locks EXCEPT ![p] = n]
    /\ UNCHANGED <<active, owner, kind, writer, pins, pending>>

Release(p) ==
    /\ owner[p] = active
    /\ owner' = [owner EXCEPT ![p] = 0]
    /\ kind' = [kind EXCEPT ![p] = "absent"]
    /\ locks' = [locks EXCEPT ![p] = 0]
    /\ pins' = pins - Pin(kind[p])
    /\ UNCHANGED <<active, writer, pending>>

BeginCall(p) ==
    /\ owner[p] = active
    /\ kind[p] \in {"private","alias"}
    /\ pending[active] = 0
    /\ pending' = [pending EXCEPT ![active] = p]
    /\ UNCHANGED <<active, owner, kind, locks, writer, pins>>

\* A callback can revoke access or replace a frame before the return.
\* Writes to an alias affect the pinned DOS block, never the old private RAM.
Resume(p) ==
    /\ pending[active] = p
    /\ pending' = [pending EXCEPT ![active] = 0]
    /\ writer' = IF owner[p] = active /\ kind[p] = "private"
                 THEN [writer EXCEPT ![p] = active] ELSE writer
    /\ UNCHANGED <<active, owner, kind, locks, pins>>

Exec ==
    /\ active = 1
    /\ active' = 2
    /\ UNCHANGED <<owner, kind, locks, writer, pins, pending>>

ChildExit ==
    /\ active = 2
    /\ active' = 1
    /\ owner' = [p \in Pages |-> IF owner[p] = 2 THEN 0 ELSE owner[p]]
    /\ kind' = [p \in Pages |-> IF owner[p] = 2 THEN "absent" ELSE kind[p]]
    /\ locks' = [p \in Pages |-> IF owner[p] = 2 THEN 0 ELSE locks[p]]
    /\ pins' = pins - Cardinality({p \in Pages : owner[p] = 2 /\ kind[p] = "alias"})
    /\ pending' = [pending EXCEPT ![2] = 0]
    /\ UNCHANGED writer

Next == Exec \/ ChildExit \/
    \E p \in Pages :
        \/ Reserve(p) \/ Release(p) \/ BeginCall(p) \/ Resume(p)
        \/ \E k \in Kinds : Remap(p,k)
        \/ \E n \in 0..2 : Lock(p,n)

TypeOK ==
    /\ active \in Clients
    /\ owner \in [Pages -> 0..active]
    /\ kind \in [Pages -> Kinds]
    /\ locks \in [Pages -> 0..2]
    /\ writer \in [Pages -> 0..2]
    /\ pending \in [Clients -> 0..2]
    /\ active = 1 => pending[2] = 0

Consistent ==
    /\ pins = Cardinality({p \in Pages : kind[p] = "alias"})
    /\ \A p \in Pages :
        /\ owner[p] = 0 => kind[p] = "absent"
        /\ locks[p] > 0 => kind[p] # "absent"
        /\ kind[p] \in {"private","readonly"} => writer[p] \in {0,owner[p]}

\* A protected return to a read-only, freed, or aliased page cannot dirty
\* its former private frame. Child cleanup leaves the parent's pages intact.
Preserve ==
    \A p \in Pages :
        /\ (pending[active] = p /\ pending'[active] = 0 /\ kind[p] # "private")
           => writer'[p] = writer[p]
        /\ (active = 2 /\ owner[p] = 1)
           => UNCHANGED <<owner[p],kind[p],locks[p],writer[p]>>
Spec == Init /\ [][Next]_vars
Isolation == [][Preserve]_vars
====================================================================
