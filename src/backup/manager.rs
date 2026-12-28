//! Scheduled backup controller, durable request queue, and cancellable snapshot worker.

mod calendar;
mod journal;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub(super) fn pause_at(boundary: &str) {
    tests::pause_at(boundary);
}

use self::journal::{Generation, History, Journal, Pending};
pub(crate) use super::snapshot::availability::{Availability, Revision};
use super::{Job, Settings, snapshot, validate_runtime, yield_to_sync};
use chrono::{DateTime, Local, Utc};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TryRecvError, TrySendError};
use std::sync::{Arc, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

// Each test manager propagates its clock only to its own two threads.
#[cfg(test)]
thread_local! {
    static FIXED_TIME: std::cell::Cell<Option<DateTime<Utc>>> = const { std::cell::Cell::new(None) };
}

pub(super) fn wall_time() -> DateTime<Utc> {
    #[cfg(test)]
    if let Some(now) = FIXED_TIME.get() {
        return now;
    }
    Utc::now()
}

const REQUEST_CAPACITY: usize = 64;
const CONTROL_INTERVAL: Duration = Duration::from_millis(250);
const CANCEL_INTERVAL: Duration = Duration::from_millis(25);
const BANDWIDTH_BURST: Duration = Duration::from_millis(250);
type Outcome = (PathBuf, bool, String);

pub(crate) struct Manager {
    handle: Handle,
    controller: Option<JoinHandle<()>>,
}

#[derive(Clone)]
pub(crate) struct Handle {
    commands: SyncSender<Command>,
    status: Arc<RwLock<HashMap<String, Status>>>,
    cancelled: Arc<AtomicBool>,
}

struct Command {
    id: String,
    force: bool,
    reply: SyncSender<Result<(), String>>,
}

struct Status {
    destination: Revision,
    history: Option<History>,
    next: Option<DateTime<Utc>>,
    activity: String,
    parked: usize,
}

struct Work {
    queue_depth: usize,
    request: Pending,
    job: Job,
    generation: String,
    attempt: String,
}

struct Finished {
    work: Work,
    result: Result<Outcome, String>,
    metrics: snapshot::Metrics,
}

impl Finished {
    fn classify_and_log(&mut self, stopping: bool, io_cancel_requested: bool) -> bool {
        let Self {
            work,
            result,
            metrics,
        } = self;
        let interrupted = result
            .as_ref()
            .is_err_and(|error| is_interrupted(error, stopping, io_cancel_requested));
        // Classify once so the log and the journal agree. A failed
        // reconciliation cannot clear an earlier publication fence.
        if !interrupted
            && let Err(error) = result
            && !error.starts_with("uncertain:")
            && (work.request.publication_intent.is_some()
                || work
                    .request
                    .error
                    .as_deref()
                    .is_some_and(|previous| previous.starts_with("uncertain:")))
        {
            error.insert_str(0, "uncertain: ");
        }
        let outcome = match result {
            Ok((_, true, _)) => "created",
            Ok((_, false, _)) => "unchanged",
            Err(error) if error.starts_with("uncertain:") => "recovery",
            Err(error) if error.starts_with("blocked:") => "blocked",
            Err(_) if interrupted => "stopping",
            Err(_) => "failed",
        };
        tracing::info!(
            job_id = %work.request.job_id,
            operation_id = %work.request.id,
            attempt_id = %work.attempt,
            outcome,
            read_bytes = metrics.read_bytes,
            written_bytes = metrics.written_bytes,
            scan_us = metrics.scan_us,
            queue_depth = work.queue_depth,
            retry_count = work.request.failures,
            "Backup attempt metrics"
        );

        interrupted
    }
}

enum WorkerEvent {
    BindDestination {
        path: PathBuf,
        job: String,
        identity: String,
        reply: SyncSender<Result<Option<String>, String>>,
    },
    MarkPublicationIntent {
        operation: String,
        attempt: String,
        intent: u32,
        reply: SyncSender<Result<(), String>>,
    },
    Finished(Box<Finished>),
}

struct Worker {
    sender: Option<SyncSender<Work>>,
    results: Option<Receiver<WorkerEvent>>,
    cancelled: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

struct ActiveJob {
    job: Job,
    generation: Generation,
}

struct Controller {
    // Keep the workstation journal locked until the worker has quiesced.
    worker: Worker,
    jobs: HashMap<String, ActiveJob>,
    journal: Journal,
    handle: Handle,
    retry_interval_minutes: u32,
    retry_deadlines: HashMap<String, Instant>,
    last_job: String,
    running: Option<String>,
    io_cancel_requested: bool,
}

pub(super) fn deactivate_existing(state_dir: &Path) -> Result<(), String> {
    if journal::regular_file(&state_dir.join("backup_state.db"))? {
        Journal::open(state_dir)?.configure(&[], wall_time())?;
    }
    Ok(())
}

impl Manager {
    /// Opens workstation-local state, reconciles configuration, and starts the backup threads.
    pub(crate) fn start(
        jobs: Vec<Job>,
        settings: Settings,
        state_dir: PathBuf,
    ) -> Result<Self, String> {
        if settings.max_concurrent_jobs != 1 {
            return Err("Only one concurrent backup worker is supported".into());
        }
        let mut journal = Journal::open(&state_dir)?;
        let generations = journal.configure(&jobs, wall_time())?;
        let mut status = HashMap::new();
        let mut active_jobs = HashMap::new();
        for (job, generation) in jobs.into_iter().zip(generations) {
            let id = job.id.to_ascii_lowercase();
            status.insert(
                id.clone(),
                Status {
                    destination: Revision {
                        observed: Default::default(),
                        root: job.destination_dir.clone(),
                        identity: journal.bound_identity(&job.destination_dir)?,
                        generation: generation.id.clone(),
                        job: job.id.clone(),
                        state: state_dir.clone(),
                        snapshot: None,
                    },
                    history: journal.history(&generation.id)?,
                    next: generation.next.map(|slot| slot.utc),
                    activity: if job.enabled {
                        "Idle".into()
                    } else {
                        "Disabled".into()
                    },
                    parked: journal.parked(&id)?,
                },
            );
            active_jobs.insert(id, ActiveJob { job, generation });
        }
        let (commands, inbox) = mpsc::sync_channel(REQUEST_CAPACITY);
        let handle = Handle {
            commands,
            status: Arc::new(RwLock::new(status)),
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        let worker = Worker::start(
            state_dir,
            journal.owner.clone(),
            settings.bandwidth_limit_mbps,
            handle.cancelled.clone(),
        )?;
        let mut controller = Controller {
            jobs: active_jobs,
            journal,
            handle: handle.clone(),
            worker,
            retry_interval_minutes: settings.retry_interval_minutes,
            retry_deadlines: HashMap::new(),
            last_job: String::new(),
            running: None,
            io_cancel_requested: false,
        };
        #[cfg(test)]
        let clock = FIXED_TIME.get();
        let worker_handle = thread::Builder::new()
            .name("backup-controller".into())
            .spawn(move || {
                #[cfg(test)]
                FIXED_TIME.set(clock);
                if let Err(error) = controller.run(&inbox) {
                    tracing::error!(%error, "Backup controller stopped");
                    if let Ok(mut status) = controller.handle.status.write() {
                        for status in status.values_mut() {
                            status.activity = format!("Recovery required ({error})");
                        }
                    }
                }
            })
            .map_err(|error| format!("Start backup controller: {error}"))?;
        Ok(Self {
            handle,
            controller: Some(worker_handle),
        })
    }

    pub(crate) fn handle(&self) -> Handle {
        self.handle.clone()
    }
}

impl Drop for Manager {
    fn drop(&mut self) {
        self.handle.cancelled.store(true, Ordering::Release);
        if let Some(thread) = self.controller.take()
            && thread.join().is_err()
        {
            tracing::error!("Backup controller thread failed");
        }
    }
}

impl Handle {
    /// Accepts a distinct manual request only once its immutable intent is journaled.
    pub(crate) fn request(&self, id: &str, force: bool) -> Result<(), String> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err("Backup scheduler is stopping".into());
        }
        let (reply, acknowledged) = mpsc::sync_channel(1);
        let command = Command {
            id: id.to_ascii_lowercase(),
            force,
            reply,
        };
        self.commands
            .try_send(command)
            .map_err(|error| match error {
                TrySendError::Full(_) => "Backup request queue is full".to_owned(),
                TrySendError::Disconnected(_) => "Backup scheduler is stopped".to_owned(),
            })?;
        acknowledged
            .recv()
            .map_err(|_| "Backup scheduler stopped before accepting the request".to_owned())?
    }

    /// Returns a status summary using memory only, even while the worker is blocked in I/O.
    pub(crate) fn status(&self, id: &str) -> String {
        let Ok(status) = self.status.read() else {
            return "Backup status unavailable".into();
        };
        let Some(status) = status.get(&id.to_ascii_lowercase()) else {
            return "Unknown backup job".into();
        };
        let last_check = status.history.as_ref().map(|history| history.last_check);
        let last_snapshot = status
            .history
            .as_ref()
            .and_then(|history| history.last_snapshot);
        let warning = status
            .history
            .as_ref()
            .map(|history| history.warning.as_str())
            .unwrap_or_default();
        let parked = if status.parked > 0 {
            format!(
                " | {} parked request(s) from previous settings",
                status.parked
            )
        } else {
            String::new()
        };
        let warning = if warning.is_empty() {
            String::new()
        } else {
            format!(" | {warning}")
        };
        let activity = if status.activity == "Running" && self.cancelled.load(Ordering::Acquire) {
            "Waiting for backup worker to stop"
        } else {
            &status.activity
        };
        format!(
            "{activity} | Last check {} | Last snapshot {} | Next due {}{parked}{warning}",
            display_time(last_check),
            display_time(last_snapshot),
            display_time(status.next),
        )
    }

    pub(crate) fn destination(&self, id: &str) -> Option<Revision> {
        Some(
            self.status
                .read()
                .ok()?
                .get(&id.to_ascii_lowercase())?
                .destination
                .clone(),
        )
    }

    pub(crate) fn snapshot(&self, id: &str) -> Option<Revision> {
        let states = self.status.read().ok()?;
        let state = states.get(&id.to_ascii_lowercase())?;
        let history = state.history.as_ref()?;
        let (operation, intent) = history.publication.as_ref()?;
        let mut revision = state.destination.clone();
        revision.snapshot = Some((history.latest.clone(), operation.clone(), *intent));
        Some(revision)
    }

    #[cfg(test)]
    /// Returns only a snapshot path verified by a locally recorded check.
    pub(crate) fn latest(&self, id: &str) -> Option<PathBuf> {
        let status = self.status.read().ok()?;
        let history = status.get(&id.to_ascii_lowercase())?.history.as_ref()?;
        Some(history.latest.clone())
    }
}

impl Worker {
    fn start(
        state: PathBuf,
        owner: String,
        limit: u32,
        cancelled: Arc<AtomicBool>,
    ) -> Result<Self, String> {
        let (sender, work) = mpsc::sync_channel::<Work>(1);
        let (finished, results) = mpsc::sync_channel(1);
        let worker_cancelled = cancelled.clone();
        #[cfg(test)]
        let pause = tests::take_pause();
        #[cfg(test)]
        let clock = FIXED_TIME.get();
        let thread = thread::Builder::new()
            .name("backup-worker".into())
            .spawn(move || {
                #[cfg(test)]
                FIXED_TIME.set(clock);
                #[cfg(test)]
                tests::install_pause(pause);
                let mut limiter = Limiter::new(limit, Instant::now());
                while let Ok(work) = work.recv() {
                    let (result, metrics) = snapshot::measure(|| {
                        run_snapshot(
                            &work,
                            &state,
                            &owner,
                            &worker_cancelled,
                            &mut limiter,
                            &finished,
                        )
                    });
                    if finished
                        .send(WorkerEvent::Finished(Box::new(Finished {
                            work,
                            result,
                            metrics,
                        })))
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .map_err(|error| format!("Start backup worker: {error}"))?;
        Ok(Self {
            sender: Some(sender),
            results: Some(results),
            cancelled,
            thread: Some(thread),
        })
    }

    fn send(&self, work: Work) -> Result<(), String> {
        self.sender
            .as_ref()
            .ok_or_else(|| "Backup worker is stopped".to_owned())?
            .try_send(work)
            .map_err(|_| "Backup worker could not accept the journaled attempt".into())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        self.sender.take();
        self.results.take();
        if let Some(thread) = self.thread.take() {
            #[cfg(windows)]
            while !thread.is_finished() {
                cancel_synchronous_io(&thread);
                thread::sleep(CANCEL_INTERVAL);
            }
            if thread.join().is_err() {
                tracing::error!("Backup snapshot thread failed");
            }
        }
    }
}

#[cfg(windows)]
fn cancel_synchronous_io(thread: &JoinHandle<()>) -> bool {
    use std::os::windows::io::{AsRawHandle, RawHandle};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CancelSynchronousIo(thread: RawHandle) -> i32;
    }

    // SAFETY: The borrowed join handle stays alive for this call.
    unsafe { CancelSynchronousIo(thread.as_raw_handle()) != 0 }
}

impl Controller {
    fn run(&mut self, inbox: &Receiver<Command>) -> Result<(), String> {
        loop {
            let results = self
                .worker
                .results
                .as_ref()
                .ok_or_else(|| "Backup worker is stopped".to_owned())?;
            match results.try_recv() {
                Ok(WorkerEvent::Finished(finished)) => self.finish(*finished)?,
                Ok(WorkerEvent::BindDestination {
                    path,
                    job,
                    identity,
                    reply,
                }) => {
                    let result = check_cancelled(&self.handle.cancelled)
                        .and_then(|()| self.journal.bind_destination(&path, &identity))
                        .and_then(|()| self.journal.previous_publication(&job, &path));
                    if result.is_ok()
                        && let Ok(mut states) = self.handle.status.write()
                    {
                        for state in states.values_mut().filter(|s| s.destination.root == path) {
                            state.destination.identity = Some(identity.clone());
                        }
                    }
                    let _ = reply.send(result);
                }
                Ok(WorkerEvent::MarkPublicationIntent {
                    operation,
                    attempt,
                    intent,
                    reply,
                }) => {
                    let result = check_cancelled(&self.handle.cancelled).and_then(|()| {
                        self.journal
                            .mark_publication_intent(&operation, &attempt, intent)
                    });
                    let _ = reply.send(result);
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    return Err("Backup worker stopped unexpectedly".into());
                }
            }
            if !self.handle.cancelled.load(Ordering::Acquire) {
                self.reconcile()?;
            } else if self.running.is_none() {
                if let Ok(mut status) = self.handle.status.write() {
                    for state in status
                        .values_mut()
                        .filter(|state| state.activity == "Running")
                    {
                        state.activity = "Stopped".into();
                    }
                }
                return Ok(());
            } else {
                // Retry cancellation while the worker can still enter synchronous I/O.
                #[cfg(windows)]
                if let Some(thread) = &self.worker.thread {
                    self.io_cancel_requested |= cancel_synchronous_io(thread);
                }
            }
            match inbox.recv_timeout(CONTROL_INTERVAL) {
                Ok(command) => {
                    let result = self.accept(&command.id, command.force);
                    let _ = command.reply.send(result);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
        }
    }

    fn accept(&mut self, id: &str, force: bool) -> Result<(), String> {
        if self.handle.cancelled.load(Ordering::Acquire) {
            return Err("Backup scheduler is stopping".into());
        }
        let entry = self
            .jobs
            .get(id)
            .filter(|entry| entry.job.enabled)
            .ok_or_else(|| "Backup job is disabled or unknown".to_owned())?;

        #[cfg(test)]
        snapshot::crash_at("before-request");
        let operation = self
            .journal
            .request(&entry.generation.id, force, wall_time())?;
        #[cfg(test)]
        snapshot::crash_at("request");
        tracing::info!(job_id = %id, operation_id = %operation, force, "Backup request journaled");
        Ok(())
    }

    fn reconcile(&mut self) -> Result<(), String> {
        let now = wall_time();
        let monotonic_now = Instant::now();
        let mut pending = self.journal.pending()?;
        let mut changed = false;
        for (id, entry) in self.jobs.iter_mut().filter(|(_, entry)| entry.job.enabled) {
            let Some(previous) = entry.generation.next else {
                continue;
            };
            let scheduled = pending
                .iter()
                .find(|request| request.job_id == *id && request.slot.is_some());
            let next = if let Some(scheduled) = scheduled {
                scheduled.slot.unwrap_or(previous)
            } else {
                entry.generation.calendar.resolve(&Local, previous.civil)?
            };
            if next != previous {
                self.journal.set_next(&entry.generation.id, &next)?;
                entry.generation.next = Some(next);
            }
            if scheduled.is_none() && next.utc <= now {
                let operation = self
                    .journal
                    .enqueue_slot(&entry.generation.id, &next, now)?;
                tracing::info!(job_id = %id, operation_id = %operation, due = %next.utc, "Backup slot journaled");
                changed = true;
            }
        }
        if changed {
            pending = self.journal.pending()?;
        }
        self.retry_deadlines
            .retain(|id, _| pending.iter().any(|request| request.id == *id));
        for request in &pending {
            if let Some(retry_at) = request.retry_at {
                let remaining =
                    (retry_at - now)
                        .to_std()
                        .unwrap_or_default()
                        .min(Duration::from_secs(
                            u64::from(self.retry_interval_minutes)
                                .saturating_mul(60)
                                .max(300),
                        ));
                self.retry_deadlines
                    .entry(request.id.clone())
                    .or_insert_with(|| monotonic_now + remaining);
            }
        }
        let mut status = self
            .handle
            .status
            .write()
            .map_err(|_| "Backup status lock failed".to_owned())?;
        for (id, entry) in self.jobs.iter().filter(|(_, entry)| entry.job.enabled) {
            if let Some(state) = status.get_mut(id) {
                state.next = entry.generation.next.map(|slot| slot.utc);
                state.activity = if self.running.as_deref() == Some(id) {
                    "Running".into()
                } else if let Some(request) = priority_failure(&pending, id) {
                    activity_after_failure(request)
                } else if pending
                    .iter()
                    .any(|request| self.root_waiting(request, entry))
                {
                    "Waiting for destination recovery".into()
                } else if pending.iter().any(|request| request.job_id == *id) {
                    "Queued".into()
                } else {
                    "Idle".into()
                };
            }
        }
        drop(status);
        if self.running.is_some() {
            return Ok(());
        }
        let candidate = pending
            .iter()
            .enumerate()
            .filter(|(_, request)| {
                let Some(entry) = self.jobs.get(&request.job_id) else {
                    return false;
                };
                !request
                    .error
                    .as_deref()
                    .is_some_and(|error| error.starts_with("blocked:"))
                    && self
                        .retry_deadlines
                        .get(&request.id)
                        .is_none_or(|deadline| *deadline <= monotonic_now)
                    // Migrated requests can only reconcile existing data.
                    // Let each inspect its evidence even with several pending.
                    && (request.publication_intent == Some(0) || !pending
                        .iter()
                        .any(|other| request.id != other.id && self.root_waiting(other, entry)))
            })
            .min_by_key(|(index, request)| {
                (request.job_id <= self.last_job, &request.job_id, *index)
            })
            .map(|(index, _)| index);
        if let Some(index) = candidate {
            self.dispatch(pending.swap_remove(index), now, pending.len())?;
        }
        Ok(())
    }

    fn root_waiting(&self, request: &Pending, entry: &ActiveJob) -> bool {
        (request.publication_intent.is_some()
            || request
                .error
                .as_deref()
                .is_some_and(|error| error.starts_with("uncertain:")))
            && self.jobs.get(&request.job_id).is_some_and(|other| {
                let left = &other.job.destination_dir;
                let right = &entry.job.destination_dir;
                #[cfg(windows)]
                {
                    journal::destination_key(&left.to_string_lossy())
                        == journal::destination_key(&right.to_string_lossy())
                }
                #[cfg(not(windows))]
                {
                    left == right
                }
            })
    }

    fn dispatch(
        &mut self,
        request: Pending,
        now: DateTime<Utc>,
        queue_depth: usize,
    ) -> Result<(), String> {
        let entry = self
            .jobs
            .get(&request.job_id)
            .ok_or_else(|| "Backup job disappeared".to_owned())?;
        let attempt = self.journal.begin_attempt(&request.id, now)?;
        let job_id = request.job_id.clone();
        self.worker.send(Work {
            queue_depth,
            request,
            job: entry.job.clone(),
            generation: entry.generation.id.clone(),
            attempt,
        })?;
        self.last_job.clone_from(&job_id);
        if let Ok(mut status) = self.handle.status.write()
            && let Some(state) = status.get_mut(&job_id)
        {
            state.activity = "Running".into();
        }
        self.running = Some(job_id);
        Ok(())
    }

    fn finish(&mut self, mut finished: Finished) -> Result<(), String> {
        let interrupted = finished.classify_and_log(
            self.handle.cancelled.load(Ordering::Acquire),
            self.io_cancel_requested,
        );
        let Finished { work, result, .. } = finished;
        let now = wall_time();
        let job_id = &work.request.job_id;
        let operation_id = &work.request.id;
        self.running = None;
        match result {
            Ok(outcome) => {
                let entry = self
                    .jobs
                    .get_mut(job_id)
                    .ok_or_else(|| "Backup job disappeared".to_owned())?;
                let next = work
                    .request
                    .slot
                    .map(|slot| {
                        entry
                            .generation
                            .calendar
                            .next(&Local, now, Some(slot.civil))
                    })
                    .transpose()?;
                self.journal.complete(
                    operation_id,
                    &work.attempt,
                    now,
                    &outcome,
                    next.as_ref().map(|slot| (work.generation.as_str(), slot)),
                )?;
                #[cfg(test)]
                snapshot::crash_at("complete");
                tracing::info!(%job_id, %operation_id, created = outcome.1, "Backup journal recorded completion");
                if let Some(next) = next {
                    entry.generation.next = Some(next);
                }
                let history = self.journal.history(&work.generation)?;
                if let Ok(mut status) = self.handle.status.write()
                    && let Some(state) = status.get_mut(job_id)
                {
                    state.history = history;
                    state.activity = "Idle".into();
                    state.next = entry.generation.next.map(|slot| slot.utc);
                }
            }
            Err(_) if interrupted => {
                self.journal.interrupt(operation_id, &work.attempt, now)?;
            }
            Err(error) => {
                let delay = if error.starts_with("uncertain:") {
                    Some(Duration::from_secs(
                        u64::from(self.retry_interval_minutes).max(1) * 60,
                    ))
                } else if error.starts_with("blocked:") {
                    None
                } else {
                    Some(retry_delay(
                        work.request.failures.saturating_add(1),
                        self.retry_interval_minutes,
                    ))
                };
                let retry_at = delay
                    .and_then(|delay| chrono::Duration::from_std(delay).ok())
                    .and_then(|delay| now.checked_add_signed(delay));
                self.journal
                    .fail(operation_id, &work.attempt, now, retry_at, Some(&error))?;
                if let Some(delay) = delay {
                    self.retry_deadlines
                        .insert(operation_id.clone(), Instant::now() + delay);
                }
                tracing::warn!(%job_id, %operation_id, %error, ?retry_at, "Backup attempt deferred");
            }
        }
        Ok(())
    }
}

fn run_snapshot(
    work: &Work,
    state: &Path,
    owner: &str,
    cancelled: &AtomicBool,
    limiter: &mut Limiter,
    events: &SyncSender<WorkerEvent>,
) -> Result<Outcome, String> {
    check_cancelled(cancelled)?;
    validate_runtime(&work.job)?;
    let destination_id = snapshot::destination_identity(&work.job)?;
    let (reply, bound) = mpsc::sync_channel(1);
    events
        .send(WorkerEvent::BindDestination {
            path: work.job.destination_dir.clone(),
            job: work.request.job_id.clone(),
            identity: destination_id.clone(),
            reply,
        })
        .map_err(|_| "Backup controller is stopped".to_owned())?;
    let previous_publication = bound
        .recv()
        .map_err(|_| "Backup controller is stopped".to_owned())??;
    check_cancelled(cancelled)?;
    let mark_intent = |intent| {
        let (reply, marked) = mpsc::sync_channel(1);
        events
            .send(WorkerEvent::MarkPublicationIntent {
                operation: work.request.id.clone(),
                attempt: work.attempt.clone(),
                intent,
                reply,
            })
            .map_err(|_| "Backup controller is stopped".to_owned())?;
        marked
            .recv()
            .map_err(|_| "Backup controller is stopped".to_owned())?
    };
    let mut throttle = |transferred| {
        check_cancelled(cancelled)?;
        yield_to_sync();
        let now = Instant::now();
        let until = now + limiter.charge(transferred, now);
        #[cfg(test)]
        if now < until {
            pause_at("throttle");
        }
        while let Some(wait) = until
            .checked_duration_since(Instant::now())
            .filter(|wait| !wait.is_zero())
        {
            check_cancelled(cancelled)?;
            thread::sleep(wait.min(CANCEL_INTERVAL));
        }
        check_cancelled(cancelled)
    };
    snapshot::execute(
        &work.job,
        state,
        previous_publication.as_deref(),
        work.request.publication_intent,
        &mark_intent,
        owner,
        &work.request.id,
        &work.attempt,
        &work.generation,
        &destination_id,
        work.request.slot.map(|slot| slot.utc),
        work.request.force,
        cancelled,
        &mut throttle,
    )
}

// A cancellation may carry a copy/scan context. Never erase a recovery
// fence if the stop arrived during verification after a rename.
fn is_interrupted(error: &str, stopping: bool, io_cancel_requested: bool) -> bool {
    stopping
        && !error.starts_with("uncertain:")
        && !error.starts_with("blocked:")
        && (io_cancel_requested
            || error
                .rsplit(": ")
                .next()
                .is_some_and(|cause| cause.eq_ignore_ascii_case("backup cancelled")))
}

fn check_cancelled(cancelled: &AtomicBool) -> Result<(), String> {
    if cancelled.load(Ordering::Acquire) {
        Err("Backup cancelled".into())
    } else {
        Ok(())
    }
}

fn priority_failure<'a>(pending: &'a [Pending], job: &str) -> Option<&'a Pending> {
    pending
        .iter()
        .filter(|r| r.job_id == job && r.error.is_some())
        .min_by_key(|r| match r.error.as_deref().unwrap_or_default() {
            error if error.starts_with("uncertain:") => 0,
            error if error.starts_with("blocked:") => 1,
            _ => 2,
        })
}

fn activity_after_failure(request: &Pending) -> String {
    let error = request.error.as_deref().unwrap_or_default();
    if let Some(details) = error.strip_prefix("blocked: ") {
        format!("Blocked ({details})")
    } else if let Some(details) = error.strip_prefix("uncertain: ") {
        format!("Recovery required ({details})")
    } else {
        format!("Retry {} ({error})", display_time(request.retry_at))
    }
}

fn display_time(time: Option<DateTime<Utc>>) -> String {
    time.map(|time| {
        time.with_timezone(&Local)
            .format("%Y-%m-%d %H:%M %:z")
            .to_string()
    })
    .unwrap_or_else(|| "—".into())
}

fn retry_delay(failures: u32, retry_interval_minutes: u32) -> Duration {
    Duration::from_secs(match failures {
        1 => 30,
        2 => 120,
        3 => 300,
        _ => u64::from(retry_interval_minutes).max(1) * 60,
    })
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

struct Limiter {
    bytes_per_second: u64,
    base: Instant,
    debt: Duration,
}

impl Limiter {
    fn new(mbps: u32, now: Instant) -> Self {
        Self {
            bytes_per_second: u64::from(mbps) * 125_000,
            base: now,
            debt: Duration::ZERO,
        }
    }

    fn charge(&mut self, bytes: usize, now: Instant) -> Duration {
        if self.bytes_per_second == 0 {
            return Duration::ZERO;
        }
        let elapsed = now.saturating_duration_since(self.base);
        self.debt = self.debt.max(elapsed)
            + Duration::from_secs_f64(bytes as f64 / self.bytes_per_second as f64);
        self.debt.saturating_sub(elapsed + BANDWIDTH_BURST)
    }
}
