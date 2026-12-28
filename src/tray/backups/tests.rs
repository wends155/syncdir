use super::folders::{FolderState, open_if_current, status_with_availability};
use super::requests::{Feedback, Request, report};
use crate::backup::manager::Availability;
use std::cell::Cell;
use std::sync::Mutex;

#[test]
fn folder_availability_is_specific_to_the_current_revision() {
    let mut state = FolderState::default();
    state.set_current(Some("generation-1/revision-1"));
    assert_eq!(state.available(), None);
    state.record(&"generation-1/revision-1", 1, Ok(()));
    assert_eq!(state.available(), Some(&"generation-1/revision-1"));

    state.set_current(Some("generation-1/revision-2"));
    state.record(&"generation-1/revision-1", 2, Ok(()));
    assert_eq!(state.available(), None);

    for (sequence, unavailable) in [
        Availability::Offline,
        Availability::Denied,
        Availability::Missing,
        Availability::Unknown,
    ]
    .into_iter()
    .enumerate()
    {
        state.record(
            &"generation-1/revision-2",
            sequence as u64 + 3,
            Err(unavailable),
        );
        assert_eq!(state.failure(), Some(unavailable));
        assert_eq!(state.available(), None);
    }
    state.record(&"generation-1/revision-2", 7, Ok(()));
    state.record(&"generation-1/revision-2", 6, Err(Availability::Offline));
    assert_eq!(state.available(), Some(&"generation-1/revision-2"));
    assert_eq!(state.failure(), None);

    state.set_current(None);
    state.record(&"generation-1/revision-2", 8, Ok(()));
    assert_eq!(state.available(), None);
    assert_eq!(state.failure(), None);
}

#[test]
fn opening_requires_a_current_revision_and_a_live_tray_after_the_probe() {
    let stopped = Mutex::new(false);
    let current = Cell::new(Some("revision-1"));
    let launched = Cell::new(0);
    let open_after_probe = |revision| {
        open_if_current(
            &stopped,
            &revision,
            || current.get(),
            || launched.set(launched.get() + 1),
        );
    };

    open_after_probe("revision-1");
    current.set(Some("revision-2"));
    open_after_probe("revision-1");
    current.set(None);
    open_after_probe("revision-2");
    current.set(Some("revision-2"));
    *stopped.lock().unwrap() = true;
    open_after_probe("revision-2");
    assert_eq!(launched.get(), 1);
}

#[test]
fn status_preserves_history_and_recovery_priority() {
    let base = "Idle | Last check 2026-12-28 | Last snapshot 2026-12-26 | Next due 2027-01-26";
    assert_eq!(
        status_with_availability(
            base,
            Some(Availability::Offline),
            Some(Availability::Missing)
        ),
        format!("{base} | Backup location offline | Latest backup missing")
    );
    assert_eq!(
        status_with_availability(
            base,
            Some(Availability::Denied),
            Some(Availability::Unknown)
        ),
        format!("{base} | Backup location access denied | Latest backup availability unknown")
    );
    let recovery = "Recovery required | Last check 2026-12-28 | Last snapshot 2026-12-26";
    assert_eq!(
        status_with_availability(recovery, Some(Availability::Offline), None),
        recovery
    );
}

#[test]
fn back_up_all_reports_each_rejection_and_keeps_later_jobs_and_force() {
    let feedback = Feedback::default();
    let mut submitted = Vec::new();
    Request {
        sequence: 1,
        jobs: vec!["first".into(), "overflow".into(), "last".into()],
        force: false,
    }
    .submit(&feedback, |id, force| {
        submitted.push((id.to_owned(), force));
        if id == "overflow" {
            Err("job queue full".into())
        } else {
            Ok(())
        }
    });
    Request {
        sequence: 2,
        jobs: vec!["last".into()],
        force: true,
    }
    .submit(&feedback, |id, force| {
        submitted.push((id.to_owned(), force));
        Ok(())
    });
    assert_eq!(
        submitted,
        [
            ("first".into(), false),
            ("overflow".into(), false),
            ("last".into(), false),
            ("last".into(), true),
        ]
    );
    assert_eq!(feedback.rejection("first"), None);
    assert_eq!(
        feedback.rejection("overflow").as_deref(),
        Some("job queue full")
    );
    assert_eq!(feedback.rejection("last"), None);
}

#[test]
fn an_older_acknowledgment_does_not_hide_a_newer_queue_rejection() {
    let feedback = Feedback::default();
    let full = "backup action queue is full".to_owned();
    report(&feedback, "shared", 2, Err(full.clone()));
    report(&feedback, "shared", 1, Ok(()));
    assert_eq!(feedback.rejection("shared"), Some(full));
    report(&feedback, "shared", 3, Ok(()));
    assert_eq!(feedback.rejection("shared"), None);
}
