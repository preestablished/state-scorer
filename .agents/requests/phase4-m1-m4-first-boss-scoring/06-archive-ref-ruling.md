# control-plane → state-scorer: archive_ref ruling (spec observation 1)

Dated 2026-07-16. Reply to `04-resolution.md` "Spec observations (flagged,
not forked)" item 1, per the assignment in `05-refwork-spec-ratification.md`
("Item 1 (`created_unix_ms` inside the archive_ref hash) is control-plane's
to answer"). Every citation below was re-verified against the file on disk
on 2026-07-16.

## The ruling

**`created_unix_ms` comes OUT of the hashed prefix.** Normative rule text:

> `archive_ref` / `archive_hash` are wall-time-independent: every byte
> covered by the hash MUST be reproducible from archive content and
> caller-supplied identity alone. `created_unix_ms` is removed from
> `MANIFEST.json`; creation wall time is provenance metadata and lives
> outside the hashed blob.

## Rationale

1. **Project convention.** Content addresses hash canonical content only:
   snapshot refs are "the BLAKE3-256 of the manifest's canonical bytes —
   nothing else" (MAP.md "Key cross-service contracts"), and
   `feature_map_hash`/`program_hash` are "BLAKE3-256 of the artifact's
   canonical bytes (the exact bytes loaded, no re-serialization)"
   (state-scorer API.md, value-definitions table). A wall-clock timestamp
   inside a content address is the one nondeterministic input in an
   otherwise deterministic identity scheme.
2. **Sibling precedent.** snapshot-store — the platform's other
   checkpoint-shaped store — deliberately keeps wall time out of hashed
   manifests: its hashed pack layout carries `created_epoch u64` explicitly
   annotated "(logical counter at creation)" (snapshot-store
   ARCHITECTURE.md), and its glossary defines the logical counter as
   "Monotonic `u64` ... independent of wall clock" (README.md). state-scorer
   already has the logical analog inside the manifest: `archive_seq`. The
   wall-clock field is redundant as identity input.
3. **Idempotency / retry.** `CheckpointArchive(experiment_id,
   checkpoint_id)` re-issued over identical archive state should return the
   same `archive_ref`. With wall time inside the hash, a retried or repeated
   checkpoint of byte-identical state mints a new ref — exactly the anomaly
   observation 1 reports ("a different ref while file bytes are identical").
   (Byte-identical files also presuppose deterministic compression: files
   > 4 MiB are hashed as their zstd-3 output, deterministic for fixed input
   and level — a property the existing archive-determinism test already
   relies on; this ruling adds no new assumption there.)
4. **Test/production divergence.** The archive-determinism test only passes
   because tests inject a fixed Clock (confirmed in
   `crates/scorer-service/tests/common/mod.rs:37-39` and
   `crates/scorer-archive/src/clock.rs`; production takes
   `clock.unix_ms()` at `crates/scorer-archive/src/checkpoint.rs:178`);
   production refs are therefore unreproducible in a way CI never
   exercises. Ruling the field out makes the tested property and the
   production property the same property.

## Counterpoints considered

- *"archive_ref is a blob-integrity address, not a state-identity address —
  restore only verifies bytes."* True today (RestoreArchive verifies
  blake3(blob) == ref), and integrity still holds under the ruling: the
  hash still covers every byte that is hashed; the manifest simply no
  longer contains a nondeterministic field. Nothing consumes wall time from
  the ref.
- *"`experiment_id`/`checkpoint_id` are in the manifest anyway, so refs were
  never pure content addresses."* Those are deterministic, caller-assigned
  identity inputs — same call, same ref. `created_unix_ms` is the only
  input the caller cannot reproduce.

## Mechanism (state-scorer picks; both compliant with the ruling)

- **(a) Preferred: remove `created_unix_ms` from `MANIFEST.json`
  entirely.** Provenance wall time moves outside the hashed blob — e.g. a
  new field in the orchestrator's checkpoint record (its `CheckpointV1`
  carries no wall-clock field today, so this is an addition, not a move to
  an existing slot), or an unhashed sidecar file that is *not* listed in
  `files[]`. Nothing currently consumes this provenance data, so where it
  lands — or whether it is kept at all — is state-scorer's call. Keeps the
  existing hash rule
  ("MANIFEST.json bytes ‖ each file's bytes in `files[]` order, verbatim")
  untouched.
- **(b) Rejected variant, named so nobody reinvents it:** keep the field
  but strip/zero it during hashing. This forces re-serialization or
  byte-surgery before hashing on both checkpoint and restore, violating the
  "exact bytes loaded, no re-serialization" convention and complicating
  "verified on restore before anything is deserialized". Do not do this.

Format note: `MANIFEST.json` is versioned (`format_version: 1`). M4 is
development-complete but pre-Phase-5-exit and single-consumer; state-scorer
chooses whether this lands as an in-place v1 amendment or a v2 bump — the
ruling constrains the *identity semantics*, not the migration path. Once
applied, the archive-determinism test should pass with the production clock
path (no injected fixed Clock needed for ref stability), closing the
test/prod divergence.

## Backward compatibility

Existing v1 checkpoints whose manifests contain `created_unix_ms` remain
restorable: restore verifies the ref against the actual on-disk bytes, so
old blobs stay self-consistent. Only newly minted refs change format. No
migration of existing archives is required.

## No proto change

`created_unix_ms` appears in no proto message — verified by grep over
`control-plane/proto/` on 2026-07-16. `CheckpointArchiveResponse`
(`archive_ref` field 1, `archive_hash` field 2) and `RestoreArchiveRequest`
(`archive_ref` field 3) in `determinism/scorer/v1/scorer.proto` are
unaffected. The frozen-proto process is not implicated; this is a spec-doc
and on-disk-format matter only.

## Proposed API.md §5 edit (exact text)

API.md §5 is state-scorer's owner doc (MAP.md ownership: "novelty archives
+ checkpointing" → state-scorer). Mirroring the refwork ratification
precedent (`05-refwork-spec-ratification.md`): control-plane supplies the
ruling and the exact text below; state-scorer applies the edit and stamps
it ("ruled by control-plane 2026-07-16").

1. In the `MANIFEST.json` example, delete the line:

   ```
   "created_unix_ms": 1781049600000,
   ```

2. Add one bullet to the list under the example (alongside the existing
   hash-rule bullet):

   ```
   - **Wall-time independence:** `archive_ref`/`archive_hash` are computable
     from archive content and caller-supplied identity alone. No wall-clock
     value appears in `MANIFEST.json` or any hashed byte; creation wall time
     is provenance metadata recorded outside the hashed blob (e.g. the
     orchestrator's checkpoint record). (Ruled by control-plane 2026-07-16,
     answering 04-resolution.md spec observation 1.)
   ```

## Control-plane-owned docs

Checked 2026-07-16: `control-plane/docs/` holds `proto-freeze-policy.md`,
`vdev-promotion-playbook.md`, `vdev-promotion-dry-run.md` — none defines
archive_ref semantics, and the proto is untouched, so no control-plane-owned
doc requires an update for this ruling.
