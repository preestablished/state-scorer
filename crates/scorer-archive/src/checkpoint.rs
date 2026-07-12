//! Checkpoint dir format (API.md §5, v1: MANIFEST.json + count.pc — visual
//! files absent until Phase 8). Atomic write (tmp + fsync + rename), hashed
//! `archive_ref`, verified restore, retention pruning.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::clock::Clock;
use crate::window::BatchDedupWindow;
use crate::Archives;
use scorer_novelty::CountArchive;

pub const MAGIC: &[u8; 4] = b"SCAR";
pub const FORMAT_VERSION: u32 = 1;
/// Files above this size are zstd-3 compressed in place (API.md §5).
const ZSTD_THRESHOLD: u64 = 4 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    #[error("checkpoint not found: {0}")]
    NotFound(PathBuf),
    #[error("archive blob corrupt ({0}) — refusing to load")]
    DataLoss(String),
    #[error("bad archive format: {0}")]
    BadFormat(String),
    #[error("io error at {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

fn io_err(path: &Path) -> impl FnOnce(std::io::Error) -> ArchiveError + '_ {
    move |source| ArchiveError::Io {
        path: path.to_path_buf(),
        source,
    }
}

#[derive(Debug, Clone)]
pub struct CheckpointInfo {
    /// "scar:blake3:<64 hex>"
    pub archive_ref: String,
    pub archive_hash: [u8; 32],
    pub archive_seq: u64,
    pub cell_count: u64,
    pub blob_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct RestoreInfo {
    pub archive_seq: u64,
    pub cell_count: u64,
    pub bound_feature_map_hash: [u8; 32],
    pub bound_scoring_program_hash: [u8; 32],
}

/// Postcard body of count.pc: canonical ordering — cells and seen sorted
/// ascending by key so byte-identical archive state serializes to
/// byte-identical files (the archive determinism test relies on this).
#[derive(Serialize, Deserialize)]
struct CountArchiveSer {
    bound_map_hash: [u8; 32],
    bound_program_hash: [u8; 32],
    seq: u64,
    cells: Vec<(u64, u32)>,
    seen: Vec<[u8; 32]>,
    total_visits: u64,
    window: BatchDedupWindow,
}

#[derive(Serialize, Deserialize)]
struct ManifestFile {
    name: String,
    bytes: u64,
    blake3: String,
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    format_version: u32,
    experiment_id: String,
    checkpoint_id: String,
    archive_seq: u64,
    feature_map_hash: String,
    scoring_program_hash: String,
    created_unix_ms: u64,
    files: Vec<ManifestFile>,
    counts: ManifestCounts,
}

#[derive(Serialize, Deserialize)]
struct ManifestCounts {
    cells: u64,
    phash: u64,
    embeddings: u64,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn ckpt_dir(data_dir: &Path, experiment_id: &str, checkpoint_id: &str) -> PathBuf {
    data_dir
        .join("checkpoints")
        .join(experiment_id)
        .join(checkpoint_id)
}

fn encode_count_pc(a: &Archives) -> Vec<u8> {
    let mut cells: Vec<(u64, u32)> = a.count.cells.iter().map(|(k, v)| (*k, *v)).collect();
    cells.sort_unstable_by_key(|(k, _)| *k);
    let mut seen: Vec<[u8; 32]> = a.count.seen.iter().copied().collect();
    seen.sort_unstable();
    let ser = CountArchiveSer {
        bound_map_hash: a.bound_map_hash,
        bound_program_hash: a.bound_program_hash,
        seq: a.seq,
        cells,
        seen,
        total_visits: a.count.total_visits,
        window: a.recent_batches.clone(),
    };
    let body = postcard::to_allocvec(&ser).expect("postcard serialization cannot fail");
    let mut out = Vec::with_capacity(body.len() + 8);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    out.extend_from_slice(&body);
    out
}

/// Write one checkpoint atomically: serialize to `<dir>.tmp`, fsync files,
/// fsync parent dir, rename. Idempotent-by-overwrite for the same
/// checkpoint_id (INTEGRATION §3.1 straggler re-checkpoint).
pub fn checkpoint(
    data_dir: &Path,
    experiment_id: &str,
    checkpoint_id: &str,
    archives: &Archives,
    clock: &dyn Clock,
) -> Result<CheckpointInfo, ArchiveError> {
    let final_dir = ckpt_dir(data_dir, experiment_id, checkpoint_id);
    let parent = final_dir
        .parent()
        .expect("checkpoint dir has a parent")
        .to_path_buf();
    fs::create_dir_all(&parent).map_err(io_err(&parent))?;
    // '#' is outside the valid checkpoint-id charset ([A-Za-z0-9._-]), so
    // this name can never collide with a real checkpoint (adversarial-review
    // finding 4: a checkpoint literally named "X.tmp" used to be deleted by
    // a later checkpoint of "X").
    let tmp_dir = parent.join(format!("#tmp#{checkpoint_id}"));
    if tmp_dir.exists() {
        fs::remove_dir_all(&tmp_dir).map_err(io_err(&tmp_dir))?;
    }
    fs::create_dir_all(&tmp_dir).map_err(io_err(&tmp_dir))?;

    // count.pc (zstd-compressed in place above the threshold)
    let raw = encode_count_pc(archives);
    let (file_name, file_bytes) = if raw.len() as u64 > ZSTD_THRESHOLD {
        let compressed =
            zstd::encode_all(raw.as_slice(), 3).map_err(io_err(&tmp_dir.join("count.pc.zst")))?;
        ("count.pc.zst".to_string(), compressed)
    } else {
        ("count.pc".to_string(), raw)
    };

    let manifest = Manifest {
        format_version: FORMAT_VERSION,
        experiment_id: experiment_id.to_string(),
        checkpoint_id: checkpoint_id.to_string(),
        archive_seq: archives.seq,
        feature_map_hash: format!("blake3:{}", hex(&archives.bound_map_hash)),
        scoring_program_hash: format!("blake3:{}", hex(&archives.bound_program_hash)),
        created_unix_ms: clock.unix_ms(),
        files: vec![ManifestFile {
            name: file_name.clone(),
            bytes: file_bytes.len() as u64,
            blake3: hex(blake3::hash(&file_bytes).as_bytes()),
        }],
        counts: ManifestCounts {
            cells: archives.count.cells.len() as u64,
            phash: 0,
            embeddings: 0,
        },
    };
    // Canonical serialization: serde_json writes struct fields in
    // declaration order; no floats in the manifest.
    let manifest_bytes =
        serde_json::to_vec_pretty(&manifest).expect("manifest serialization cannot fail");

    // write + fsync files
    for (name, bytes) in [
        ("MANIFEST.json", manifest_bytes.as_slice()),
        (&file_name, &file_bytes),
    ] {
        let p = tmp_dir.join(name);
        let mut f = fs::File::create(&p).map_err(io_err(&p))?;
        f.write_all(bytes).map_err(io_err(&p))?;
        f.sync_all().map_err(io_err(&p))?;
    }
    // fsync tmp dir, then swap into place. Same-id overwrite must stay
    // crash-safe: never a window where the id has NO directory
    // (adversarial-review finding 6) — move the old dir aside, rename tmp
    // in, then delete the aside copy.
    if let Ok(d) = fs::File::open(&tmp_dir) {
        let _ = d.sync_all();
    }
    if final_dir.exists() {
        let aside = parent.join(format!("#old#{checkpoint_id}"));
        if aside.exists() {
            fs::remove_dir_all(&aside).map_err(io_err(&aside))?;
        }
        fs::rename(&final_dir, &aside).map_err(io_err(&final_dir))?;
        fs::rename(&tmp_dir, &final_dir).map_err(io_err(&final_dir))?;
        let _ = fs::remove_dir_all(&aside);
    } else {
        fs::rename(&tmp_dir, &final_dir).map_err(io_err(&final_dir))?;
    }
    if let Ok(d) = fs::File::open(&parent) {
        let _ = d.sync_all();
    }

    // archive_ref = blake3(MANIFEST bytes ‖ each file's bytes in files[] order)
    let mut h = blake3::Hasher::new();
    h.update(&manifest_bytes);
    h.update(&file_bytes);
    let archive_hash = *h.finalize().as_bytes();

    Ok(CheckpointInfo {
        archive_ref: format!("scar:blake3:{}", hex(&archive_hash)),
        archive_hash,
        archive_seq: archives.seq,
        cell_count: archives.count.cells.len() as u64,
        blob_bytes: (manifest_bytes.len() + file_bytes.len()) as u64,
    })
}

/// Load + verify a checkpoint: ref hash over the whole blob first, then
/// per-file hashes, then magic/version, then deserialize. The caller (the
/// service) checks bound hashes against loaded artifacts.
pub fn restore(
    data_dir: &Path,
    experiment_id: &str,
    checkpoint_id: &str,
    archive_ref: &str,
) -> Result<(Archives, RestoreInfo), ArchiveError> {
    let dir = ckpt_dir(data_dir, experiment_id, checkpoint_id);
    if !dir.exists() {
        return Err(ArchiveError::NotFound(dir));
    }
    let manifest_path = dir.join("MANIFEST.json");
    let manifest_bytes = fs::read(&manifest_path).map_err(io_err(&manifest_path))?;
    let manifest: Manifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| ArchiveError::BadFormat(format!("MANIFEST.json: {e}")))?;
    if manifest.format_version != FORMAT_VERSION {
        return Err(ArchiveError::BadFormat(format!(
            "format_version {} (expected {FORMAT_VERSION})",
            manifest.format_version
        )));
    }

    // whole-blob ref verification BEFORE deserializing anything
    let mut h = blake3::Hasher::new();
    h.update(&manifest_bytes);
    let mut file_contents: Vec<(String, Vec<u8>)> = Vec::new();
    for f in &manifest.files {
        // defense in depth: manifests are service-authored, but never join
        // a path component that could escape the checkpoint dir
        // (adversarial-review finding 7)
        if f.name.is_empty()
            || f.name.contains('/')
            || f.name.contains('\\')
            || f.name.contains("..")
        {
            return Err(ArchiveError::BadFormat(format!(
                "manifest file name {:?} is not a plain file name",
                f.name
            )));
        }
        let p = dir.join(&f.name);
        let bytes = fs::read(&p).map_err(io_err(&p))?;
        if hex(blake3::hash(&bytes).as_bytes()) != f.blake3 {
            return Err(ArchiveError::DataLoss(format!(
                "file {} hash mismatch",
                f.name
            )));
        }
        h.update(&bytes);
        file_contents.push((f.name.clone(), bytes));
    }
    let computed_ref = format!("scar:blake3:{}", hex(h.finalize().as_bytes()));
    if computed_ref != archive_ref {
        return Err(ArchiveError::DataLoss(format!(
            "archive_ref mismatch: computed {computed_ref}, requested {archive_ref}"
        )));
    }

    // count.pc (possibly zstd)
    let (name, bytes) = file_contents
        .iter()
        .find(|(n, _)| n == "count.pc" || n == "count.pc.zst")
        .ok_or_else(|| ArchiveError::BadFormat("no count.pc in files[]".into()))?;
    let raw = if name.ends_with(".zst") {
        zstd::decode_all(bytes.as_slice())
            .map_err(|e| ArchiveError::DataLoss(format!("zstd: {e}")))?
    } else {
        bytes.clone()
    };
    if raw.len() < 8 || &raw[..4] != MAGIC {
        return Err(ArchiveError::BadFormat("count.pc: bad magic".into()));
    }
    let version = u32::from_le_bytes(raw[4..8].try_into().expect("checked len"));
    if version != FORMAT_VERSION {
        return Err(ArchiveError::BadFormat(format!(
            "count.pc version {version}"
        )));
    }
    let ser: CountArchiveSer = postcard::from_bytes(&raw[8..])
        .map_err(|e| ArchiveError::BadFormat(format!("count.pc postcard: {e}")))?;

    let mut count = CountArchive::new(ser.bound_map_hash);
    count.cells = ser.cells.into_iter().collect();
    count.seen = ser.seen.into_iter().collect();
    count.total_visits = ser.total_visits;
    let mut window = ser.window;
    window.rebuild_index().map_err(ArchiveError::BadFormat)?;

    let archives = Archives {
        bound_map_hash: ser.bound_map_hash,
        bound_program_hash: ser.bound_program_hash,
        count,
        seq: ser.seq,
        recent_batches: window,
    };
    let info = RestoreInfo {
        archive_seq: archives.seq,
        cell_count: archives.count.cells.len() as u64,
        bound_feature_map_hash: archives.bound_map_hash,
        bound_scoring_program_hash: archives.bound_program_hash,
    };
    Ok((archives, info))
}

/// Retention: keep the newest `keep` checkpoint dirs per experiment (by
/// modification time), never deleting the last restored id NOR anything
/// newer than it (ARCHITECTURE §8.2: "never delete one newer than the last
/// successful restore" — spec-audit finding 7). Orphaned `#tmp#`/`#old#`
/// work dirs from crashes are always cleaned up.
pub fn prune_checkpoints(
    data_dir: &Path,
    experiment_id: &str,
    keep: usize,
    protect: Option<&str>,
) -> std::io::Result<()> {
    let dir = data_dir.join("checkpoints").join(experiment_id);
    let Ok(entries) = fs::read_dir(&dir) else {
        return Ok(());
    };
    let mut dirs: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    for e in entries.flatten() {
        let p = e.path();
        if !p.is_dir() {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with("#tmp#") || name.starts_with("#old#") {
            let _ = fs::remove_dir_all(&p); // crash orphan
            continue;
        }
        if let Some(t) = e.metadata().ok().and_then(|m| m.modified().ok()) {
            dirs.push((t, p));
        }
    }
    dirs.sort_by_key(|(t, _)| *t);
    let protect_mtime: Option<std::time::SystemTime> = protect.and_then(|name| {
        dirs.iter()
            .find(|(_, p)| p.file_name().is_some_and(|n| n == name))
            .map(|(t, _)| *t)
    });
    let excess = dirs.len().saturating_sub(keep);
    for (t, p) in dirs.into_iter().take(excess) {
        if let Some(pm) = protect_mtime {
            if t >= pm {
                continue; // the restore point and everything newer survive
            }
        }
        let _ = fs::remove_dir_all(&p);
    }
    Ok(())
}
