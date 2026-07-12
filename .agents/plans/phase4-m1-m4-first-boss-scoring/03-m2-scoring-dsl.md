# M2 — Predicate Engine + Scoring DSL (`scorer-dsl`)

Owner accept-when list: IMPLEMENTATION-PLAN §M2. DSL semantics are owned by
reference-workload API.md §2 (normative); the JSON-Schema-equivalent gate is
state-scorer API.md §4. Pure crate: no tokio, no I/O.

## 1. Predicate compiler + evaluator

- AST per refwork §2.3 (shared/leaf type from scorer-features §3 note):
  `Leaf{feature, op: eq|ne|lt|le|gt|ge, value: i64}` (decimal or 0x hex ints),
  `Leaf{feature, op: bit_set|bit_clear, bit: 0..=31}`, `all`, `any`, `not`.
- Type checking at compile against `CompiledFeatureMap` (state-scorer API.md
  §4 "semantics not expressible in JSON Schema"):
  - every `feature` ident resolves — error carries the offending predicate
  - predicate features must be `stability: stable` and not `bytes`
  - `bit_set`/`bit_clear` require a `bitflags*` field; `bit` < field width
    in bits (bit ≤ 31 comes from the schema; also reject bit ≥ 8 on
    `bitflags8`, ≥ 16 on `bitflags16le` — stricter than the published JSON
    Schema; note it as a spec observation in the resolution)
  - `popcount` reduce requires `bitflags*`
  - volatile feature in a shaping `expr` = compile **warning** (not error)
- Bytecode: flat postfix `Vec<Op>` per ARCHITECTURE §4.2 (`PushConst`,
  `PushFeat`, cmp ops, `BitSet/BitClear(FieldId, u8)`, `And/Or/Not`,
  `Popcount/Identity(FieldId)`), evaluated on a fixed 16-slot i64 stack, no
  allocation during eval. Comparisons run in the i64 domain: `UInt(u64)`
  values must be compared correctly — decoded numeric values are ≤ 32-bit so
  they always fit i64 exactly; `Flags` compare as their u64 value
  (fits i64 for ≤ 32-bit flags).
- Evaluation is total: no loops/recursion in the bytecode; depth-bound the
  AST at compile (defensive; schema nesting is finite anyway).

## 2. Program compiler

`compile_program(yaml_bytes, &CompiledFeatureMap) ->
Result<CompiledScoringProgram, Vec<ProgramError>>` per ARCHITECTURE §4.4:

- Structural validation exactly per the API.md §4 JSON Schema, implemented in
  Rust (serde structs + explicit checks): required fields, ident patterns,
  bounds (stages 1..=256, shaping ≤64, penalties ≤64, requires ≤8),
  `action: prune` const, `points ≥ 0`, `novelty` block bounds. Unknown
  top-level optional fields ignored (forward compat — no deny_unknown at top
  level); `monotone: false` rejected (reserved in v1).
- `stage.requires` names only **earlier** stages (compile error otherwise);
  store as indices `SmallVec<[u16;4]>`.
- Goal predicate compiled like any other; `novelty` block → `NoveltyMixing`
  {count_weight (default 1.0), visual_weight (default 0.0), visual_tier
  (default off)}. Non-`off` tiers compile with a warning in this phase
  (GPU deferred); mixing math still applies weights (visual part = 0).
- `program_hash` = blake3 of exact artifact bytes.
- Component naming/order for the response contract: stages, then shaping,
  then penalties (`component_names`, `stage_names` in load response, and
  `component_breakdown` order at scoring time).

## 3. Evaluator semantics (refwork §2.2, ARCHITECTURE §4.3)

`evaluate(&CompiledScoringProgram, &DecodedState) -> Evaluation`:

- stage holds ⇔ its `when` is true **and** every `requires` stage holds
  (evaluate in artifact order; requires reference earlier stages only, so a
  single forward pass suffices — store per-stage held flags as you go).
- `progress_score = Σ points of held stages + Σ weight·reduce(expr)`.
- `stage` = highest 1-based index of a held stage, 0 if none.
- `prune` = any penalty `when` holds (verdict only, never affects score).
- `goal_hit` = goal predicate holds.
- Component breakdown: stage → (points if held else 0, unlocked=held);
  shaping → (weight·reduce, unlocked=true); penalty → (0.0, unlocked=its
  `when`).
- `valid_when`-guarded features (review-amended): a predicate leaf
  referencing a feature whose guard failed evaluates **false**; shaping
  `reduce` over a failed-guard feature contributes 0. Beware this is NOT
  conservative under negation — `not{leaf}` over a failed guard evaluates
  true; pin that exact case with a test so the semantics are frozen. This is
  refwork-owned DSL semantics being filled locally: record it as a spec
  question to reference-workload in the resolution's observations section
  (do not silently rely on it).

## 4. Tests + bench (accept-when)

- Unit tests: every op and combinator; nesting; all type/stability compile
  errors (bit_set on non-flags, popcount on non-flags, volatile feature in a
  predicate, `bytes` in a predicate, unknown ident) each asserting the
  offending predicate appears in the error.
- Demo program: compile reference-workload's `scoring/demo-game.yaml`
  (placeholder offsets — semantics only) against a compiled demo feature map
  (`feature-maps/demo-game.yaml` + a synthetic single-range layout covering
  wram). Copy both YAMLs into `testdata/` verbatim (note their source SHA in
  a comment file, refwork `main` @ `4bb7eba`). ≥6 hand-crafted states with
  hand-computed expected scores exercising:
  1. fresh start (no stages) — score 0, stage 0
  2. left start area only — 100, stage 1
  3. area≠0 + upgrade bit0 + 2 upgrade bits set — 100+200+20·? (hand-derive
     popcount shaping: weight 10 × popcount)
  4. first boss + prerequisites — stage 3, points sum exact
  5. death state (`game_mode == 0x19`) — prune=true, score unaffected
  6. credits flag — goal_hit=true, stage 7, all-stage sum
  plus a `requires`-gated synthetic program test (demo has no `requires`):
  gated stage stays inert until its prerequisite holds.
- Property tests (proptest): random generated predicates over a fixed map —
  no panic; purity: same input ⇒ identical output across 10³ evals.
- Criterion bench: 20-stage synthetic program, one core, target ≤ 2 µs/state.
  Commit the bench output (numbers + machine note) under `docs/evidence/m2/`.

## 5. Accept-when checklist

- [ ] DSL unit tests: every op/combinator/nesting/type-error case
- [ ] demo-game.yaml compiles; ≥6 hand-computed score states pass
- [ ] requires-gating, stage reporting, prune, goal verified
- [ ] proptest purity + no-panic green
- [ ] bench ≤ 2 µs/state recorded
- [ ] tell reference-workload M2 landed (their M6 map/program authoring
      validates against this compiler — see 06-…md choreography)
- [ ] close M2 bead with `-r` evidence
