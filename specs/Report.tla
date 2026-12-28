----------------------------- MODULE Report -----------------------------
EXTENDS Naturals, FiniteSets
CONSTANTS MaxCalls, StoreSnapshot, AckChecksCount
VARIABLES local, dirty, server, reports, acks

vars == <<local, dirty, server, reports, acks>>

\* One member, one workspace, one source. local is the number of runs counted
\* in the workspace and server the number the team service holds for it.
\* dirty says that the workspace still has something to report. reports and
\* acks are the messages under way. A message stays in its set after it is
\* delivered, so it can arrive twice, late or after a newer one. It can also
\* be lost. A client or a service that dies between two steps is the same as
\* a message that never arrives, because each step is one transaction.
Init == /\ local = 0
        /\ dirty = FALSE
        /\ server = 0
        /\ reports = {}
        /\ acks = {}

\* A filter run adds one to the counter and marks it for reporting.
Use == /\ local < MaxCalls
       /\ local' = local + 1
       /\ dirty' = TRUE
       /\ UNCHANGED <<server, reports, acks>>

\* The report carries the whole count so far, not the difference.
Send == /\ dirty
        /\ reports' = reports \cup {local}
        /\ UNCHANGED <<local, dirty, server, acks>>

\* The service keeps a count only if it is higher than the one it has.
\* It answers every report, also one it has seen before.
Receive(n) ==
    /\ n \in reports
    /\ server' = IF StoreSnapshot
                    THEN IF n > server THEN n ELSE server
                    ELSE server + n
    /\ acks' = acks \cup {n}
    /\ UNCHANGED <<local, dirty, reports>>

\* The workspace clears its mark only if the count has not moved since the
\* report that this answer belongs to.
Acknowledge(n) ==
    /\ n \in acks
    /\ dirty' = IF AckChecksCount /\ n # local THEN dirty ELSE FALSE
    /\ UNCHANGED <<local, server, reports, acks>>

LoseReport(n) == /\ n \in reports
                 /\ reports' = reports \ {n}
                 /\ UNCHANGED <<local, dirty, server, acks>>
LoseAck(n) == /\ n \in acks
              /\ acks' = acks \ {n}
              /\ UNCHANGED <<local, dirty, server, reports>>

\* Every run is counted, reported and acknowledged, and no message is left.
Done == /\ local = MaxCalls
        /\ ~dirty
        /\ reports = {}
        /\ acks = {}

Counts == 0..MaxCalls
Next == \/ Use
        \/ Send
        \/ \E n \in Counts : Receive(n) \/ LoseReport(n)
        \/ \E n \in Counts : Acknowledge(n) \/ LoseAck(n)
        \/ Done /\ UNCHANGED vars

\* The service never holds more than was counted: nothing is counted twice.
\* A workspace with nothing left to report has reported everything: nothing
\* is lost. With StoreSnapshot = FALSE a report that arrives twice breaks the
\* first. With AckChecksCount = FALSE an answer that arrives after another
\* run breaks the second.
Exact == /\ server <= local
         /\ (~dirty => server = local)

\* Messages may be lost any number of times, but not every time. A member who
\* keeps reporting is then fully counted in the end, and stays so.
Spec == Init /\ [][Next]_vars /\ WF_vars(Use) /\ SF_vars(Send)
             /\ \A n \in Counts : SF_vars(Receive(n)) /\ SF_vars(Acknowledge(n))
Settles == <>[](server = local /\ ~dirty)
========================================================================
