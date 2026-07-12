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
fn retention_prunes_oldest_but_protects_restored() {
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
    prune_checkpoints(dir.path(), "exp-1", 2, Some("ckpt-0")).unwrap();
    let left: Vec<String> = std::fs::read_dir(dir.path().join("checkpoints/exp-1"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        left.contains(&"ckpt-0".to_string()),
        "protected survives: {left:?}"
    );
    assert!(
        left.contains(&"ckpt-4".to_string()),
        "newest survives: {left:?}"
    );
    assert!(left.len() <= 3, "{left:?}");
}
