use super::Controls;
use crate::backup::manager::{Availability, Handle, Revision};
use std::{
    cell::{Cell, RefCell},
    io,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, SyncSender, sync_channel},
    },
};

const PROBE_WORKERS: usize = 2;
const QUEUE_CAPACITY: usize = 4;

#[derive(Clone, Copy)]
pub(super) enum FolderKind {
    Location,
    Latest,
}

impl FolderKind {
    const ALL: [Self; 2] = [Self::Location, Self::Latest];

    fn current(self, handle: &Handle, job: &str) -> Option<Revision> {
        match self {
            Self::Location => handle.destination(job),
            Self::Latest => handle.snapshot(job),
        }
    }
}

pub(super) struct FolderState<T> {
    revision: Option<T>,
    availability: Option<Result<(), Availability>>,
    pending: Option<u64>,
    last_result: u64,
}

impl<T> Default for FolderState<T> {
    fn default() -> Self {
        Self {
            revision: None,
            availability: None,
            pending: None,
            last_result: 0,
        }
    }
}

impl<T: PartialEq> FolderState<T> {
    pub(super) fn set_current(&mut self, revision: Option<T>) {
        if self.revision != revision {
            *self = Self {
                revision,
                ..Self::default()
            };
        }
    }

    pub(super) fn record(
        &mut self,
        revision: &T,
        sequence: u64,
        availability: Result<(), Availability>,
    ) {
        if self.revision.as_ref() == Some(revision) {
            if self.pending == Some(sequence) {
                self.pending = None;
            }
            if sequence >= self.last_result {
                self.last_result = sequence;
                self.availability = Some(availability);
            }
        }
    }

    pub(super) fn available(&self) -> Option<&T> {
        self.availability?.ok()?;
        self.revision.as_ref()
    }

    pub(super) fn failure(&self) -> Option<Availability> {
        self.availability?.err()
    }
}

struct Check {
    job: usize,
    kind: FolderKind,
    revision: Revision,
    sequence: u64,
}

struct Checked {
    check: Check,
    availability: Result<(), Availability>,
}

pub(super) struct FolderActions {
    probes: SyncSender<Check>,
    opens: SyncSender<(Check, String)>,
    results: Receiver<Checked>,
    stopped: Arc<Mutex<bool>>,
    states: RefCell<Vec<[FolderState<Revision>; 2]>>,
    next_probe: Cell<usize>,
    sequence: Cell<u64>,
}

impl FolderActions {
    pub(super) fn start(handle: Handle, jobs: usize) -> io::Result<Self> {
        let stopped = Arc::new(Mutex::new(false));
        let (probes, work) = sync_channel::<Check>(QUEUE_CAPACITY);
        let work = Arc::new(Mutex::new(work));
        let (opens, selections) = sync_channel::<(Check, String)>(QUEUE_CAPACITY);
        let (replies, results) = sync_channel(QUEUE_CAPACITY);
        for worker in 0..PROBE_WORKERS {
            let work = work.clone();
            let replies = replies.clone();
            let stopped = stopped.clone();
            std::thread::Builder::new()
                .name(format!("backup-folder-probe-{worker}"))
                .spawn(move || {
                    loop {
                        // Release the queue lock before potentially slow filesystem operations.
                        let check = work.lock().ok().and_then(|rx| rx.recv().ok());
                        let Some(check) = check else { break };
                        if !stopped.lock().is_ok_and(|stopped| !*stopped) {
                            break;
                        }
                        let availability = check.revision.with_folder(|_| {});
                        if replies
                            .send(Checked {
                                check,
                                availability,
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                })?;
        }
        let open_stopped = stopped.clone();
        std::thread::Builder::new()
            .name("backup-folder-open".into())
            .spawn(move || {
                for (check, job) in selections {
                    if !open_stopped.lock().is_ok_and(|stopped| !*stopped) {
                        break;
                    }
                    let current = || check.kind.current(&handle, &job);
                    if current().as_ref() != Some(&check.revision) {
                        continue;
                    }
                    let availability = check.revision.with_folder(|path| {
                        open_if_current(&open_stopped, &check.revision, current, || {
                            if let Err(error) = super::super::launch_path(path) {
                                tracing::warn!(%job, %error, "Could not open backup folder");
                            }
                        });
                    });
                    if replies
                        .send(Checked {
                            check,
                            availability,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })?;

        Ok(Self {
            probes,
            opens,
            results,
            stopped,
            states: RefCell::new(
                (0..jobs)
                    .map(|_| [FolderState::default(), FolderState::default()])
                    .collect(),
            ),
            next_probe: Cell::new(0),
            sequence: Cell::new(0),
        })
    }

    pub(super) fn refresh(&self, handle: &Handle, controls: &[Controls]) {
        let mut states = self.states.borrow_mut();
        for (folders, control) in states.iter_mut().zip(controls) {
            for (state, kind) in folders.iter_mut().zip(FolderKind::ALL) {
                state.set_current(kind.current(handle, &control.job.id));
            }
        }
        while let Ok(Checked {
            check,
            availability,
        }) = self.results.try_recv()
        {
            states[check.job][check.kind as usize].record(
                &check.revision,
                check.sequence,
                availability,
            );
        }

        let count = states.len() * FolderKind::ALL.len();
        for _ in 0..count {
            let index = self.next_probe.get();
            let job = index / FolderKind::ALL.len();
            let kind = FolderKind::ALL[index % FolderKind::ALL.len()];
            // Keep one slow share from tying up both workers for a single job.
            // Prefer the least recently checked action so neither shortcut starves.
            let pair = &states[job];
            if pair.iter().any(|item| item.pending.is_some())
                || pair.iter().any(|item| {
                    item.revision.is_some() && item.last_result < pair[kind as usize].last_result
                })
            {
                self.next_probe.set((index + 1) % count);
                continue;
            }
            let state = &mut states[job][kind as usize];
            if let Some(revision) = &state.revision
                && state.pending.is_none()
            {
                let sequence = self.next_sequence();
                let task = Check {
                    job,
                    kind,
                    revision: revision.clone(),
                    sequence,
                };
                if self.probes.try_send(task).is_err() {
                    break;
                }
                state.pending = Some(sequence);
            }
            self.next_probe.set((index + 1) % count);
        }
    }

    pub(super) fn available(&self, job: usize, kind: FolderKind) -> bool {
        self.states.borrow()[job][kind as usize]
            .available()
            .is_some()
    }

    pub(super) fn status(&self, job: usize, base: &str) -> String {
        let states = self.states.borrow();
        let [location, latest] = &states[job];
        status_with_availability(base, location.failure(), latest.failure())
    }

    pub(super) fn open(&self, job: usize, kind: FolderKind, id: &str) {
        let states = self.states.borrow();
        let Some(revision) = states[job][kind as usize].available() else {
            return;
        };
        let task = Check {
            job,
            kind,
            revision: revision.clone(),
            sequence: self.next_sequence(),
        };
        if self.opens.try_send((task, id.to_owned())).is_err() {
            tracing::warn!(job = %id, "Backup folder action queue is busy");
        }
    }

    fn next_sequence(&self) -> u64 {
        let next = self.sequence.get() + 1;
        self.sequence.set(next);
        next
    }
}

impl Drop for FolderActions {
    fn drop(&mut self) {
        if let Ok(mut stopped) = self.stopped.lock() {
            *stopped = true;
        }
        // An unresponsive SMB probe may outlive the tray. It owns no manager or writer locks.
    }
}

pub(super) fn open_if_current<T: PartialEq>(
    stopped: &Mutex<bool>,
    selected: &T,
    current: impl FnOnce() -> Option<T>,
    open: impl FnOnce(),
) {
    if let Ok(stopped) = stopped.lock()
        && !*stopped
        && current().as_ref() == Some(selected)
    {
        open();
    }
}

pub(super) fn status_with_availability(
    base: &str,
    location: Option<Availability>,
    latest: Option<Availability>,
) -> String {
    let mut status = base.to_owned();
    if !base.starts_with("Recovery required") {
        for (label, availability) in [("Backup location", location), ("Latest backup", latest)] {
            let reason = match availability {
                Some(Availability::Offline) => "offline",
                Some(Availability::Denied) => "access denied",
                Some(Availability::Missing) => "missing",
                Some(Availability::Unknown) => "availability unknown",
                None => continue,
            };
            status.push_str(&format!(" | {label} {reason}"));
        }
    }
    status
}
