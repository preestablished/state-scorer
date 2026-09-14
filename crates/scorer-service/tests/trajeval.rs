//! `trajeval` end to end on GENERATED synthetic bundles (plan
//! interim-goal-score-shaping-validation WP2): frame tables over the WP1
//! `v3-shape` map are packed to bytes, written as a host-capture index +
//! feature-bytes artifacts + a labeled trace (reference-workload row shapes),
//! then evaluated through both engines — in-process and a real tonic
//! `state-scorerd` on a loopback port — and checked by the shared checker.
//!
//! Labels are produced by an EVENT-TABLE rule set (latches, health, mode,
//! timer), never by the scorer, so label-vs-eval properties are meaningful.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use scorer_archive::FixedClock;
use scorer_proto::StateScorerServer;
use scorer_service::trajeval::{run, Args, Engine, Kind, Outcome, TrajevalError};
use scorer_service::{Config, ScorerService};

fn testdata() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata")
}

// ---------------------------------------------------------------------------
// v3-shape packer (offsets documented in testdata/feature-maps/v3-shape.yaml)
// ---------------------------------------------------------------------------

const TOTAL_LEN: usize = 26;
const FIELD_ORDER: [&str; 20] = [
    "game_mode",
    "area_id",
    "room_id",
    "player_x",
    "player_y",
    "health",
    "max_health",
    "lives",
    "score_lo",
    "score_hi",
    "timer",
    "equipment_latch",
    "midboss_latch",
    "boss_latch",
    "stage_clear",
    "credits_flag",
    "score_hi_u8",
    "score_d10k",
    "score_d1k",
    "score_total",
];

#[derive(Debug, Clone, Copy)]
struct Frame {
    mode: u8,
    area: u8,
    room: u16,
    x: u16,
    y: u16,
    health: u8,
    max_health: u8,
    lives: u8,
    score: u32,
    timer: u16,
    equip: u8,
    midboss: u8,
    boss: u8,
    clear: u8,
    credits: u8,
    /// Corrupt the score_lo low byte (0xA0) — decode must fail (risk R2).
    bad_bcd: bool,
}

/// In-level baseline: mode 3, full health 5/3, 3 lives, timer 300.
fn fr() -> Frame {
    Frame {
        mode: 3,
        area: 1,
        room: 101,
        x: 40,
        y: 80,
        // health above capacity is deliberate: it keeps `capacity_upgrade`
        // (`max_health ge 4`) locked in the baseline.
        health: 5,
        max_health: 3,
        lives: 3,
        score: 0,
        timer: 300,
        equip: 0,
        midboss: 0,
        boss: 0,
        clear: 0,
        credits: 0,
        bad_bcd: false,
    }
}

fn bcd(v: u32) -> u8 {
    assert!(v < 100);
    (((v / 10) as u8) << 4) | (v % 10) as u8
}

impl Frame {
    fn bytes(&self) -> Vec<u8> {
        let mut b = vec![0u8; TOTAL_LEN];
        b[0] = self.mode;
        b[1] = self.area;
        b[2..4].copy_from_slice(&self.room.to_le_bytes());
        b[4..6].copy_from_slice(&self.x.to_le_bytes());
        b[6..8].copy_from_slice(&self.y.to_le_bytes());
        b[8] = self.health;
        b[9] = self.max_health;
        b[10] = self.lives;
        let lo = self.score % 10000;
        b[11] = bcd(lo % 100);
        b[12] = bcd(lo / 100);
        b[13] = bcd(self.score / 10000);
        b[14..16].copy_from_slice(&self.timer.to_le_bytes());
        b[16] = self.equip;
        b[17] = self.midboss;
        b[18] = self.boss;
        b[19] = self.clear;
        b[20] = self.credits;
        b[21] = (self.score / 10000) as u8;
        b[22] = ((self.score / 10000) % 10) as u8;
        b[23] = ((self.score / 1000) % 10) as u8;
        // Whole score as a non-wrapping u16le counter (v3-shape-weight
        // only); `main_frames()`'s max score is 12500, well under u16::MAX.
        b[24..26].copy_from_slice(&(self.score as u16).to_le_bytes());
        if self.bad_bcd {
            b[11] = 0xA0;
        }
        b
    }

    /// Decoded values in map order (what the exporter writes).
    fn values(&self) -> Vec<i64> {
        vec![
            self.mode as i64,
            self.area as i64,
            self.room as i64,
            self.x as i64,
            self.y as i64,
            self.health as i64,
            self.max_health as i64,
            self.lives as i64,
            (self.score % 10000) as i64,
            (self.score / 10000) as i64,
            self.timer as i64,
            self.equip as i64,
            self.midboss as i64,
            self.boss as i64,
            self.clear as i64,
            self.credits as i64,
            (self.score / 10000) as i64,
            ((self.score / 10000) % 10) as i64,
            ((self.score / 1000) % 10) as i64,
            self.score as i64,
        ]
    }
}

// ---------------------------------------------------------------------------
// Program flavors + event-table label rules
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flavor {
    Ladder,
    Weight,
    Coarse,
    CoarseU8,
    Digits,
}

impl Flavor {
    fn program_file(self) -> &'static str {
        match self {
            Flavor::Ladder => "v3-shape-ladder.yaml",
            Flavor::Weight => "v3-shape-weight.yaml",
            Flavor::Coarse => "v3-shape-coarse.yaml",
            Flavor::CoarseU8 => "v3-shape-coarse-u8.yaml",
            Flavor::Digits => "v3-shape-digits.yaml",
        }
    }
    fn equipment_stage(self) -> &'static str {
        match self {
            Flavor::Digits => "equipment_upgrade",
            _ => "equipment",
        }
    }
    fn has_timer_penalty(self) -> bool {
        self != Flavor::Digits
    }
}

struct Label {
    active: Vec<String>,
    prune: bool,
    goal: bool,
}

/// Event-table labels: derived from the frame's latches/health/mode/timer
/// by the rules the operator's label tool encodes, not by the scorer.
fn label_for(f: &Frame, flavor: Flavor) -> Label {
    let mut active: Vec<String> = Vec::new();
    if flavor == Flavor::Ladder {
        // Mirrors the fixed ladder predicate (`any: [score_hi >= 1,
        // score_lo >= N]`, review finding B-I1): once score_hi rolls over,
        // every rung stays held regardless of score_lo's wrapped value.
        for k in 1..=8u32 {
            if f.score / 10000 >= 1 || f.score % 10000 >= k * 1000 {
                active.push(format!("score_{k}k"));
            }
        }
        if f.score / 10000 >= 1 {
            active.push("score_10k".into());
        }
    }
    if f.max_health >= 4 {
        active.push("capacity_upgrade".into());
    }
    if f.equip & 1 != 0 {
        active.push(flavor.equipment_stage().into());
    }
    if f.midboss != 0 {
        active.push("first_boss".into());
    }
    if f.boss != 0 && f.midboss != 0 {
        active.push("world1_boss".into());
    }
    if f.clear != 0 && f.boss != 0 && f.midboss != 0 {
        active.push("world1_clear".into());
    }
    let dead = f.health == 0 && f.mode == 3;
    let game_over = f.mode == 9;
    let timer = flavor.has_timer_penalty() && f.timer == 0 && f.mode == 3;
    Label {
        active,
        prune: dead || game_over || timer,
        goal: f.clear != 0,
    }
}

// ---------------------------------------------------------------------------
// Frame tables
// ---------------------------------------------------------------------------

/// menu → hub → W1-S1 (full health, hurt, heal, one in-level death +
/// respawn, three score brackets, capacity) → W1-S2 (equipment, midboss)
/// → W1-S3 → W1-S4 (boss) → W1 clear → W2 hub → W2-S1 play → end.
fn main_frames() -> Vec<Frame> {
    let mut v: Vec<Frame> = Vec::new();
    let mut f = fr();
    f.mode = 1;
    f.area = 0;
    f.room = 0;
    v.push(f); // title
    v.push(f); // title-press-start
    f.mode = 2;
    f.area = 1;
    f.room = 100;
    v.push(f); // w1-hub
    f.mode = 3;
    f.room = 101;
    v.push(f); // w1s1-entry
    v.push(f); // health-full
    f.health = 3;
    v.push(f); // health-hit-1
    f.health = 2;
    v.push(f); // health-hit-2
    f.health = 4;
    v.push(f); // heal-1
    f.health = 0;
    v.push(f); // in-level death (prune; checkpoint respawn keeps score)
    f.health = 5;
    f.lives = 2;
    v.push(f); // respawn
    v.push(f); // score-before-1 (0)
    f.score = 500;
    v.push(f); // score-after-1
    v.push(f); // score-before-2
    f.score = 1500;
    v.push(f); // score-after-2
    v.push(f); // score-before-3
    f.score = 2300;
    v.push(f); // score-after-3
    f.max_health = 4;
    f.health = 4;
    v.push(f); // capacity pickup
    f.room = 102;
    v.push(f); // w1s2-entry
    f.equip = 1;
    v.push(f); // equipment
    f.score = 3200;
    v.push(f); // w1s2-midboss-begin
    f.midboss = 1;
    f.score = 4000;
    v.push(f); // w1s2-midboss-defeated
    f.room = 103;
    f.score = 5100;
    v.push(f); // w1s3-entry
               // 10,000-point rollover regression pair (review finding B-I1): crosses
               // the score_lo/score_hi digit boundary WITHOUT a simultaneous
               // milestone latch, so stage_monotone / progress_monotone_over_alive
               // actually exercise the boundary — the one crossing further below
               // (boss-defeated -> w1-clear) coincides with the world1_clear latch
               // and would not have caught a wrap regression on its own.
    f.score = 9900;
    v.push(f); // score-rollover-pre
    f.score = 10100;
    v.push(f); // score-rollover-post
    f.room = 104;
    f.score = 10150;
    v.push(f); // w1s4-entry
    f.score = 10200;
    v.push(f); // w1s4-boss-begin
    f.boss = 1;
    f.score = 10300;
    v.push(f); // w1s4-boss-defeated
    f.clear = 1;
    f.score = 10400;
    v.push(f); // w1-clear (goal)
    f.mode = 2;
    f.area = 2;
    f.room = 200;
    v.push(f); // w2-hub
    f.mode = 3;
    f.room = 201;
    f.score = 11000;
    v.push(f); // w2s1-entry
    f.score = 12000;
    v.push(f); // w2s1-play
    f.score = 12500;
    v.push(f); // session-end
    v
}

/// lives 3 → 0 with deaths, then a game-over tail with the score reset.
fn death_frames() -> Vec<Frame> {
    let mut v: Vec<Frame> = Vec::new();
    let mut f = fr();
    f.mode = 1;
    f.area = 0;
    f.room = 0;
    v.push(f); // title
    f.mode = 2;
    f.area = 1;
    f.room = 100;
    v.push(f); // hub
    f.mode = 3;
    f.room = 101;
    v.push(f); // entry
    f.score = 300;
    v.push(f); // alive-baseline
    v.push(f); // lives-full
    f.health = 0;
    v.push(f); // death-1
    f.health = 5;
    f.lives = 2;
    v.push(f); // respawn-1
    f.score = 1200;
    v.push(f);
    f.health = 0;
    v.push(f); // death-2
    f.health = 5;
    f.lives = 1;
    v.push(f); // respawn-2
    f.score = 2200;
    v.push(f); // last-life
    f.health = 0;
    v.push(f); // death-final
    f.mode = 9;
    f.health = 0;
    f.lives = 0;
    f.score = 0;
    v.push(f); // gameover-screen (score reset)
    v.push(f); // gameover-late
    f.mode = 1;
    f.health = 5;
    f.area = 0;
    f.room = 0;
    v.push(f); // post-gameover (title)
    v
}

/// timer counts down to 0 in-level, then game over.
fn timer_frames() -> Vec<Frame> {
    let mut v: Vec<Frame> = Vec::new();
    let mut f = fr();
    f.mode = 1;
    f.area = 0;
    f.room = 0;
    v.push(f);
    f.mode = 2;
    f.area = 1;
    f.room = 100;
    v.push(f);
    f.mode = 3;
    f.room = 101;
    v.push(f); // timer-start (300)
    f.timer = 200;
    f.score = 600;
    v.push(f); // timer-mid
    f.timer = 100;
    v.push(f);
    f.timer = 10;
    f.score = 1300;
    v.push(f); // timer-low
    f.timer = 0;
    v.push(f); // timer-expired (prune via timer_expired; digits: no prune)
    f.mode = 9;
    f.score = 0;
    v.push(f); // gameover-timer-screen
    v.push(f); // gameover-timer-late
    f.mode = 1;
    f.timer = 300;
    f.area = 0;
    f.room = 0;
    v.push(f);
    v
}

// ---------------------------------------------------------------------------
// Bundle generation (reference-workload row shapes)
// ---------------------------------------------------------------------------

fn b3(bytes: &[u8]) -> String {
    format!("blake3:{}", blake3::hash(bytes).to_hex())
}

struct Bundle {
    dir: tempfile::TempDir,
    map: PathBuf,
    program: PathBuf,
    layout: PathBuf,
    captures: PathBuf,
    artifacts_root: PathBuf,
    trace: PathBuf,
}

fn write_bundle(frames: &[Frame], flavor: Flavor, session: &str, tamper_layout: bool) -> Bundle {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let map = testdata().join("feature-maps/v3-shape.yaml");
    let program = testdata()
        .join("scoring-programs")
        .join(flavor.program_file());
    let map_hash = b3(&std::fs::read(&map).unwrap());

    let ranges =
        serde_json::json!([{"region":"wram","layout_version":1,"offset":0,"len":TOTAL_LEN}]);
    let preimage =
        serde_json::to_vec(&serde_json::json!({"ranges": ranges, "total_len": TOTAL_LEN})).unwrap();
    let layout_hash = b3(&preimage);
    let declared = if tamper_layout {
        b3(b"tampered")
    } else {
        layout_hash.clone()
    };
    let layout = root.join("layout.json");
    std::fs::write(
        &layout,
        serde_json::to_string_pretty(&serde_json::json!({
            "ranges": ranges,
            "total_len": TOTAL_LEN,
            "blake3": declared,
            "compiled_from_feature_map_hash": map_hash,
            "capture_spec_hash": "synthetic",
            "compiler_or_exporter_commit": "synthetic",
        }))
        .unwrap(),
    )
    .unwrap();

    let host = root.join("host-index").join(session);
    let art = host.join("artifacts").join("feature-bytes");
    std::fs::create_dir_all(&art).unwrap();
    let mut index = String::new();
    let mut trace = String::new();
    let order: Vec<&str> = FIELD_ORDER.to_vec();
    for (i, f) in frames.iter().enumerate() {
        let frame_index = 12 + 45 * i as u64;
        let capture_id = format!("host-{session}-{frame_index:07}");
        let bytes = f.bytes();
        let rel = format!("artifacts/feature-bytes/{capture_id}.bin");
        std::fs::write(host.join(&rel), &bytes).unwrap();
        let row = serde_json::json!({
            "schema_version": 1,
            "kind": "host-capture-row",
            "capture_id": capture_id,
            "frame_index": frame_index,
            "source_ref": "synthetic:trajeval-test",
            "map_hash": map_hash,
            "layout_hash": layout_hash,
            "packed_width": TOTAL_LEN,
            "feature_bytes": {"ref": rel, "len": bytes.len(), "blake3": b3(&bytes)},
            "decoded_order": order,
            "decoded_values": f.values(),
        });
        index.push_str(&serde_json::to_string(&row).unwrap());
        index.push('\n');

        let l = label_for(f, flavor);
        let highest = l.active.last().cloned().unwrap_or_else(|| "root".into());
        let fbc = l.active.iter().any(|s| s == "first_boss");
        let trow = serde_json::json!({
            "schema_version": 1,
            "frame_index": frame_index,
            "capture_id": capture_id,
            "decoded_order": order,
            "decoded_values": f.values(),
            "active_stages": l.active,
            "expected_highest_stage": highest,
            "prune": l.prune,
            "goal": l.goal,
            "first_boss_coverage": fbc,
        });
        trace.push_str(&serde_json::to_string(&trow).unwrap());
        trace.push('\n');
    }
    let captures = host.join("index.jsonl");
    std::fs::write(&captures, index).unwrap();
    let trace_path = root.join(format!("trajectory-{session}.jsonl"));
    std::fs::write(&trace_path, trace).unwrap();

    Bundle {
        dir,
        map,
        program,
        layout,
        captures,
        artifacts_root: host,
        trace: trace_path,
    }
}

fn args(b: &Bundle, kind: Kind, engine: Engine, addr: &str, raw: bool) -> Args {
    Args {
        map: b.map.clone(),
        program: b.program.clone(),
        layout: b.layout.clone(),
        captures: Some(b.captures.clone()),
        artifacts_root: raw.then(|| b.artifacts_root.clone()),
        trace: b.trace.clone(),
        kind,
        ladder_prefix: "score_".into(),
        engine,
        addr: addr.into(),
        experiment_id: Some("trajeval-test".into()),
        coverage_stage: "first_boss".into(),
        evidence_out: Some(b.dir.path().join(format!(
            "evidence-{}-{}.json",
            match engine {
                Engine::Inproc => "inproc",
                Engine::Grpc => "grpc",
            },
            if raw { "raw" } else { "repacked" }
        ))),
        report_out: None,
        verbose: false,
    }
}

/// A real tonic server on a loopback port (the grpc engine's target).
async fn spawn_scorer(data_dir: &Path) -> String {
    let svc = ScorerService::new(
        Config {
            data_dir: data_dir.to_path_buf(),
            ..Config::default()
        },
        Arc::new(FixedClock(1_780_000_000_000)),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        tonic::transport::Server::builder()
            .add_service(StateScorerServer::new(svc))
            .serve_with_incoming(tonic::transport::server::TcpIncoming::from(listener))
            .await
            .unwrap();
    });
    format!("http://{addr}")
}

fn failing(o: &Outcome) -> Vec<String> {
    o.verdict
        .properties
        .iter()
        .filter(|p| !p.pass)
        .map(|p| format!("{}: {:?}", p.name, p.first))
        .collect()
}

fn evidence_text(a: &Args) -> String {
    std::fs::read_to_string(a.evidence_out.as_ref().unwrap()).unwrap()
}

fn shaping_distinct(o: &Outcome) -> usize {
    let d = o
        .verdict
        .property("progress_monotone_over_alive")
        .unwrap()
        .detail
        .clone()
        .unwrap();
    let key = "shaping_distinct_values: ";
    let at = d.find(key).expect("shaping detail present") + key.len();
    d[at..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse()
        .unwrap()
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn synthetic_main_passes_inproc_and_grpc() {
    let server_dir = tempfile::tempdir().unwrap();
    let addr = spawn_scorer(server_dir.path()).await;
    for flavor in [Flavor::Ladder, Flavor::Weight] {
        let b = write_bundle(&main_frames(), flavor, "main", false);

        let a = args(&b, Kind::Main, Engine::Inproc, &addr, true);
        let inproc = run(&a).await.unwrap();
        assert!(
            inproc.verdict.pass,
            "{flavor:?} inproc: {:?}",
            failing(&inproc)
        );
        assert_eq!(inproc.evidence.bytes_source, "raw");
        assert_eq!(inproc.evidence.capture_count, main_frames().len());
        assert!(inproc.evidence.scorer_build.contains('+'));
        let text = evidence_text(&a);
        assert!(
            !text.contains(b.dir.path().to_str().unwrap()),
            "evidence must not carry paths"
        );
        assert!(text.contains("\"engine\": \"inproc\""));

        let g = args(&b, Kind::Main, Engine::Grpc, &addr, true);
        let grpc = run(&g).await.unwrap();
        assert!(grpc.verdict.pass, "{flavor:?} grpc: {:?}", failing(&grpc));
        assert_eq!(grpc.evidence.engine, "grpc");
        assert_eq!(grpc.evidence.stage_names, inproc.evidence.stage_names);
        // Determinism across engines (K4): identical reduced evaluations.
        assert_eq!(grpc.evals, inproc.evals, "{flavor:?}: engines disagree");
        assert_eq!(grpc.verdict, inproc.verdict);

        // the main trajectory carries one in-level death: prune labeled,
        // scores unaffected, allowed on kind=main
        assert_eq!(
            inproc
                .verdict
                .property("prune_iff_label")
                .unwrap()
                .detail
                .as_deref(),
            Some("prune_labels: 1")
        );
        match flavor {
            Flavor::Weight => assert!(shaping_distinct(&inproc) >= 2),
            _ => assert!(inproc
                .verdict
                .property("progress_monotone_over_alive")
                .unwrap()
                .detail
                .as_deref()
                .unwrap()
                .contains("no_shaping")),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn weight_program_main_passes() {
    let b = write_bundle(&main_frames(), Flavor::Weight, "main", false);
    let o = run(&args(&b, Kind::Main, Engine::Inproc, "", true))
        .await
        .unwrap();
    assert!(o.verdict.pass, "{:?}", failing(&o));
    assert!(shaping_distinct(&o) >= 2);
    // progress at the end exceeds the start (the "score going up" signal)
    let last = o.evals.last().unwrap();
    assert!(last.progress_score > o.evals[0].progress_score);
    assert_eq!(last.shaping_score, 12500.0); // score_total (whole score) at session-end
}

#[tokio::test(flavor = "multi_thread")]
async fn coarse_and_digits_programs_main_pass() {
    let server_dir = tempfile::tempdir().unwrap();
    let addr = spawn_scorer(server_dir.path()).await;
    for flavor in [Flavor::Coarse, Flavor::CoarseU8, Flavor::Digits] {
        let b = write_bundle(&main_frames(), flavor, "main", false);
        let inproc = run(&args(&b, Kind::Main, Engine::Inproc, &addr, true))
            .await
            .unwrap();
        assert!(inproc.verdict.pass, "{flavor:?}: {:?}", failing(&inproc));
        assert!(shaping_distinct(&inproc) >= 2, "{flavor:?}");
        let grpc = run(&args(&b, Kind::Main, Engine::Grpc, &addr, true))
            .await
            .unwrap();
        assert!(grpc.verdict.pass, "{flavor:?} grpc: {:?}", failing(&grpc));
        assert_eq!(grpc.evals, inproc.evals);
    }
    // the per-digit mirror: shaping = floor(score/1000) at session end
    let b = write_bundle(&main_frames(), Flavor::Digits, "main", false);
    let o = run(&args(&b, Kind::Main, Engine::Inproc, "", true))
        .await
        .unwrap();
    assert_eq!(o.evals.last().unwrap().shaping_score, 12.0);
    assert_eq!(o.evals.last().unwrap().stage_score, 2000.0);
}

#[tokio::test(flavor = "multi_thread")]
async fn synthetic_death_sibling_passes() {
    let b = write_bundle(&death_frames(), Flavor::Ladder, "death", false);
    let o = run(&args(&b, Kind::Sibling, Engine::Inproc, "", true))
        .await
        .unwrap();
    assert!(o.verdict.pass, "{:?}", failing(&o));
    assert_eq!(
        o.verdict
            .property("prune_iff_label")
            .unwrap()
            .detail
            .as_deref(),
        Some("prune_labels: 5")
    );
    assert_eq!(
        o.verdict
            .property("goal_iff_label")
            .unwrap()
            .detail
            .as_deref(),
        Some("goal_labels: 0")
    );

    // The same trace as a MAIN trajectory fails: the game-over score reset
    // regresses the ladder (every pair is checked on main).
    let o = run(&args(&b, Kind::Main, Engine::Inproc, "", true))
        .await
        .unwrap();
    assert!(!o.verdict.pass);
    assert!(!o.verdict.property("stage_monotone").unwrap().pass);
    assert!(
        !o.verdict
            .property("progress_monotone_over_alive")
            .unwrap()
            .pass
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn synthetic_timer_sibling_passes() {
    for flavor in [Flavor::Ladder, Flavor::Digits] {
        let b = write_bundle(&timer_frames(), flavor, "timer", false);
        let o = run(&args(&b, Kind::Sibling, Engine::Inproc, "", true))
            .await
            .unwrap();
        assert!(o.verdict.pass, "{flavor:?}: {:?}", failing(&o));
        let expected = if flavor.has_timer_penalty() { 3 } else { 2 };
        assert_eq!(
            o.verdict
                .property("prune_iff_label")
                .unwrap()
                .detail
                .as_deref(),
            Some(format!("prune_labels: {expected}").as_str()),
            "{flavor:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn repack_fallback_roundtrips_and_is_labeled() {
    let b = write_bundle(&main_frames(), Flavor::Ladder, "main", false);
    let raw = run(&args(&b, Kind::Main, Engine::Inproc, "", true))
        .await
        .unwrap();
    let a = args(&b, Kind::Main, Engine::Inproc, "", false);
    let repacked = run(&a).await.unwrap();
    assert!(repacked.verdict.pass, "{:?}", failing(&repacked));
    assert_eq!(repacked.evidence.bytes_source, "repacked");
    assert!(evidence_text(&a).contains("\"bytes_source\": \"repacked\""));
    assert_eq!(repacked.evals, raw.evals);

    // trace-only handoff (no --captures at all): re-pack from trace rows
    let mut a = args(&b, Kind::Main, Engine::Inproc, "", false);
    a.captures = None;
    let trace_only = run(&a).await.unwrap();
    assert!(trace_only.verdict.pass, "{:?}", failing(&trace_only));
    assert_eq!(trace_only.evals, raw.evals);
    assert!(trace_only.evidence.captures_hash.is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_bcd_frame_fails_no_item_errors() {
    let mut frames = main_frames();
    frames[13].bad_bcd = true;
    let bad_frame_index = 12 + 45 * 13;
    let b = write_bundle(&frames, Flavor::Ladder, "main", false);
    let server_dir = tempfile::tempdir().unwrap();
    let addr = spawn_scorer(server_dir.path()).await;
    let mut outcomes = Vec::new();
    for engine in [Engine::Inproc, Engine::Grpc] {
        let o = run(&args(&b, Kind::Main, engine, &addr, true))
            .await
            .unwrap();
        assert!(!o.verdict.pass);
        let p = o.verdict.property("no_item_errors").unwrap();
        assert!(!p.pass, "{engine:?}");
        assert_eq!(p.violations, 1);
        let (frame, reason) = p.first.clone().unwrap();
        assert_eq!(frame, bad_frame_index, "{engine:?}");
        assert!(reason.contains("DECODE_FAILED"), "{engine:?}: {reason}");
        // the error kind never carries the offending byte value
        assert!(
            !reason.contains("0xa0") && !reason.contains("0xA0"),
            "{reason}"
        );
        // every other property still holds (the errored frame is skipped)
        for name in [
            "stage_monotone",
            "active_stages_match",
            "highest_milestone_match",
            "prune_iff_label",
            "goal_iff_label",
        ] {
            assert!(o.verdict.property(name).unwrap().pass, "{engine:?} {name}");
        }
        outcomes.push(o);
    }
    // Now that `item_error_kind` is collapsed to the bare enum name on both
    // engines (review finding I1/S2), the "engines cannot drift" claim
    // holds even on a run with an item error.
    assert_eq!(outcomes[1].evals, outcomes[0].evals);
}

#[tokio::test(flavor = "multi_thread")]
async fn layout_hash_mismatch_fails_before_scoring() {
    let b = write_bundle(&main_frames(), Flavor::Ladder, "main", true);
    // grpc engine pointed at a port with no server: if the layout check did
    // not run first, the error would be a connection failure.
    let err = run(&args(
        &b,
        Kind::Main,
        Engine::Grpc,
        "http://127.0.0.1:1",
        true,
    ))
    .await
    .unwrap_err();
    match err {
        TrajevalError::Input(msg) => assert!(msg.contains("layout_hash_mismatch"), "{msg}"),
        other => panic!("expected an input error, got {other}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_capture_row_fails_join_complete() {
    let b = write_bundle(&main_frames(), Flavor::Ladder, "main", false);
    // Drop the 5th index row AND blank its trace row's decoded fields, so
    // neither the capture index nor the trace-row repack fallback (which
    // trajeval tries first) can recover this frame's bytes.
    let text = std::fs::read_to_string(&b.captures).unwrap();
    let kept: Vec<&str> = text
        .lines()
        .enumerate()
        .filter(|(i, _)| *i != 4)
        .map(|(_, l)| l)
        .collect();
    std::fs::write(&b.captures, kept.join("\n") + "\n").unwrap();

    let trace_text = std::fs::read_to_string(&b.trace).unwrap();
    let patched: Vec<String> = trace_text
        .lines()
        .enumerate()
        .map(|(i, l)| {
            if i == 4 {
                let mut row: serde_json::Value = serde_json::from_str(l).unwrap();
                row["decoded_order"] = serde_json::json!([]);
                row["decoded_values"] = serde_json::json!([]);
                row.to_string()
            } else {
                l.to_string()
            }
        })
        .collect();
    std::fs::write(&b.trace, patched.join("\n") + "\n").unwrap();

    let o = run(&args(&b, Kind::Main, Engine::Inproc, "", true))
        .await
        .unwrap();
    assert!(!o.verdict.pass);

    // The label<->eval join stays 1:1 (a `MISSING_CAPTURE` item error is
    // spliced in at the right position instead of shifting every later
    // index), so join_complete itself still passes.
    assert!(o.verdict.property("join_complete").unwrap().pass);

    let bad_frame_index = 12 + 45 * 4;
    let p = o.verdict.property("no_item_errors").unwrap();
    assert!(!p.pass);
    assert_eq!(p.first.as_ref().unwrap().0, bad_frame_index);
    assert!(p.first.as_ref().unwrap().1.contains("MISSING_CAPTURE"));

    // The one missing frame does not misattribute violations to its
    // neighbours: every label-match property still holds.
    for name in [
        "active_stages_match",
        "highest_milestone_match",
        "first_boss_coverage_match",
        "strict_increase_at_transition",
    ] {
        assert!(o.verdict.property(name).unwrap().pass, "{name}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn tampered_artifact_is_an_input_error() {
    let b = write_bundle(&main_frames(), Flavor::Ladder, "main", false);
    let blob = b
        .artifacts_root
        .join("artifacts/feature-bytes")
        .join(format!("host-main-{:07}.bin", 12 + 45 * 3));
    let mut bytes = std::fs::read(&blob).unwrap();
    bytes[8] ^= 0xFF;
    std::fs::write(&blob, bytes).unwrap();
    let err = run(&args(&b, Kind::Main, Engine::Inproc, "", true))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("integrity failure"), "{err}");
}

#[test]
fn cli_lists_every_flag_with_its_env_fallback() {
    use clap::{CommandFactory, Parser};
    let help = Args::command().render_long_help().to_string();
    for (flag, env) in [
        ("--map", "SCORER_TRAJ_MAP"),
        ("--program", "SCORER_TRAJ_PROGRAM"),
        ("--layout", "SCORER_TRAJ_LAYOUT"),
        ("--captures", "SCORER_TRAJ_CAPTURES"),
        ("--artifacts-root", "SCORER_TRAJ_ARTIFACTS_ROOT"),
        ("--trace", "SCORER_TRAJ_TRACE"),
        ("--kind", "SCORER_TRAJ_KIND"),
        ("--ladder-prefix", "SCORER_TRAJ_LADDER_PREFIX"),
        ("--engine", "SCORER_TRAJ_ENGINE"),
        ("--addr", "SCORER_TRAJ_ADDR"),
        ("--experiment-id", "SCORER_TRAJ_EXPERIMENT_ID"),
        ("--coverage-stage", "SCORER_TRAJ_COVERAGE_STAGE"),
        ("--evidence-out", "SCORER_TRAJ_EVIDENCE_OUT"),
        ("--report-out", "SCORER_TRAJ_REPORT_OUT"),
        ("--verbose", "SCORER_TRAJ_VERBOSE"),
    ] {
        assert!(help.contains(flag), "{flag}");
        assert!(help.contains(env), "{env}");
    }
    let a = Args::try_parse_from([
        "trajeval",
        "--map",
        "m.yaml",
        "--program",
        "p.yaml",
        "--layout",
        "l.json",
        "--trace",
        "t.jsonl",
        "--kind",
        "sibling",
        "--engine",
        "grpc",
    ])
    .unwrap();
    assert_eq!(a.kind, Kind::Sibling);
    assert_eq!(a.engine, Engine::Grpc);
    assert_eq!(a.ladder_prefix, "score_");
    assert_eq!(a.addr, "http://127.0.0.1:7440");
    assert_eq!(a.experiment_id, None);
    assert_eq!(a.coverage_stage, "first_boss");
}
