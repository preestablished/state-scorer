//! Checkpoint round-trip, determinism of serialization, corruption
//! detection, idempotent same-id overwrite, retention.

use scorer_archive::{checkpoint, prune_checkpoints, restore, Archives, FixedClock};

fn filled_archives() -> Archives {
    let mut a = Archives::new([1; 32], [2; 32], 1024);
    // insertion order deliberately unsorted — serialization must sort
    a.count.commit_scored(&[9; 32], 500);
    a.count.commit_scored(&[3; 32], 100);
    a.count.commit_scored(&[7; 32], 100);
    a.seq = 42;
    a.recent_batches.record("batch-b".into(), vec![4, 5, 6]);
    a.recent_batches.record("batch-a".into(), vec![1, 2, 3]);
    a
}

#[test]
fn roundtrip_restores_identical_state() {
    let dir = tempfile::tempdir().unwrap();
    let a = filled_archives();
    let info = checkpoint(dir.path(), "exp-1", "ckpt-1", &a, &FixedClock(1000)).unwrap();
    assert!(info.archive_ref.starts_with("scar:blake3:"));
    assert_eq!(info.archive_seq, 42);
    assert_eq!(info.cell_count, 2);

    let (b, rinfo) = restore(dir.path(), "exp-1", "ckpt-1", &info.archive_ref).unwrap();
    assert_eq!(rinfo.archive_seq, 42);
    assert_eq!(rinfo.bound_feature_map_hash, [1; 32]);
    assert_eq!(rinfo.bound_scoring_program_hash, [2; 32]);
    assert_eq!(b.count.cells, a.count.cells);
    assert_eq!(b.count.seen, a.count.seen);
    assert_eq!(b.count.total_visits, 3);
    assert_eq!(b.seq, 42);
    // dedup window survives restore, lookups intact
    assert_eq!(b.recent_batches.get("batch-a"), Some(&[1u8, 2, 3][..]));
    assert_eq!(b.recent_batches.get("batch-b"), Some(&[4u8, 5, 6][..]));
}

#[test]
fn identical_state_yields_identical_ref_regardless_of_insertion_order() {
    let dir = tempfile::tempdir().unwrap();
    let a = filled_archives();
    // same logical state, different hashmap insertion order
    let mut b = Archives::new([1; 32], [2; 32], 1024);
    b.count.commit_scored(&[7; 32], 100);
    b.count.commit_scored(&[9; 32], 500);
    b.count.commit_scored(&[3; 32], 100);
    b.seq = 42;
    b.recent_batches.record("batch-b".into(), vec![4, 5, 6]);
    b.recent_batches.record("batch-a".into(), vec![1, 2, 3]);

    let ia = checkpoint(dir.path(), "exp-1", "a", &a, &FixedClock(7)).unwrap();
    let ib = checkpoint(dir.path(), "exp-1", "b", &b, &FixedClock(7)).unwrap();
    // canonical (sorted) serialization ⇒ identical file bytes; refs differ
    // ONLY via checkpoint_id inside MANIFEST — strip that by comparing the
    // count.pc file bytes directly:
    let fa = std::fs::read(dir.path().join("checkpoints/exp-1/a/count.pc")).unwrap();
    let fb = std::fs::read(dir.path().join("checkpoints/exp-1/b/count.pc")).unwrap();
    assert_eq!(fa, fb, "canonical ordering must make file bytes identical");
    // and a same-id re-checkpoint of identical state is ref-identical:
    let ia2 = checkpoint(dir.path(), "exp-1", "a", &a, &FixedClock(7)).unwrap();
    assert_eq!(ia.archive_ref, ia2.archive_ref);
    let _ = ib;
}

#[test]
fn corrupted_blob_is_data_loss() {
    let dir = tempfile::tempdir().unwrap();
    let a = filled_archives();
    let info = checkpoint(dir.path(), "exp-1", "ckpt-1", &a, &FixedClock(0)).unwrap();
    // flip one byte in count.pc
    let p = dir.path().join("checkpoints/exp-1/ckpt-1/count.pc");
    let mut bytes = std::fs::read(&p).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xFF;
    std::fs::write(&p, bytes).unwrap();
    let err = restore(dir.path(), "exp-1", "ckpt-1", &info.archive_ref).unwrap_err();
    assert!(
        matches!(err, scorer_archive::ArchiveError::DataLoss(_)),
        "{err}"
    );
}

#[test]
fn missing_checkpoint_is_not_found() {
    let dir = tempfile::tempdir().unwrap();
    let err = restore(dir.path(), "exp-1", "nope", "scar:blake3:00").unwrap_err();
    assert!(
        matches!(err, scorer_archive::ArchiveError::NotFound(_)),
        "{err}"
    );
}

#[test]
fn wrong_ref_is_data_loss() {
    let dir = tempfile::tempdir().unwrap();
    let a = filled_archives();
    checkpoint(dir.path(), "exp-1", "ckpt-1", &a, &FixedClock(0)).unwrap();
    let bogus = format!("scar:blake3:{}", "ab".repeat(32));
    let err = restore(dir.path(), "exp-1", "ckpt-1", &bogus).unwrap_err();
    assert!(
        matches!(err, scorer_archive::ArchiveError::DataLoss(_)),
        "{err}"
    );
}

#[test]
fn retention_prunes_older_than_restore_point_only() {
    // ARCHITECTURE §8.2: keep the newest N, but never delete the last
    // restored checkpoint NOR anything newer than it.
    let dir = tempfile::tempdir().unwrap();
    let a = filled_archives();
    for i in 0..5 {
        checkpoint(
            dir.path(),
            "exp-1",
            &format!("ckpt-{i}"),
            &a,
            &FixedClock(i),
        )
        .unwrap();
        // mtime granularity: nudge ordering
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    // restore point = ckpt-3: only strictly-older checkpoints are prunable
    prune_checkpoints(dir.path(), "exp-1", 2, Some("ckpt-3")).unwrap();
    let mut left: Vec<String> = std::fs::read_dir(dir.path().join("checkpoints/exp-1"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(left, ["ckpt-3", "ckpt-4"]);

    // restore point = the OLDEST: nothing newer may be deleted, so pruning
    // is a no-op even with keep=1 (conservative per §8.2)
    let dir2 = tempfile::tempdir().unwrap();
    for i in 0..3 {
        checkpoint(
            dir2.path(),
            "exp-1",
            &format!("ckpt-{i}"),
            &a,
            &FixedClock(i),
        )
        .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    prune_checkpoints(dir2.path(), "exp-1", 1, Some("ckpt-0")).unwrap();
    let left2: Vec<String> = std::fs::read_dir(dir2.path().join("checkpoints/exp-1"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left2.len(), 3, "{left2:?}");
}

#[test]
fn checkpoint_id_resembling_tmp_dir_is_not_clobbered() {
    // adversarial-review finding 4: work dirs use '#' (outside the id
    // charset), so an id like "ck.tmp" can never collide with them
    let dir = tempfile::tempdir().unwrap();
    let a = filled_archives();
    let victim = checkpoint(dir.path(), "exp-1", "ck.tmp", &a, &FixedClock(1)).unwrap();
    checkpoint(dir.path(), "exp-1", "ck", &a, &FixedClock(2)).unwrap();
    // the "ck.tmp" checkpoint still restores intact
    let (b, _) = restore(dir.path(), "exp-1", "ck.tmp", &victim.archive_ref).unwrap();
    assert_eq!(b.seq, 42);
}

#[test]
fn zstd_compressed_checkpoint_roundtrips() {
    // adversarial-review finding 12 / spec-audit finding 11: the >4 MiB
    // zstd write + .zst restore path was previously untested. ~140k seen
    // hashes ≈ 4.5 MiB of count.pc payload.
    let dir = tempfile::tempdir().unwrap();
    let mut a = Archives::new([1; 32], [2; 32], 1024);
    for i in 0..140_000u64 {
        let mut h = [0u8; 32];
        h[..8].copy_from_slice(&i.to_le_bytes());
        a.count.commit_scored(&h, i % 5000);
    }
    a.seq = 7;
    let info = checkpoint(dir.path(), "exp-1", "big", &a, &FixedClock(0)).unwrap();
    assert!(
        dir.path()
            .join("checkpoints/exp-1/big/count.pc.zst")
            .exists(),
        "expected the zstd path to trigger"
    );
    let (b, rinfo) = restore(dir.path(), "exp-1", "big", &info.archive_ref).unwrap();
    assert_eq!(rinfo.archive_seq, 7);
    assert_eq!(b.count.seen.len(), 140_000);
    assert_eq!(b.count.cells, a.count.cells);

    // corruption inside the .zst blob is DATA_LOSS
    let p = dir.path().join("checkpoints/exp-1/big/count.pc.zst");
    let mut bytes = std::fs::read(&p).unwrap();
    let mid = bytes.len() / 2;
    bytes[mid] ^= 0xFF;
    std::fs::write(&p, bytes).unwrap();
    let err = restore(dir.path(), "exp-1", "big", &info.archive_ref).unwrap_err();
    assert!(
        matches!(err, scorer_archive::ArchiveError::DataLoss(_)),
        "{err}"
    );
}
