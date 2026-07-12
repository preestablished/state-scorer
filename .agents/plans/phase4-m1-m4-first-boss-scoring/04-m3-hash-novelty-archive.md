# M3 — Canonical Hash, Cells, Count Archive, Goal (`scorer-novelty`)

Owner accept-when list: IMPLEMENTATION-PLAN §M3. The volatile-byte-invariance
and cross-arch key-value assertions are Phase 4 exit-gate-2 semantics — P0.
Pure crate.

## 1. Canonical state hash (ARCHITECTURE §5, normative)

```
H = BLAKE3-256(
      "determinism.state-scorer.canonical.v1" ||    # fixed ASCII domain sep
      stable_layout_hash ||                          # from CompiledFeatureMap (M1)
      for f in stable fields (map order): raw_bytes(f)   # width(type) bytes, as captured
    )
```

- Raw captured bytes, pre-decode (NOT decoded values) — read via the M1
  `raw_bytes(field)` accessor at `buf_offset..buf_offset+width`.
- Binning-independent by construction: `discretize`/`meta.version` changes
  don't touch `stable_layout_hash`.
- `valid_when` does NOT affect the hash (guards affect novelty binning and
  predicate/scoring reads; stable-field raw bytes are always hashed).

## 2. Discretization (ARCHITECTURE §6.2; kinds owned by refwork API.md §1.2)

`cell_tuple(&CompiledFeatureMap, &DecodedState) -> SmallVec<u64>` over
`novelty_fields` in map order:

| kind | value |
|---|---|
| identity | decoded integer as-is |
| bucket{size} | floor(v / size) — define signed semantics: use i64 division floored (`div_euclid`) so negative values bin correctly |
| threshold{edges} | index of interval containing v (0..=len(edges)); edges sorted, compile-checked |
| bits | one 0/1 element per bit of the field width (fixed arity) |
| grid{x,y,room,cell_w,cell_h} | contributes the triple `(room_value, floor(x/cell_w), floor(y/cell_h))` at the carrying feature's position |
| none | excluded |

- Failed `valid_when` ⇒ INVALID sentinel `u64::MAX` **in place of** the
  feature's discretized value(s) — arity never varies. For `grid`, a failed
  guard on the carrying feature (or garbage x/y — they may be volatile, as in
  the demo map) still yields a 3-element contribution; define: if the
  carrying feature's `valid_when` fails, all three tuple slots are the
  sentinel. (Grid x/y volatility is why the demo map keys the guard off
  `room_id`-class stable features; we implement exactly the declared guard.)
- Signed values: discretized values are u64 tuple elements; encode i64 values
  via `as u64` two's-complement (documented, stable across arches) — floor
  division happens in i64 before the cast.

Cell key: prefix the tuple with its element count, encode each element
little-endian u64, `blake3` the concatenation, take
`u64::from_le_bytes(hash[..8])`. NEVER SipHash/DefaultHasher.

## 3. `CountArchive` (ARCHITECTURE §6.2 struct)

```rust
pub struct CountArchive {
    version: u32,
    bound_map_hash: [u8; 32],
    cells: hashbrown::HashMap<u64, u32>,   // cell_key → visits
    seen: hashbrown::HashSet<[u8; 32]>,    // canonical hashes ever scored
    total_visits: u64,
}
```

- **Epoch API lives HERE, not in M4** (review-amended): expose
  `CountArchive::epoch() -> EpochView` (read-only: `cell_count(key)`,
  `is_duplicate(hash)`, snapshot of the pre-batch state — a cheap borrow
  under the outer read lock is fine, no clone needed if M4 scores under the
  read guard) and `CountArchive::commit_scored(items in order)` which, per
  scored item, inserts the hash into `seen` (idempotent) and bumps
  `cells[cell_key]` + `total_visits` **unconditionally — visit semantics,
  ARCHITECTURE §6.2: counts increment on every scored state, including
  duplicates.** Only `ReplayCommits` is seen-gated max-once. M3 unit tests
  must pin: same-hash-twice-in-one-batch ⇒ cell bumped twice, both items
  read duplicate=false against the epoch; duplicate state re-scored ⇒
  duplicate=true AND its cell still bumps.
- `novelty_count = 1/sqrt(N+1)` with N = cell count from the epoch (before
  this batch's inserts).
- `duplicate` = hash already in `seen` before this batch (epoch view).
- Re-bin support: `rebin(new_map_hash)` clears `cells` + `total_visits`,
  **retains `seen`** (binning-independent, ARCHITECTURE §5/§6.2).
- ReplayCommits primitive: `replay(hash, cell_key) -> Applied|Skipped` —
  seen-gated max-once cell bump (used by M4).
- Goal evaluation "wired through": the M3 deliverable is a pure
  `score_state` composition helper (decode → eval program → hash → cell →
  bonus → goal) that M4's pipeline calls per item; keep it in scorer-novelty
  or a small `pipeline` module — no service dependencies.

## 4. Tests (accept-when)

- **Hash goldens:** fixed synthetic map + fixed feature_bytes ⇒ expected
  32-byte digests recorded as hex literals in `testdata/golden/hashes.yaml`
  (hand-recorded once, then asserted **by value** — this is the cross-arch
  endianness guard; same literals must pass on x86_64 and aarch64).
- **Volatile invariance (exhaustive on a small map):** flipping any byte of
  any volatile field leaves H unchanged; flipping any bit of any stable
  field changes H.
- **Cell tests:** grid separates identical (x,y) across rooms; bucket floors
  (incl. negative values); threshold intervals incl. exact edge values
  (decision: bin = number of edges ≤ v, i.e. an edge value belongs to the
  interval to its right; document, test, AND route to reference-workload as
  a spec question in the resolution — discretize kinds are their surface
  and a later opposite clarification would silently re-bin); bits expands
  per-bit with
  fixed arity; failed valid_when ⇒ sentinel without arity change.
- **Key stability (the SipHash trap test):** assert recorded u64 cell-key
  VALUES (golden literals), not just intra-process consistency. The M3
  accept-when names two processes explicitly, so honor it literally — but
  do NOT spawn `cargo test` recursively (target-dir lock fights): re-exec
  `std::env::current_exe()` with a marker env var/argv; the child computes
  the keys and prints them; parent asserts equality with its own and with
  the golden literals.
- **Bonus math:** N=0 ⇒ 1.0, N=3 ⇒ 0.5, N=99 ⇒ 0.1 (exact).
- Re-bin: counts drop, seen survives, duplicate verdicts unaffected.
- Replay: second replay of same list all-skipped; cell never double-bumped.

## 5. Accept-when checklist

- [ ] hash goldens by value, green on both arches (or aarch64 pending-debt
      recorded)
- [ ] volatile/stable flip test exhaustive on small map
- [ ] all discretize kinds + sentinel + edge cases tested
- [ ] cell-key value assertions (golden literals)
- [ ] bonus math exact
- [ ] tell reference-workload M3 closed — their M6 gate opens (choreography,
      06-…md)
- [ ] close M3 bead with `-r` evidence
