----------------------------- MODULE Claim -----------------------------
EXTENDS Naturals, FiniteSets
CONSTANT Atomic
VARIABLES ready, running
workers == {"Agent", "Chat"}
Init == /\ ready = {}
        /\ running = {}
Observe(w) == /\ running = {}
              /\ ready' = ready \cup {w}
              /\ UNCHANGED running
ClaimJob(w) == /\ w \in ready
               /\ (~Atomic \/ running = {})
               /\ running' = running \cup {w}
               /\ ready' = ready \ {w}
Next == \/ \E w \in workers : Observe(w) \/ ClaimJob(w)
        \/ /\ running # {}
           /\ UNCHANGED <<ready, running>>
OneOwner == Cardinality(running) <= 1
========================================================================
