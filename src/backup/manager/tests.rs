use super::calendar::Calendar;
use super::{Journal, Limiter, Manager, REQUEST_CAPACITY, retry_delay};
use crate::backup::{Job, Schedule};
use chrono::{
    Duration as CalendarDuration, FixedOffset, LocalResult, NaiveDate, NaiveDateTime, Offset,
    TimeZone, Utc,
};
use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn job(id: &str) -> Job {
    Job {
        id: id.into(),
        name: id.into(),
        enabled: true,
        source_dir: PathBuf::from("source"),
        destination_dir: PathBuf::from("destination"),
        folder_pattern: "{source_name}".into(),
        skip_unchanged: true,
        protected: Vec::new(),
        writers: Vec::new(),
        schedule: Schedule {
            frequency: "daily".into(),
            time: "02:30".into(),
            day_of_week: None,
            day_of_month: None,
        },
    }
}

fn utc(year: i32, month: u32, day: u32, hour: u32) -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, hour, 0, 0).unwrap()
}

const TEST_TIMEOUT: Duration = Duration::from_secs(15);

pub(super) struct Pause {
    boundary: &'static str,
    reached: mpsc::Sender<()>,
    release: mpsc::Receiver<()>,
}

thread_local! {
    static IO_PAUSE: RefCell<Option<Pause>> = const { RefCell::new(None) };
}

pub(super) fn take_pause() -> Option<Pause> {
    IO_PAUSE.take()
}

pub(super) fn install_pause(pause: Option<Pause>) {
    IO_PAUSE.replace(pause);
}

pub(super) fn pause_at(boundary: &str) {
    let pause = IO_PAUSE.with(|slot| {
        if slot
            .borrow()
            .as_ref()
            .is_some_and(|p| p.boundary == boundary)
        {
            slot.take()
        } else {
            None
        }
    });
    if let Some(Pause {
        reached, release, ..
    }) = pause
    {
        let _ = reached.send(());
        let _ = release.recv_timeout(TEST_TIMEOUT);
    }
}

fn block_worker_at(boundary: &'static str) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
    let (reached, at_boundary) = mpsc::channel();
    let (release, released) = mpsc::channel();
    install_pause(Some(Pause {
        boundary,
        reached,
        release: released,
    }));
    (at_boundary, release)
}

fn wait_until(mut condition: impl FnMut() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(
            start.elapsed() < TEST_TIMEOUT,
            "timed out waiting for backup"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn fixture_job(root: &Path, id: &str) -> Job {
    let mut spec = job(id);
    spec.source_dir = root.join(format!("input-{id}"));
    spec.destination_dir = root.join(format!("output-{id}"));
    for directory in [&spec.source_dir, &spec.destination_dir] {
        fs::create_dir(directory).unwrap();
    }
    fs::write(spec.source_dir.join("project"), vec![42u8; 400_000]).unwrap();
    fs::write(spec.destination_dir.join("foreign"), b"preserve").unwrap();
    spec
}

fn publication_count(spec: &Job) -> usize {
    let prefix = spec.source_dir.file_name().unwrap().to_str().unwrap();
    fs::read_dir(&spec.destination_dir)
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(prefix))
        .count()
}

#[test]
fn monthly_clamps_without_drifting_and_never_replays_consumed_days() {
    let mut job = job("grinder");
    job.schedule.frequency = "monthly".into();
    job.schedule.day_of_month = Some(31);
    let calendar = Calendar::parse(&job.schedule).unwrap();
    let february = calendar.next(&Utc, utc(2028, 2, 1, 0), None).unwrap();
    assert_eq!(
        february.civil.date(),
        NaiveDate::from_ymd_opt(2028, 2, 29).unwrap()
    );
    let march = calendar
        .next(&Utc, utc(2028, 2, 1, 0), Some(february.civil))
        .unwrap();
    assert_eq!(
        march.civil.date(),
        NaiveDate::from_ymd_opt(2028, 3, 31).unwrap()
    );
}

#[test]
fn weekly_slot_skips_consumed_occurrence_after_backward_clock_step() {
    let mut spec = job("mill");
    spec.schedule.frequency = "weekly".into();
    spec.schedule.day_of_week = Some("Monday".into());
    let calendar = Calendar::parse(&spec.schedule).unwrap();
    let now = utc(2026, 12, 4, 9);
    let first = calendar.next(&Utc, now, None).unwrap();
    assert_eq!(
        first.utc,
        utc(2026, 12, 7, 2) + CalendarDuration::minutes(30)
    );
    let following = calendar.next(&Utc, now, Some(first.civil)).unwrap();
    assert_eq!(following.utc, first.utc + CalendarDuration::weeks(1));
    assert_eq!(
        calendar.next(&Utc, first.utc, None).unwrap().utc,
        following.utc
    );
}

#[derive(Clone, Debug)]
struct TransitionZone;

impl TimeZone for TransitionZone {
    type Offset = FixedOffset;

    fn from_offset(_: &FixedOffset) -> Self {
        Self
    }

    fn offset_from_local_date(&self, date: &NaiveDate) -> LocalResult<FixedOffset> {
        self.offset_from_local_datetime(&date.and_hms_opt(0, 0, 0).unwrap())
    }

    fn offset_from_local_datetime(&self, local: &NaiveDateTime) -> LocalResult<FixedOffset> {
        let spring = NaiveDate::from_ymd_opt(2026, 3, 8)
            .unwrap()
            .and_hms_opt(2, 0, 0)
            .unwrap();
        let fall = NaiveDate::from_ymd_opt(2026, 11, 1)
            .unwrap()
            .and_hms_opt(2, 0, 0)
            .unwrap();
        let hour = CalendarDuration::hours(1);
        let standard = FixedOffset::west_opt(6 * 3600).unwrap();
        let summer = FixedOffset::west_opt(5 * 3600).unwrap();
        match *local {
            value if value < spring => LocalResult::Single(standard),
            value if value < spring + hour => LocalResult::None,
            value if value < fall => LocalResult::Single(summer),
            value if value < fall + hour => LocalResult::Ambiguous(summer, standard),
            _ => LocalResult::Single(standard),
        }
    }

    fn offset_from_utc_date(&self, date: &NaiveDate) -> FixedOffset {
        self.offset_from_utc_datetime(&date.and_hms_opt(0, 0, 0).unwrap())
    }

    fn offset_from_utc_datetime(&self, instant: &NaiveDateTime) -> FixedOffset {
        let spring = utc(2026, 3, 8, 8).naive_utc();
        let fall = utc(2026, 11, 1, 8).naive_utc();
        FixedOffset::west_opt(if (spring..fall).contains(instant) {
            5 * 3600
        } else {
            6 * 3600
        })
        .unwrap()
        .fix()
    }
}

#[test]
fn daily_slot_handles_dst_gap_fold_and_timezone_change() {
    let calendar = Calendar::parse(&job("mill").schedule).unwrap();
    let spring = calendar
        .next(&TransitionZone, utc(2026, 3, 8, 6), None)
        .unwrap();
    assert_eq!(spring.utc, utc(2026, 3, 8, 8));
    let fall = calendar
        .next(&TransitionZone, utc(2026, 11, 1, 6), None)
        .unwrap();
    assert_eq!(
        fall.utc,
        utc(2026, 11, 1, 7) + CalendarDuration::minutes(30)
    );
    let later = calendar
        .next(&TransitionZone, fall.utc + CalendarDuration::hours(1), None)
        .unwrap();
    assert_eq!(
        later.civil.date(),
        NaiveDate::from_ymd_opt(2026, 11, 2).unwrap()
    );
    assert_ne!(calendar.resolve(&Utc, fall.civil).unwrap().utc, fall.utc);
}

#[test]
fn journal_restarts_unfinished_operations_and_parks_changed_jobs() {
    let root = tempfile::tempdir().unwrap();
    let now = utc(2026, 12, 1, 0);
    let mut job = job("mill");
    let mut journal = Journal::open(root.path()).unwrap();
    let owner = journal.owner.clone();
    let generation = journal.configure(&[job.clone()], now).unwrap().remove(0);
    let operation = journal.request(&generation.id, true, now).unwrap();
    let initial_attempt = journal.begin_attempt(&operation, now).unwrap();
    drop(journal);

    let mut journal = Journal::open(root.path()).unwrap();
    assert_eq!(journal.owner, owner);
    job.name = "Renamed mill".into();
    assert_eq!(
        journal.configure(&[job.clone()], now).unwrap()[0].id,
        generation.id
    );
    let pending = journal.pending().unwrap();
    assert_eq!(pending[0].id, operation);
    assert!(pending[0].force);
    let retry = journal.begin_attempt(&operation, now).unwrap();
    assert_ne!(retry, initial_attempt);

    job.destination_dir.push("changed");
    assert_ne!(journal.configure(&[job], now).unwrap()[0].id, generation.id);
    assert!(journal.pending().unwrap().is_empty());
    assert_eq!(journal.parked("mill").unwrap(), 1);
}

#[test]
fn version_one_migrates_without_losing_requests_or_owner() {
    let root = tempfile::tempdir().unwrap();
    let now = Utc::now();
    let mut journal = Journal::open(root.path()).unwrap();
    let owner = journal.owner.clone();
    let generation = journal.configure(&[job("mill")], now).unwrap().remove(0);
    let operation = journal.request(&generation.id, true, now).unwrap();
    let old_attempt = journal.begin_attempt(&operation, now).unwrap();
    let queued = journal.request(&generation.id, false, now).unwrap();
    drop(journal);
    let path = root.path().join("backup_state.db");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "ALTER TABLE requests DROP COLUMN publication_intent; PRAGMA user_version = 1",
    )
    .unwrap();
    drop(db);

    let journal = Journal::open(root.path()).unwrap();
    assert_eq!(journal.owner, owner);
    let pending = journal.pending().unwrap().remove(0);
    assert_eq!(pending.id, operation);
    assert!(pending.force);
    assert_eq!(pending.publication_intent, Some(0));
    let untouched = journal.pending().unwrap().remove(1);
    assert_eq!(untouched.id, queued);
    assert_eq!(untouched.publication_intent, None);
    assert!(
        journal
            .mark_publication_intent(&operation, &old_attempt, 1)
            .is_err()
    );
    let legacy_attempt = journal.begin_attempt(&operation, now).unwrap();
    assert!(
        journal
            .mark_publication_intent(&operation, &legacy_attempt, 1)
            .is_err()
    );
    let attempt = journal.begin_attempt(&queued, now).unwrap();
    assert!(
        journal
            .mark_publication_intent(&queued, &attempt, 0)
            .is_err()
    );
    journal
        .mark_publication_intent(&queued, &attempt, 2)
        .unwrap();
    assert!(
        journal
            .mark_publication_intent(&queued, &attempt, 1)
            .is_err()
    );
    drop(journal);
    let journal = Journal::open(root.path()).unwrap();
    assert_eq!(journal.pending().unwrap()[1].publication_intent, Some(2));
    let db = rusqlite::Connection::open(path).unwrap();
    let version: i32 = db
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 2);
}

#[test]
fn parked_publication_still_fences_only_its_destination_after_reload() {
    let root = tempfile::tempdir().unwrap();
    let now = Utc::now();
    let mut journal = Journal::open(root.path()).unwrap();
    let mut spec = job("mill");
    journal
        .bind_destination(&spec.destination_dir, "server-a")
        .unwrap();
    let generation = journal
        .configure(std::slice::from_ref(&spec), now)
        .unwrap()
        .remove(0);
    let operation = journal.request(&generation.id, true, now).unwrap();
    let attempt = journal.begin_attempt(&operation, now).unwrap();
    journal
        .mark_publication_intent(&operation, &attempt, 1)
        .unwrap();
    journal.interrupt(&operation, &attempt, now).unwrap();
    spec.schedule.time = "03:30".into();
    spec.enabled = false;
    journal.configure(std::slice::from_ref(&spec), now).unwrap();
    spec.enabled = true;
    journal.configure(std::slice::from_ref(&spec), now).unwrap();
    assert!(journal.pending().unwrap().is_empty());
    assert_eq!(journal.parked(&spec.id).unwrap(), 1);
    drop(journal);

    let mut journal = Journal::open(root.path()).unwrap();
    let error = journal
        .bind_destination(&spec.destination_dir, "server-a")
        .unwrap_err();
    assert!(error.starts_with("uncertain:"), "{error}");
    let alias = Path::new("destination-alias");
    assert!(journal.bind_destination(alias, "server-a").is_err());
    journal
        .bind_destination(Path::new("separate-destination"), "server-b")
        .unwrap();
}

#[test]
fn queue_capacity_and_force_requests_are_durable() {
    let root = tempfile::tempdir().unwrap();
    let mut journal = Journal::open(root.path()).unwrap();
    let now = utc(2026, 12, 1, 0);
    let generations = journal.configure(&[job("mill")], now).unwrap();
    let generation = &generations[0];
    for index in 0..REQUEST_CAPACITY {
        journal
            .request(&generation.id, index % 2 == 0, now)
            .unwrap();
    }
    assert!(journal.request(&generation.id, true, now).is_err());
    let pending = journal.pending().unwrap();
    assert_eq!(pending.len(), REQUEST_CAPACITY);
    assert!(pending[0].force);
    assert!(!pending[1].force);

    let due = generation.next.as_ref().unwrap();
    let slot = journal.enqueue_slot(&generation.id, due, now).unwrap();
    assert_eq!(
        journal.enqueue_slot(&generation.id, due, now).unwrap(),
        slot
    );
    assert_eq!(journal.pending().unwrap().len(), REQUEST_CAPACITY + 1);
}

#[test]
fn retry_and_bandwidth_are_bounded_and_monotonic() {
    let delays: Vec<_> = (1..=5)
        .map(|attempt| retry_delay(attempt, 15).as_secs())
        .collect();
    assert_eq!(delays, vec![30, 120, 300, 900, 900]);

    let start = Instant::now();
    let mut limiter = Limiter::new(8, start);
    assert_eq!(limiter.charge(1_000_000, start), Duration::from_millis(750));
    assert_eq!(
        limiter.charge(500_000, start + Duration::from_millis(750)),
        Duration::from_millis(500)
    );
    assert_eq!(
        limiter.charge(500_000, start + Duration::from_secs(10)),
        Duration::from_millis(250)
    );
    assert_eq!(
        Limiter::new(0, start).charge(1_000_000, start),
        Duration::ZERO
    );
}

#[test]
fn local_destination_binding_survives_restart_and_rejects_remap() {
    let root = tempfile::tempdir().unwrap();
    let destination = PathBuf::from("configured destination");
    let mut journal = Journal::open(root.path()).unwrap();
    journal.bind_destination(&destination, "server-a").unwrap();
    assert!(Journal::open(root.path()).is_err());
    drop(journal);

    let mut journal = Journal::open(root.path()).unwrap();
    assert!(journal.bind_destination(&destination, "server-b").is_err());
    journal.bind_destination(&destination, "server-a").unwrap();
}

#[cfg(windows)]
#[test]
fn windows_destination_binding_matches_legacy_path_spellings() {
    let root = tempfile::tempdir().unwrap();
    drop(Journal::open(root.path()).unwrap());
    let db = rusqlite::Connection::open(root.path().join("backup_state.db")).unwrap();
    for legacy in ["d:/backup/mill/", "\\\\nas/share/backups/"] {
        db.execute(
            "INSERT INTO destinations(path, identity) VALUES (?1, 'server-a')",
            [legacy],
        )
        .unwrap();
    }
    let mut journal = Journal::open(root.path()).unwrap();
    for path in [r"D:\BACKUP\Mill", r"\\NAS\share\backups"] {
        assert!(
            journal
                .bind_destination(Path::new(path), "server-b")
                .is_err()
        );
        journal
            .bind_destination(Path::new(path), "server-a")
            .unwrap();
    }
    let bindings: u32 = db
        .query_row("SELECT count(*) FROM destinations", [], |row| row.get(0))
        .unwrap();
    assert_eq!(bindings, 2);
}

#[test]
fn disabled_period_is_not_replayed() {
    let root = tempfile::tempdir().unwrap();
    let mut journal = Journal::open(root.path()).unwrap();
    let job = job("mill");
    let december = utc(2026, 12, 1, 0);
    let original = journal
        .configure(std::slice::from_ref(&job), december)
        .unwrap()
        .remove(0);
    drop(journal);
    super::deactivate_existing(root.path()).unwrap();

    let mut journal = Journal::open(root.path()).unwrap();
    let january = utc(2027, 1, 10, 0);
    let restarted = journal.configure(&[job], january).unwrap().remove(0);
    assert_ne!(original.id, restarted.id);
    assert!(january < restarted.next.unwrap().utc);
    assert!(journal.pending().unwrap().is_empty());
}

#[test]
fn stopping_keeps_unpublished_work_pending_but_preserves_recovery_fences() {
    for error in [
        "Backup cancelled",
        "inventory: backup cancelled",
        "copy: Backup cancelled",
    ] {
        assert!(super::is_interrupted(error, true, false));
        assert!(!super::is_interrupted(error, false, false));
    }
    for error in ["uncertain: backup cancelled", "blocked: backup cancelled"] {
        assert!(!super::is_interrupted(error, true, false));
        assert!(!super::is_interrupted(error, true, true));
    }
    assert!(!super::is_interrupted("write failed", true, false));
    assert!(super::is_interrupted("write failed", true, true));
}

#[test]
fn overdue_slots_drive_one_real_snapshot_and_do_not_replay_on_restart() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    let mut spec = job("overdue");
    spec.source_dir = root.path().join("input");
    spec.destination_dir = root.path().join("output");
    spec.skip_unchanged = false;
    for dir in [&spec.source_dir, &spec.destination_dir] {
        std::fs::create_dir(dir).unwrap();
    }
    std::fs::write(spec.source_dir.join("project"), b"stable").unwrap();
    let test_start = Utc::now();
    let old = test_start - CalendarDuration::days(30);
    let generation = Journal::open(&state)
        .unwrap()
        .configure(std::slice::from_ref(&spec), old)
        .unwrap()
        .remove(0);
    assert!(generation.next.unwrap().utc < Utc::now());
    let settings = crate::backup::Settings::default();
    let manager =
        super::Manager::start(vec![spec.clone()], settings.clone(), state.clone()).unwrap();
    let handle = manager.handle();
    let start = Instant::now();
    while handle.latest("overdue").is_none() {
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "{}",
            handle.status("overdue")
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let path = handle.latest("overdue").unwrap();
    assert_eq!(std::fs::read(path.join("project")).unwrap(), b"stable");
    drop(manager);
    let mut reopened = Journal::open(&state).unwrap();
    let next = reopened.configure(&[spec], Utc::now()).unwrap().remove(0);
    assert_eq!(next.id, generation.id);
    assert!(next.next.unwrap().utc > test_start);
    assert!(reopened.pending().unwrap().is_empty());
    assert_eq!(reopened.history(&next.id).unwrap().unwrap().latest, path);
}

#[test]
fn damaged_journal_and_competing_opener_do_not_reset_ownership() {
    let root = tempfile::tempdir().unwrap();
    let journal = Journal::open(root.path()).unwrap();
    assert!(Journal::open(root.path()).is_err());
    drop(journal);
    let db = root.path().join("backup_state.db");
    std::fs::write(&db, b"invalid database").unwrap();
    assert!(Journal::open(root.path()).is_err());
    assert_eq!(std::fs::read(&db).unwrap(), b"invalid database");
}

#[test]
fn future_or_ambiguous_journal_leaves_evidence_untouched() {
    for (mutation, expected) in [
        ("PRAGMA user_version = 99", "unsupported format"),
        ("DELETE FROM workstation", "workstation identity"),
        (
            "INSERT INTO workstation(id) VALUES ('bbbbbbbb-bbbb-4bbb-bbbb-bbbbbbbbbbbb')",
            "workstation identity",
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        let now = Utc::now();
        let mut journal = Journal::open(root.path()).unwrap();
        let generation = journal.configure(&[job("mill")], now).unwrap().remove(0);
        let operation = journal.request(&generation.id, true, now).unwrap();
        journal.begin_attempt(&operation, now).unwrap();
        drop(journal);

        let path = root.path().join("backup_state.db");
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(mutation).unwrap();
        drop(db);
        let evidence = fs::read(&path).unwrap();
        for _ in 0..2 {
            let result = Journal::open(root.path());
            assert!(
                result
                    .as_ref()
                    .err()
                    .is_some_and(|error| error.contains(expected)),
                "{mutation} yielded {:?}",
                result.err()
            );
            assert_eq!(fs::read(&path).unwrap(), evidence, "{mutation}");
        }
    }
}

#[test]
fn missing_state_leaves_remaining_ownership_evidence_untouched() {
    for (missing, retained) in [
        ("backup_state.lock", "backup_state.db"),
        ("backup_state.db", "backup_state.lock"),
    ] {
        let root = tempfile::tempdir().unwrap();
        drop(Journal::open(root.path()).unwrap());
        let lost = root.path().join(missing);
        let existing = root.path().join(retained);
        fs::rename(&lost, root.path().join("displaced")).unwrap();
        let evidence = fs::read(&existing).unwrap();
        for _ in 0..2 {
            assert!(Journal::open(root.path()).is_err(), "missing {missing}");
            assert!(!lost.exists());
            assert_eq!(fs::read(&existing).unwrap(), evidence);
        }
    }

    let root = tempfile::tempdir().unwrap();
    let intents = root.path().join("backup-intents");
    fs::create_dir(&intents).unwrap();
    fs::write(intents.join("foreign"), b"preserve").unwrap();
    assert!(Journal::open(root.path()).is_err());
    assert!(!root.path().join("backup_state.db").exists());
    assert!(!root.path().join("backup_state.lock").exists());
    assert_eq!(fs::read(intents.join("foreign")).unwrap(), b"preserve");
}

#[test]
fn hard_linked_state_leaves_foreign_files_untouched() {
    for name in [
        "backup_state.lock",
        "backup_state.db",
        "backup_state.db-journal",
        "backup_state.db-wal",
        "backup_state.db-shm",
    ] {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("state");
        drop(Journal::open(&state).unwrap());
        let state_file = state.join(name);
        let foreign = root.path().join("foreign");
        if !state_file.exists() {
            fs::write(&state_file, b"preserve").unwrap();
        }
        fs::hard_link(&state_file, &foreign).unwrap();
        let evidence = fs::read(&foreign).unwrap();
        for _ in 0..2 {
            let error = Journal::open(&state).err();
            assert!(
                error
                    .as_deref()
                    .is_some_and(|error| error.contains("hard links")),
                "{name} yielded {error:?}"
            );
            assert_eq!(fs::read(&foreign).unwrap(), evidence);
            assert_eq!(fs::read(&state_file).unwrap(), evidence);
        }
    }
}

#[test]
fn offline_attempts_yield_to_scheduled_manual_and_forced_work() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    let offline = fixture_job(root.path(), "a");
    let due = fixture_job(root.path(), "b");
    let manual = fixture_job(root.path(), "c");
    fs::rename(&offline.destination_dir, root.path().join("offline")).unwrap();
    let jobs = vec![offline.clone(), due.clone(), manual.clone()];
    let now = Utc::now();
    let mut journal = Journal::open(&state).unwrap();
    let generations = journal.configure(&jobs, now).unwrap();
    let offline_request = journal.request(&generations[0].id, false, now).unwrap();
    let slot = generations[1]
        .calendar
        .next(&chrono::Local, now - CalendarDuration::days(2), None)
        .unwrap();
    assert!(slot.utc < now);
    journal.set_next(&generations[1].id, &slot).unwrap();
    let scheduled = journal
        .enqueue_slot(&generations[1].id, &slot, now)
        .unwrap();
    let normal = journal.request(&generations[1].id, false, now).unwrap();
    let force = journal.request(&generations[1].id, true, now).unwrap();
    let other_job = journal.request(&generations[2].id, false, now).unwrap();
    drop(journal);

    let manager = Manager::start(jobs, Default::default(), state.clone()).unwrap();
    let handle = manager.handle();
    wait_until(|| {
        handle.status("a").starts_with("Retry")
            && handle.latest("c").is_some()
            && publication_count(&due) == 2
    });
    // The published directory can appear before verification and the journal commit.
    wait_until(|| handle.status("b").starts_with("Idle"));
    assert!(handle.latest("a").is_none());
    drop(manager);

    let journal = Journal::open(&state).unwrap();
    let pending = journal.pending().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, offline_request);
    assert_eq!(pending[0].failures, 1);
    assert!(pending[0].retry_at.is_some());
    let db = rusqlite::Connection::open(state.join("backup_state.db")).unwrap();
    let mut statement = db
        .prepare("SELECT operation, created FROM completions ORDER BY seq")
        .unwrap();
    let completed: Vec<(String, bool)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        completed,
        vec![
            (scheduled, true),
            (other_job, true),
            (normal, false),
            (force, true)
        ]
    );
    for spec in [&due, &manual] {
        let path = handle.latest(&spec.id).unwrap();
        assert_eq!(fs::read(path.join("project")).unwrap(), vec![42u8; 400_000]);
        assert_eq!(
            fs::read(spec.destination_dir.join("foreign")).unwrap(),
            b"preserve"
        );
    }
    assert_eq!(
        fs::read(root.path().join("offline/foreign")).unwrap(),
        b"preserve"
    );
}

#[test]
fn shutdown_waits_for_blocked_copy_or_rename_and_restarts_once() {
    for boundary in ["write", "receipt", "rename", "throttle"] {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("state");
        let spec = fixture_job(root.path(), "mill");
        let (reached, release) = block_worker_at(boundary);
        let mut settings = crate::backup::Settings::default();
        if boundary == "throttle" {
            settings.bandwidth_limit_mbps = 1;
        }
        let manager = Manager::start(vec![spec.clone()], settings, state.clone()).unwrap();
        let handle = manager.handle();
        handle.request(&spec.id, true).unwrap();
        reached.recv_timeout(TEST_TIMEOUT).unwrap();
        assert!(handle.status(&spec.id).starts_with("Running"), "{boundary}");
        assert!(handle.latest(&spec.id).is_none(), "{boundary}");
        assert_eq!(publication_count(&spec), usize::from(boundary == "rename"));

        let stop = std::thread::spawn(move || drop(manager));
        wait_until(|| handle.cancelled.load(Ordering::Acquire));
        let stopping = handle.status(&spec.id);
        let refused = handle.request(&spec.id, true);
        let replacement = Manager::start(vec![spec.clone()], Default::default(), state.clone());
        let blocked = !stop.is_finished();
        release.send(()).unwrap();
        stop.join().unwrap();

        assert!(
            stopping.starts_with("Waiting for backup worker to stop"),
            "{boundary}: {stopping}"
        );
        assert!(refused.is_err(), "{boundary}");
        assert!(replacement.is_err(), "{boundary}");
        assert!(blocked, "{boundary}");

        let pending = Journal::open(&state).unwrap().pending().unwrap();
        assert_eq!(pending.len(), 1, "{boundary}");
        assert!(pending[0].force);
        if boundary == "rename" {
            assert!(
                pending[0]
                    .error
                    .as_deref()
                    .unwrap()
                    .starts_with("uncertain:")
            );
            let db = rusqlite::Connection::open(state.join("backup_state.db")).unwrap();
            db.execute(
                "UPDATE requests SET retry_at = 0 WHERE id = ?1",
                [&pending[0].id],
            )
            .unwrap();
        } else {
            assert_eq!(pending[0].failures, 0, "{boundary}");
            assert!(pending[0].retry_at.is_none(), "{boundary}");
        }

        for _ in 0..2 {
            let manager =
                Manager::start(vec![spec.clone()], Default::default(), state.clone()).unwrap();
            let handle = manager.handle();
            wait_until(|| handle.latest(&spec.id).is_some());
            assert_eq!(publication_count(&spec), 1, "{boundary}");
            let published = handle.latest(&spec.id).unwrap();
            assert_eq!(
                fs::read(published.join("project")).unwrap(),
                vec![42u8; 400_000]
            );
            assert_eq!(
                fs::read(spec.destination_dir.join("foreign")).unwrap(),
                b"preserve"
            );
            drop(manager);
            assert!(Journal::open(&state).unwrap().pending().unwrap().is_empty());
            let db = rusqlite::Connection::open(state.join("backup_state.db")).unwrap();
            let completion: String = db
                .query_row("SELECT operation FROM completions", [], |row| row.get(0))
                .unwrap();
            assert_eq!(completion, pending[0].id);
        }
    }
}

#[cfg(windows)]
#[test]
fn journal_holds_lock_path_and_its_ancestors_in_place() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("parent").join("state");
    let journal = Journal::open(&state).unwrap();
    let lock = state.join("backup_state.lock");
    let displaced = root.path().join("displaced");
    for path in [&lock, &state, &root.path().join("parent")] {
        assert!(fs::rename(path, &displaced).is_err(), "{path:?}");
        assert!(!displaced.exists());
        assert!(Journal::open(&state).is_err());
    }
    drop(journal);
    fs::rename(&lock, &displaced).unwrap();
    fs::rename(&displaced, &lock).unwrap();
    Journal::open(&state).unwrap();
}

#[test]
fn journal_and_publication_crash_matrix() {
    use std::{fs, process::Command};
    fn project(root: &std::path::Path) -> Job {
        let mut spec = job("crash");
        spec.source_dir = root.join("input");
        spec.destination_dir = root.join("output");
        spec
    }

    if std::env::var_os("SYNCDIR_UNIT_CRASH").is_some() {
        let root = std::env::current_dir().unwrap();
        assert!(root.join("fixture.marker").is_file());
        let manager =
            super::Manager::start(vec![project(&root)], Default::default(), root.join("state"))
                .unwrap();
        manager.handle().request("crash", true).unwrap();
        let start = Instant::now();
        while manager.handle().latest("crash").is_none() {
            assert!(
                start.elapsed() < Duration::from_secs(12),
                "{}",
                manager.handle().status("crash")
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("did not terminate at the selected boundary");
    }

    let boundaries = [
        "before-request",
        "request",
        "stage",
        "write",
        "flush",
        "pending",
        "receipt",
        "rename",
        "verified",
        "committed",
        "complete",
    ];
    for (boundary, lost_receipts, legacy) in boundaries
        .into_iter()
        .map(|boundary| (boundary, false, false))
        .chain([
            ("rename", true, false),
            ("rename", true, true),
            ("rename", false, true),
        ])
    {
        let root = tempfile::tempdir().unwrap();
        let spec = project(root.path());
        let state = root.path().join("state");
        fs::write(root.path().join("fixture.marker"), []).unwrap();
        fs::create_dir(&spec.source_dir).unwrap();
        fs::create_dir(&spec.destination_dir).unwrap();
        fs::write(spec.source_dir.join("project"), vec![42u8; 400_000]).unwrap();
        fs::write(spec.destination_dir.join("foreign"), b"preserve").unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .current_dir(root.path())
            .env("SYNCDIR_UNIT_CRASH", boundary)
            .arg("journal_and_publication_crash_matrix")
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(71), "{boundary}");
        if legacy {
            rusqlite::Connection::open(state.join("backup_state.db"))
                .unwrap()
                .execute_batch(
                    "ALTER TABLE requests DROP COLUMN publication_intent; PRAGMA user_version = 1",
                )
                .unwrap();
        }
        let operation = if lost_receipts {
            let request = Journal::open(&state).unwrap().pending().unwrap().remove(0);
            assert_eq!(request.publication_intent, Some(if legacy { 0 } else { 1 }));
            let operation = request.id;
            fs::remove_dir_all(state.join("backup-intents/crash").join(&operation)).unwrap();
            fs::remove_dir_all(
                spec.destination_dir
                    .join(".syncdir/pending/crash")
                    .join(&operation),
            )
            .unwrap();
            Some(operation)
        } else {
            None
        };
        for restart in 1..=2 {
            let manager =
                super::Manager::start(vec![spec.clone()], Default::default(), state.clone())
                    .unwrap();
            let handle = manager.handle();
            if let Some(operation) = &operation {
                let db = rusqlite::Connection::open(state.join("backup_state.db")).unwrap();
                wait_until(|| {
                    assert!(
                        handle.latest("crash").is_none(),
                        "recovery reported false success after losing both receipts"
                    );
                    let failed: i64 = db.query_row(
                        "SELECT count(*) FROM attempts WHERE operation = ?1 AND error LIKE 'uncertain:%'",
                        [operation],
                        |row| row.get(0),
                    ).unwrap();
                    failed == restart && handle.status("crash").starts_with("Recovery required")
                });
                assert!(handle.latest("crash").is_none());
                assert_eq!(
                    fs::read(spec.destination_dir.join("input/project")).unwrap(),
                    vec![42; 400_000]
                );
            } else if boundary != "before-request" {
                let start = Instant::now();
                while handle.latest("crash").is_none() {
                    assert!(
                        start.elapsed() < Duration::from_secs(15),
                        "{boundary} {}",
                        handle.status("crash")
                    );
                    std::thread::sleep(Duration::from_millis(25));
                }
                let path = handle.latest("crash").unwrap();
                assert_eq!(fs::read(path.join("project")).unwrap(), vec![42u8; 400_000]);
            }
            drop(manager);
            let pending = Journal::open(&state).unwrap().pending().unwrap();
            if let Some(operation) = &operation {
                assert_eq!(pending.len(), 1);
                assert_eq!(&pending[0].id, operation);
                assert!(
                    pending[0]
                        .error
                        .as_deref()
                        .unwrap()
                        .starts_with("uncertain:")
                );
                let db = rusqlite::Connection::open(state.join("backup_state.db")).unwrap();
                db.execute(
                    "UPDATE requests SET retry_at = 0 WHERE id = ?1",
                    [operation],
                )
                .unwrap();
            } else {
                assert!(pending.is_empty());
            }
            assert_eq!(
                fs::read(spec.destination_dir.join("foreign")).unwrap(),
                b"preserve"
            );
            // A folder count alone cannot prove that the local and remote
            // commits refer to the same operation after two restarts.
            let db = rusqlite::Connection::open(state.join("backup_state.db")).unwrap();
            let completed = db
                .prepare("SELECT operation FROM completions")
                .unwrap()
                .query_map([], |row| row.get::<_, String>(0))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            let manifests = spec.destination_dir.join(".syncdir/manifests/crash");
            let expected = usize::from(boundary != "before-request" && !lost_receipts);
            assert_eq!(completed.len(), expected, "{boundary}");
            if manifests.try_exists().unwrap() {
                assert_eq!(
                    fs::read_dir(&manifests).unwrap().count(),
                    expected,
                    "{boundary}"
                );
            }
            for id in completed {
                let record: serde_json::Value = serde_json::from_slice(
                    &fs::read(manifests.join(format!("{id}.json"))).unwrap(),
                )
                .unwrap();
                assert_eq!(record["operation_id"], id);
                assert_eq!(record["status"], "committed");
            }
            let copies = fs::read_dir(&spec.destination_dir)
                .unwrap()
                .filter(|entry| {
                    entry
                        .as_ref()
                        .unwrap()
                        .file_name()
                        .to_string_lossy()
                        .starts_with("input")
                })
                .count();
            assert_eq!(
                copies,
                usize::from(boundary != "before-request"),
                "{boundary}"
            );
        }
    }
}

#[test]
fn previous_publication_follows_bound_storage_across_path_aliases() {
    let root = tempfile::tempdir().unwrap();
    let mut journal = Journal::open(root.path()).unwrap();
    let now = Utc::now();
    let original = job("mill");
    let generation = journal
        .configure(std::slice::from_ref(&original), now)
        .unwrap()
        .remove(0);
    let operation = journal.request(&generation.id, true, now).unwrap();
    let attempt = journal.begin_attempt(&operation, now).unwrap();
    journal
        .bind_destination(&original.destination_dir, "storage-id")
        .unwrap();
    journal
        .complete(
            &operation,
            &attempt,
            now,
            &(
                original.destination_dir.join("published"),
                true,
                String::new(),
            ),
            None,
        )
        .unwrap();
    let alias = Path::new("other-spelling");
    journal.bind_destination(alias, "storage-id").unwrap();
    assert_eq!(
        journal.previous_publication("mill", alias).unwrap(),
        Some(operation.clone())
    );
    let mut new_job = original.clone();
    new_job.destination_dir = alias.into();
    let edited = journal.configure(&[new_job], now).unwrap().remove(0);
    let check = journal.request(&edited.id, false, now).unwrap();
    let attempt = journal.begin_attempt(&check, now).unwrap();
    journal
        .complete(
            &check,
            &attempt,
            now,
            &(alias.join("published"), false, String::new()),
            None,
        )
        .unwrap();
    let history = journal.history(&edited.id).unwrap().unwrap();
    assert_eq!(history.last_snapshot.unwrap().timestamp(), now.timestamp());
    assert_eq!(history.publication.unwrap().0, operation);
    let different = Path::new("different-storage");
    journal.bind_destination(different, "different-id").unwrap();
    assert_eq!(
        journal.previous_publication("mill", different).unwrap(),
        None
    );
}

#[test]
fn civil_slot_survives_changed_zone_restart_and_calendar_edits() {
    let temp = tempfile::tempdir().unwrap();
    let mut settings = job("mill");
    let mut db = Journal::open(temp.path()).unwrap();
    let now = utc(2026, 1, 1, 0);
    let id = db.configure(&[settings.clone()], now).unwrap().remove(0).id;
    let calendar = Calendar::parse(&settings.schedule).unwrap();
    let fixed = FixedOffset::west_opt(6 * 3600).unwrap();
    // Both zones agree in January, but only one advances in March.
    assert_eq!(
        calendar.next(&TransitionZone, now, None).unwrap(),
        calendar.next(&fixed, now, None).unwrap()
    );
    for month in [3, 11] {
        let day = if month == 3 { 8 } else { 1 };
        let before = utc(2026, month, day, 6);
        let slot = calendar.next(&TransitionZone, before, None).unwrap();
        let changed = calendar.resolve(&fixed, slot.civil).unwrap();
        assert_ne!(slot.utc, changed.utc);
        let operation = db.enqueue_slot(&id, &slot, slot.utc).unwrap();
        let attempt = db.begin_attempt(&operation, slot.utc).unwrap();
        drop(db);
        db = Journal::open(temp.path()).unwrap();
        assert_eq!(db.enqueue_slot(&id, &changed, before).unwrap(), operation);
        let pending = db.pending().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].slot.as_ref(), Some(&slot));
        let retry = db.begin_attempt(&operation, changed.utc).unwrap();
        assert_ne!(attempt, retry);
        let next = calendar.next(&fixed, before, Some(slot.civil)).unwrap();
        assert!(next.civil > slot.civil);
        db.complete(
            &operation,
            &retry,
            changed.utc,
            &("verified".into(), true, String::new()),
            Some((&id, &next)),
        )
        .unwrap();
        assert_eq!(db.enqueue_slot(&id, &slot, before).unwrap(), operation);
        assert!(db.pending().unwrap().is_empty());
    }
    settings.schedule.frequency = "monthly".into();
    settings.schedule.day_of_month = Some(26);
    let generation = db.configure(&[settings.clone()], now).unwrap().remove(0);
    let calendar = Calendar::parse(&settings.schedule).unwrap();
    let due = calendar.next(&Utc, utc(2026, 12, 1, 0), None).unwrap();
    let resumed = utc(2026, 12, 28, 10);
    let op = db.enqueue_slot(&generation.id, &due, resumed).unwrap();
    let attempt = db.begin_attempt(&op, resumed).unwrap();
    db.fail(
        &op,
        &attempt,
        resumed,
        Some(resumed + CalendarDuration::minutes(15)),
        Some("offline"),
    )
    .unwrap();
    drop(db);
    let mut db = Journal::open(temp.path()).unwrap();
    assert_eq!(db.pending().unwrap()[0].slot.as_ref(), Some(&due));
    let next = calendar.next(&Utc, resumed, Some(due.civil)).unwrap();
    assert_eq!(
        due.civil.date(),
        NaiveDate::from_ymd_opt(2026, 12, 26).unwrap()
    );
    assert_eq!(
        next.civil.date(),
        NaiveDate::from_ymd_opt(2027, 1, 26).unwrap()
    );
    settings.schedule.day_of_month = Some(29);
    let edited = db.configure(&[settings], resumed).unwrap().remove(0);
    assert_ne!(generation.id, edited.id);
    assert!(db.pending().unwrap().is_empty());
    assert_eq!(db.parked("mill").unwrap(), 1);
}

#[test]
fn unchanged_after_schedule_edit_retains_snapshot_date_for_same_job_and_path() {
    let root = tempfile::tempdir().unwrap();
    let mut db = Journal::open(root.path()).unwrap();
    let mut spec = job("mill");
    let created = utc(2026, 12, 1, 0);
    for (hour, day, path, copied) in [
        ("01:00", 1, "mill", true),
        ("02:00", 2, "mill", false),
        ("03:00", 3, "other", false),
    ] {
        spec.schedule.time = hour.into();
        let checked = utc(2026, 12, day, 0);
        let id = db.configure(&[spec.clone()], checked).unwrap().remove(0).id;
        let op = db.request(&id, false, checked).unwrap();
        let attempt = db.begin_attempt(&op, checked).unwrap();
        db.complete(
            &op,
            &attempt,
            checked,
            &(path.into(), copied, String::new()),
            None,
        )
        .unwrap();
        let history = db.history(&id).unwrap().unwrap();
        assert_eq!(history.last_check, checked);
        assert_eq!(history.last_snapshot, (path == "mill").then_some(created));
    }
}

#[test]
fn bulk_and_force_compete_for_last_manual_slot_without_losing_due_work() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    let offline = fixture_job(root.path(), "unavailable");
    fs::rename(&offline.destination_dir, root.path().join("disconnected")).unwrap();
    let jobs = [
        fixture_job(root.path(), "mill"),
        fixture_job(root.path(), "plant"),
        offline,
    ];
    let mut db = Journal::open(&state).unwrap();
    // Do not cross a real daily boundary while draining a full queue.
    let now = chrono::Local
        .with_ymd_and_hms(2026, 12, 28, 12, 0, 0)
        .unwrap()
        .to_utc();
    super::FIXED_TIME.set(Some(now));
    let old = now - CalendarDuration::days(2);
    let generations = db.configure(&jobs, old).unwrap();
    for _ in 1..REQUEST_CAPACITY {
        db.request(&generations[0].id, false, old).unwrap();
    }
    drop(db);
    let (reached, release) = block_worker_at("write");
    let manager = Manager::start(jobs.to_vec(), Default::default(), state.clone()).unwrap();
    reached.recv_timeout(TEST_TIMEOUT).unwrap();
    let barrier = std::sync::Barrier::new(3);
    let (forced, manual, bulk) = std::thread::scope(|scope| {
        let single = scope.spawn(|| {
            barrier.wait();
            manager.handle().request("mill", false)
        });
        let force = scope.spawn(|| {
            barrier.wait();
            manager.handle().request("plant", true)
        });
        barrier.wait();
        let bulk = jobs
            .iter()
            .map(|job| manager.handle().request(&job.id, false))
            .collect::<Vec<_>>();
        (force.join().unwrap(), single.join().unwrap(), bulk)
    });
    let accepted = usize::from(forced.is_ok())
        + usize::from(manual.is_ok())
        + bulk.iter().filter(|r| r.is_ok()).count();
    assert_eq!(accepted, 1);
    for error in bulk
        .iter()
        .chain([&forced, &manual])
        .filter_map(|r| r.as_ref().err())
    {
        assert!(error.contains("queue is full"), "{error}");
    }
    let handle = manager.handle();
    let shutdown = std::thread::spawn(move || drop(manager));
    wait_until(|| handle.cancelled.load(Ordering::Acquire));
    release.send(()).unwrap();
    shutdown.join().unwrap();
    let pending = Journal::open(&state).unwrap().pending().unwrap();
    assert_eq!(pending.len(), REQUEST_CAPACITY + jobs.len());
    assert_eq!(
        pending.iter().filter(|r| r.force).count(),
        usize::from(forced.is_ok())
    );
    for job in &jobs {
        assert_eq!(
            pending
                .iter()
                .filter(|r| r.job_id == job.id && r.slot.is_some())
                .count(),
            1
        );
    }

    // Restart with the offline slot still due. Every accepted healthy request
    // must complete once, including whichever caller won the final queue slot.
    let expected: std::collections::BTreeSet<_> = pending
        .iter()
        .filter(|r| r.job_id != "unavailable")
        .map(|r| r.id.clone())
        .collect();
    let manager = Manager::start(jobs.to_vec(), Default::default(), state.clone()).unwrap();
    super::FIXED_TIME.set(None);
    let handle = manager.handle();
    let db = rusqlite::Connection::open(state.join("backup_state.db")).unwrap();
    let start = Instant::now();
    loop {
        let count: usize = db
            .query_row("SELECT COUNT(*) FROM completions", [], |row| row.get(0))
            .unwrap();
        if count == expected.len() && handle.status("unavailable").starts_with("Retry") {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(120),
            "only {count} completions"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    drop(db);
    drop(manager);
    let remaining = Journal::open(&state).unwrap().pending().unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].job_id, "unavailable");
    let db = rusqlite::Connection::open(state.join("backup_state.db")).unwrap();
    let completed = db
        .prepare("SELECT operation FROM completions")
        .unwrap()
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<Result<std::collections::BTreeSet<_>, _>>()
        .unwrap();
    assert_eq!(completed, expected);
    assert_eq!(publication_count(&jobs[0]), 1);
    assert_eq!(publication_count(&jobs[1]), 1 + usize::from(forced.is_ok()));
}

#[test]
fn latest_action_refuses_replaced_or_missing_snapshot_and_remapped_root() {
    let root = tempfile::tempdir().unwrap();
    let spec = fixture_job(root.path(), "mill");
    let manager = Manager::start(
        vec![spec.clone()],
        Default::default(),
        root.path().join("state"),
    )
    .unwrap();
    let handle = manager.handle();
    assert!(handle.snapshot("mill").is_none());
    handle.request("mill", false).unwrap();
    wait_until(|| handle.latest("mill").is_some());
    let folder = handle.latest("mill").unwrap();
    let revision = handle.snapshot("mill").unwrap();
    let destination = handle.destination("mill").unwrap();
    revision.with_folder(|p| assert_eq!(p, folder)).unwrap();
    let moved = root.path().join("moved");
    fs::rename(&folder, &moved).unwrap();
    assert_eq!(
        revision.with_folder(|_| panic!("opened missing folder")),
        Err(super::Availability::Missing)
    );
    fs::create_dir(&folder).unwrap();
    assert!(
        revision
            .with_folder(|_| panic!("opened replacement"))
            .is_err()
    );
    fs::remove_dir(&folder).unwrap();
    fs::rename(&moved, &folder).unwrap();
    revision.with_folder(|p| assert_eq!(p, folder)).unwrap();
    fs::rename(&spec.destination_dir, &moved).unwrap();
    fs::create_dir(&spec.destination_dir).unwrap();
    assert!(
        destination
            .with_folder(|_| panic!("opened remapped root"))
            .is_err()
    );
    assert!(
        revision
            .with_folder(|_| panic!("opened remapped revision"))
            .is_err()
    );
    assert_eq!(handle.latest("mill").unwrap(), folder);
    assert_eq!(fs::read_dir(&spec.destination_dir).unwrap().count(), 0);
}

#[test]
fn disconnected_access_denied_and_unknown_errors_remain_distinct() {
    use super::Availability;
    for code in [53, 64, 67, 1231, 1232] {
        assert_eq!(
            Availability::from(std::io::Error::from_raw_os_error(code)),
            Availability::Offline
        );
    }
    assert_eq!(
        Availability::from(std::io::Error::from(std::io::ErrorKind::PermissionDenied)),
        Availability::Denied
    );
    assert_eq!(
        Availability::from(std::io::Error::other("unclassified")),
        Availability::Unknown
    );
}

#[test]
fn location_probe_fences_remaps_before_first_publication() {
    let root = tempfile::tempdir().unwrap();
    let spec = fixture_job(root.path(), "mill");
    let manager = Manager::start(
        vec![spec.clone()],
        Default::default(),
        root.path().join("state"),
    )
    .unwrap();
    let location = manager.handle().destination("mill").unwrap();
    location.with_folder(|_| {}).unwrap();
    fs::rename(&spec.destination_dir, root.path().join("old")).unwrap();
    fs::create_dir(&spec.destination_dir).unwrap();
    assert!(
        location
            .with_folder(|_| panic!("unbound shortcut opened a different directory"))
            .is_err()
    );
}

#[test]
fn legacy_completion_uses_existing_local_receipt_without_republishing() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    let spec = fixture_job(root.path(), "mill");
    let manager = Manager::start(vec![spec.clone()], Default::default(), state.clone()).unwrap();
    manager.handle().request("mill", true).unwrap();
    wait_until(|| manager.handle().latest("mill").is_some());
    let path = manager.handle().latest("mill").unwrap();
    drop(manager);
    for intent in [None, Some(0)] {
        rusqlite::Connection::open(state.join("backup_state.db"))
            .unwrap()
            .execute("UPDATE requests SET publication_intent=?1", [intent])
            .unwrap();
        let manager =
            Manager::start(vec![spec.clone()], Default::default(), state.clone()).unwrap();
        manager
            .handle()
            .snapshot("mill")
            .unwrap()
            .with_folder(|p| assert_eq!(p, path))
            .unwrap();
        assert_eq!(publication_count(&spec), 1);
    }
}

#[test]
fn recovery_status_wins_over_older_retry_for_the_same_job() {
    let root = tempfile::tempdir().unwrap();
    let mut db = Journal::open(root.path()).unwrap();
    let now = Utc::now();
    let generation = db.configure(&[job("mill")], now).unwrap().remove(0);
    for (force, error) in [
        (false, "offline"),
        (true, "uncertain: lost acknowledgement"),
    ] {
        let request = db.request(&generation.id, force, now).unwrap();
        let attempt = db.begin_attempt(&request, now).unwrap();
        db.fail(&request, &attempt, now, None, Some(error)).unwrap();
    }
    let pending = db.pending().unwrap();
    assert_eq!(pending.len(), 2);
    assert!(
        super::activity_after_failure(super::priority_failure(&pending, "mill").unwrap())
            .starts_with("Recovery required")
    );
}

#[test]
fn repeating_bursts_never_exceed_elapsed_budget_plus_one_allowance() {
    let start = Instant::now();
    let mut now = start;
    let mut limiter = Limiter::new(8, start);
    let mut bytes = 0u64;
    for n in [250_000, 1, 65_536, 500_000, 65_536, 123_456, 1_000_000] {
        now += limiter.charge(n, now);
        bytes += n as u64;
        assert!(u128::from(bytes) <= now.duration_since(start).as_micros() + 250_000);
    }
    assert_eq!(
        now.duration_since(start).as_micros() + 250_000,
        u128::from(bytes)
    );
}

#[cfg(windows)]
#[test]
fn locked_latest_retries_without_recording_a_check_or_an_extra_copy() {
    use std::os::windows::fs::OpenOptionsExt;
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    let spec = fixture_job(root.path(), "mill");
    let start = || Manager::start(vec![spec.clone()], Default::default(), state.clone()).unwrap();
    let counts = || {
        let db = rusqlite::Connection::open(state.join("backup_state.db")).unwrap();
        db.query_row(
            "SELECT COUNT(*), SUM(created) FROM completions",
            [],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
        )
        .unwrap()
    };
    let manager = start();
    let handle = manager.handle();
    handle.request("mill", false).unwrap();
    wait_until(|| handle.latest("mill").is_some());
    let lock = fs::File::options()
        .read(true)
        .share_mode(0)
        .open(handle.latest("mill").unwrap().join("project"))
        .unwrap();
    handle.request("mill", false).unwrap();
    wait_until(|| handle.status("mill").starts_with("Retry"));
    drop(manager);
    assert_eq!(counts(), (1, 1));
    assert_eq!(publication_count(&spec), 1);
    let pending = Journal::open(&state).unwrap().pending().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].failures, 1);
    drop(lock);
    // Advance only this retry without sleeping through the backoff.
    let db = rusqlite::Connection::open(state.join("backup_state.db")).unwrap();
    assert_eq!(
        db.execute(
            "UPDATE requests SET retry_at=0 WHERE id=?1",
            [&pending[0].id]
        )
        .unwrap(),
        1
    );
    drop(db);
    let manager = start();
    wait_until(|| counts() == (2, 1));
    drop(manager);
    assert!(Journal::open(&state).unwrap().pending().unwrap().is_empty());
    assert_eq!(publication_count(&spec), 1);
}

#[test]
fn december_outage_publishes_once_on_resume_date_and_preserves_january_slot() {
    let root = tempfile::tempdir().unwrap();
    let mut spec = fixture_job(root.path(), "mill");
    spec.schedule.frequency = "monthly".into();
    spec.schedule.day_of_month = Some(26);
    spec.folder_pattern = "{source_name}_{MM}_{DD}_{YYYY}".into();
    let state = root.path().join("state");
    let mut journal = Journal::open(&state).unwrap();
    let generation = journal
        .configure(std::slice::from_ref(&spec), utc(2026, 12, 1, 12))
        .unwrap()
        .remove(0);
    assert_eq!(
        generation.next.unwrap().civil.date(),
        NaiveDate::from_ymd_opt(2026, 12, 26).unwrap()
    );
    drop(journal);
    let resumed = chrono::Local
        .with_ymd_and_hms(2026, 12, 28, 12, 0, 0)
        .unwrap()
        .to_utc();
    for _ in 0..2 {
        super::FIXED_TIME.set(Some(resumed));
        let manager =
            Manager::start(vec![spec.clone()], Default::default(), state.clone()).unwrap();
        super::FIXED_TIME.set(None);
        let handle = manager.handle();
        wait_until(|| handle.latest("mill").is_some());
        assert_eq!(
            handle.latest("mill").unwrap(),
            spec.destination_dir.join("input-mill_12_28_2026")
        );
        drop(manager);
        let mut journal = Journal::open(&state).unwrap();
        let next = journal
            .configure(std::slice::from_ref(&spec), resumed)
            .unwrap()
            .remove(0);
        assert_eq!(next.id, generation.id);
        assert_eq!(
            next.next.unwrap().civil.date(),
            NaiveDate::from_ymd_opt(2027, 1, 26).unwrap()
        );
        assert!(journal.pending().unwrap().is_empty());
        assert_eq!(publication_count(&spec), 1);
        let db = rusqlite::Connection::open(state.join("backup_state.db")).unwrap();
        let counts: (i64, i64) = db
            .query_row(
                "SELECT (SELECT COUNT(*) FROM slots), COUNT(*) FROM completions",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(counts, (1, 1));
    }
}

#[test]
fn captured_attempt_metrics_match_controller_outcomes_without_sensitive_paths() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_writer(file.reopen().unwrap())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    for (result, stopping, recovering) in [
        (
            Ok(("private-path".into(), true, String::new())),
            false,
            false,
        ),
        (
            Ok(("private-path".into(), false, String::new())),
            false,
            false,
        ),
        (Err("backup cancelled".into()), true, false),
        (Err("private-path inaccessible".into()), true, false),
        (Err("blocked: private-path".into()), false, false),
        (Err("private-path inaccessible".into()), false, true),
    ] {
        let mut attempt = super::Finished {
            work: super::Work {
                queue_depth: 3,
                request: super::Pending {
                    id: "operation".into(),
                    job_id: "mill".into(),
                    force: false,
                    slot: None,
                    retry_at: None,
                    failures: 2,
                    error: None,
                    publication_intent: recovering.then_some(1),
                },
                job: job("mill"),
                generation: "generation".into(),
                attempt: "attempt".into(),
            },
            result,
            metrics: super::snapshot::Metrics {
                read_bytes: 15,
                written_bytes: 3,
                scan_us: 21,
            },
        };
        attempt.classify_and_log(stopping, false);
    }
    let log = fs::read_to_string(file.path()).unwrap();
    let lines: Vec<_> = log.lines().collect();
    assert_eq!(lines.len(), 6);
    for (line, outcome) in lines.into_iter().zip([
        "created",
        "unchanged",
        "stopping",
        "failed",
        "blocked",
        "recovery",
    ]) {
        assert!(line.contains(&format!("outcome=\"{outcome}\"")), "{line}");
        for field in [
            "Backup attempt metrics",
            "read_bytes=15",
            "written_bytes=3",
            "scan_us=21",
            "queue_depth=3",
            "retry_count=2",
        ] {
            assert!(line.contains(field), "{line}");
        }
        assert!(!line.contains("private-path"));
    }
}
