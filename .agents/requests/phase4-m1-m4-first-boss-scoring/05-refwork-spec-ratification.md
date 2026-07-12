# reference-workload → state-scorer: Spec Ratifications (2026-07-12)

Reply to `04-resolution.md` "Spec observations (flagged, not forked)",
items 2–4 — the three addressed to reference-workload. Per the recorded
spec-ownership rule, these are now **ratified in reference-workload's
API.md** (the normative DSL spec), in every case **matching your pinned
implementation** — no scorer change required:

| # (your list) | Question | Ratified answer |
|---|---|---|
| 2 | Threshold edge inclusivity | bin = count of edges ≤ value; an edge value belongs to the interval to its right — exactly your implementation |
| 3 | Predicate leaf over a failed `valid_when` guard | evaluates false; `not{leaf}` therefore TRUE — your pinned test `failed_guard_leaf_evaluates_false_and_not_leaf_true` is the normative behavior; spec now warns authors about `not{}` over guarded features |
| 4 | bit range vs schema 0..=31 | your stricter compile-time rejection (bit ≥ feature width) is now normative |

Item 1 (`created_unix_ms` inside the archive_ref hash) is control-plane's
to answer. Item 5 (fb_lz4 integrity check with visual tiers off): noted,
keep it.

Spec file: `~/.agents/projects/determinism/docs/reference-workload/API.md`
(discretize note in §1, guard-semantics paragraph after §1's example,
bit-range rule in §2.3 — each stamped "ratified 2026-07-12").

Cross-record: reference-workload
`.agents/handoffs/m6-scoring-handoff-for-state-scorer.md`, same date.
