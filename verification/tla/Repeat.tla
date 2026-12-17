----------------------------- MODULE Repeat -----------------------------
EXTENDS Integers
\* Small executable specification of MOVSB, REPE CMPSB and REPNE CMPSB.
\* A 4-bit index wraps at 16. An A20-like gate aliases the two banks of 8.
\* The scalar machine reads the live RAM after every store. Only the
\* accelerator uses a snapshot, and only for a certified window.
VARIABLES op, direction, policy, scalar, fast
vars == <<op, direction, policy, scalar, fast>>
RAM == 0..7
Layouts == {<<0,4>>, <<3,7>>, <<0,8>>, <<1,10>>, <<10,1>>, <<12,3>>,
            <<7,3>>, <<8,15>>, <<15,0>>, <<0,15>>, <<6,7>>, <<3,12>>}
Images == {[i \in RAM |-> i], [i \in RAM |-> i % 2],
           [i \in RAM |-> IF i = 6 THEN 1 ELSE 0]}
State(p, n, m) == [src |-> p[1], dst |-> p[2], left |-> n,
                    ram |-> m, zf |-> FALSE, status |-> "run"]
Init ==
    /\ op \in {"move","while-equal","while-different"}
    /\ direction \in {-1,1}
    /\ policy \in {"plain","rom","step"}
    /\ scalar \in {State(p,n,m) : p \in Layouts, n \in 0..5, m \in Images}
    /\ fast = scalar

Done(s) == s.left = 0 \/ s.status # "run"
Index(x,i) == (x + direction*i + 16) % 16
Physical(x,i) == Index(x,i) % 8
Protected(i) == policy = "rom" /\ i = 5
One(s) ==
    IF Done(s) THEN s
    ELSE LET a == s.src % 8
             b == s.dst % 8
             eq == s.ram[a] = s.ram[b]
             stop == (op = "while-equal" /\ ~eq) \/ (op = "while-different" /\ eq)
         IN IF op = "move" /\ Protected(b) THEN [s EXCEPT !.status = "fault"]
            ELSE [src |-> (s.src + direction + 16) % 16,
                  dst |-> (s.dst + direction + 16) % 16, left |-> s.left-1,
                  ram |-> IF op = "move" THEN [s.ram EXCEPT ![b] = s.ram[a]] ELSE s.ram,
                  zf |-> IF op = "move" THEN s.zf ELSE eq,
                  status |-> IF stop THEN "compare" ELSE IF policy = "step" THEN "trap" ELSE "run"]
Reference(s,n) == IF n = 1 THEN One(s)
                  ELSE IF n = 2 THEN One(One(s)) ELSE One(One(One(s)))

Offsets(n) == 0..(n-1)
Window(x,n) == {Physical(x,i) : i \in Offsets(n)}
Contiguous(x,n) == \A i \in Offsets(n) : Physical(x,i) = (x % 8) + direction*i
Eligible(s,n) ==
    /\ n >= 2 /\ policy # "step"
    /\ Contiguous(s.src,n) /\ Contiguous(s.dst,n)
    /\ op = "move" =>
        /\ Window(s.src,n) \cap Window(s.dst,n) = {}
        /\ \A b \in Window(s.dst,n) : ~Protected(b)
Batch(s,n) ==
    LET equal(i) == s.ram[Physical(s.src,i)] = s.ram[Physical(s.dst,i)]
        stops == {i \in Offsets(n) : op # "move" /\ equal(i) # (op = "while-equal")}
        k == IF stops = {} THEN n ELSE 1 + (CHOOSE j \in stops : \A i \in stops : j <= i)
        address(b) == CHOOSE i \in Offsets(n) : Physical(s.dst,i) = b
        snapshot == [b \in RAM |-> IF b \in Window(s.dst,n)
                                    THEN s.ram[Physical(s.src,address(b))] ELSE s.ram[b]]
    IN [src |-> Index(s.src,k), dst |-> Index(s.dst,k), left |-> s.left-k,
        ram |-> IF op = "move" THEN snapshot ELSE s.ram,
        zf |-> IF op = "move" THEN s.zf ELSE equal(k-1),
        status |-> IF stops = {} THEN "run" ELSE "compare"]
Next ==
    \/ /\ Done(fast) /\ UNCHANGED vars
    \/ /\ ~Done(fast)
       /\ UNCHANGED <<op,direction,policy>>
       /\ LET n == IF fast.left > 3 THEN 3 ELSE fast.left
              use == Eligible(fast,n)
          IN /\ fast' = IF use THEN Batch(fast,n) ELSE One(fast)
             /\ scalar' = Reference(scalar, IF use THEN n ELSE 1)
Spec == Init /\ [][Next]_vars /\ WF_vars(Next)
Agrees == fast = scalar
Progress == <>Done(fast)
=============================================================================
