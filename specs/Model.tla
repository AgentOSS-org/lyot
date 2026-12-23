----------------------------- MODULE Model -----------------------------
EXTENDS Naturals
CONSTANT CheckExpected
VARIABLES head, base, result

Editors == 1..2
vars == <<head, base, result>>

\* head is the current profile revision. base[i] is editor i's last read.
\* Each editor reads once and submits once. The model considers both orders
\* of the reads and submissions, with no other writers, crashes or retries.
Init == /\ head = 1
        /\ base = <<0, 0>>
        /\ result = <<"idle", "idle">>

Read(i) ==
    /\ result[i] = "idle"
    /\ base' = [base EXCEPT ![i] = head]
    /\ result' = [result EXCEPT ![i] = "ready"]
    /\ UNCHANGED head

\* The immediate transaction serializes the comparison and append.
Submit(i) ==
    /\ result[i] = "ready"
    /\ UNCHANGED base
    /\ IF ~CheckExpected \/ base[i] = head
          THEN /\ result' = [result EXCEPT ![i] = "saved"]
               /\ head' = head + 1
          ELSE /\ result' = [result EXCEPT ![i] = "conflict"]
               /\ UNCHANGED head

Done == \A i \in Editors : result[i] \in {"saved", "conflict"}
Next == \/ \E i \in Editors : Read(i) \/ Submit(i)
        \/ Done /\ UNCHANGED vars

\* Both saves must succeed if the second editor reads after the first save.
\* When both read revision 1, only one save can advance head. With
\* CheckExpected = FALSE the counterexample Read(1), Read(2), Submit(1),
\* Submit(2) reaches head = 3 with both bases equal to 1.
OneAppendPerBase ==
    /\ (result = <<"saved", "saved">> => base[1] # base[2])
    /\ head = 1 + (IF result[1] = "saved" THEN 1 ELSE 0)
                + (IF result[2] = "saved" THEN 1 ELSE 0)
    /\ (Done => head > 1)

\* Every nonterminal step advances one editor. Weak fairness rules out
\* stuttering forever while any read or submission remains available.
Spec == Init /\ [][Next]_vars /\ WF_vars(Next)
Progress == <>Done
========================================================================
