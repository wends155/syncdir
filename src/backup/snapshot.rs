//! Strict inventory and idempotent, destination-side snapshot publication.

pub(super) mod availability;
mod manifest;
pub(in crate::backup) mod paths;
#[cfg(all(test, windows))]
mod smb;
#[cfg(test)]
mod test_hooks;
#[cfg(test)]
mod tests;

#[cfg(test)]
std::thread_local! {
    static STOP_AFTER_RENAME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static OMIT_DIRECTORY_ENTRY: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

use super::Job;
use chrono::{DateTime, Local, Utc};
use manifest::{Manifest, check_cancel};
use paths::{Directory, Identity};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use uuid::Uuid;

const VERSION: u16 = 1;

#[derive(Default, Clone, Copy)]
pub(super) struct Metrics {
    pub(super) read_bytes: u64,
    pub(super) written_bytes: u64,
    pub(super) scan_us: u64,
}

// Each backup worker runs one synchronous attempt at a time. Keep counters
// thread-local so concurrent workers and test fixtures never share totals.
thread_local! {
    static METRICS: std::cell::Cell<Metrics> = std::cell::Cell::default();
}

fn update_metrics(update: impl FnOnce(&mut Metrics)) {
    let mut metrics = METRICS.get();
    update(&mut metrics);
    METRICS.set(metrics);
}

pub(super) fn measure<T>(run: impl FnOnce() -> T) -> (T, Metrics) {
    METRICS.take();
    let result = run();
    (result, METRICS.take())
}

struct Spec<'a> {
    job_id: &'a str,
    job_name: &'a str,
    source: &'a Path,
    destination: &'a Path,
    pattern: &'a str,
    skip_unchanged: bool,
    generation: &'a str,
    due: Option<DateTime<Utc>>,
    state: Option<PathBuf>,
}

impl<'a> Spec<'a> {
    fn from_job(job: &'a Job, generation: &'a str, due: Option<DateTime<Utc>>) -> Self {
        Self {
            job_id: &job.id,
            job_name: &job.name,
            source: &job.source_dir,
            destination: &job.destination_dir,
            pattern: &job.folder_pattern,
            skip_unchanged: job.skip_unchanged,
            generation,
            due,
            state: None,
        }
    }
}

pub(super) fn validate_pattern(job: &Job) -> Result<(), String> {
    paths::expand(&Spec::from_job(job, "", None), &Local::now()).map(drop)
}

pub(super) fn destination_identity(job: &Job) -> Result<String, String> {
    let pins = paths::ancestors(&job.destination_dir)
        .map_err(|error| context("open backup destination", error))?;
    let destination = pins.last().ok_or("blocked: missing destination identity")?;
    serde_json::to_string(&destination.identity)
        .map_err(|error| format!("encode destination identity: {error}"))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn execute(
    job: &Job,
    state: &Path,
    previous_publication: Option<&str>,
    journaled_intent: Option<u32>,
    mark_intent: &dyn Fn(u32) -> Result<(), String>,
    owner: &str,
    operation: &str,
    attempt: &str,
    generation: &str,
    destination_id: &str,
    due: Option<DateTime<Utc>>,
    force: bool,
    cancel: &AtomicBool,
    throttle: &mut dyn FnMut(usize) -> Result<(), String>,
) -> Result<(PathBuf, bool, String), String> {
    super::validate_runtime(job)?;
    let mut spec = Spec::from_job(job, generation, due);
    spec.state = Some(state.to_path_buf());
    run(
        &spec,
        Request {
            owner,
            operation,
            attempt,
            destination_id: Some(destination_id),
            previous_publication,
            journaled_intent,
            mark_intent,
            force,
        },
        cancel,
        throttle,
        || super::validate_runtime(job),
    )
}

#[cfg(test)]
fn execute_snapshot(
    spec: &Spec<'_>,
    owner: &str,
    operation: &str,
    force: bool,
    cancel: &AtomicBool,
    throttle: &mut dyn FnMut(usize) -> Result<(), String>,
) -> Result<(PathBuf, bool, String), String> {
    let attempt = Uuid::new_v4().to_string();
    run(
        spec,
        Request {
            owner,
            operation,
            attempt: &attempt,
            destination_id: None,
            previous_publication: None,
            journaled_intent: None,
            mark_intent: &|_| Ok(()),
            force,
        },
        cancel,
        throttle,
        || Ok(()),
    )
}

struct Request<'a> {
    owner: &'a str,
    operation: &'a str,
    attempt: &'a str,
    destination_id: Option<&'a str>,
    previous_publication: Option<&'a str>,
    journaled_intent: Option<u32>,
    mark_intent: &'a dyn Fn(u32) -> Result<(), String>,
    force: bool,
}

#[derive(Serialize, Deserialize)]
struct Protocol {
    version: u16,
    destination: Identity,
}

#[derive(Serialize, Deserialize)]
struct Owner {
    version: u16,
    owner: String,
    job_id: String,
    destination: Identity,
}

#[derive(Serialize, Deserialize)]
struct Group {
    version: u16,
    path: String,
    identity: Identity,
}

#[derive(Serialize, Deserialize)]
struct Record {
    version: u16,
    status: String,
    owner: String,
    job_id: String,
    operation_id: String,
    attempt_id: String,
    intent: u32,
    ordinal: u64,
    generation: String,
    source_id: Identity,
    destination_id: Identity,
    directory_id: Identity,
    source_name: String,
    final_path: String,
    started: String,
    due: Option<String>,
    completed: Option<String>,
    manifest_digest: String,
    manifest: Manifest,
    warning: String,
}

/// Local evidence of the last folder we authorized this operation to rename.
/// It stays independent of the destination so missing share records cannot be
/// mistaken for an untouched operation after an uncertain rename.
#[derive(Deserialize, Eq, PartialEq, Serialize)]
struct LocalIntent {
    version: u16,
    owner: String,
    job_id: String,
    operation_id: String,
    attempt_id: String,
    generation: String,
    intent: u32,
    ordinal: u64,
    destination_id: Identity,
    directory_id: Identity,
    final_path: String,
    manifest_digest: String,
}

impl From<&Record> for LocalIntent {
    fn from(record: &Record) -> Self {
        Self {
            version: record.version,
            owner: record.owner.clone(),
            job_id: record.job_id.clone(),
            operation_id: record.operation_id.clone(),
            attempt_id: record.attempt_id.clone(),
            generation: record.generation.clone(),
            intent: record.intent,
            ordinal: record.ordinal,
            destination_id: record.destination_id.clone(),
            directory_id: record.directory_id.clone(),
            final_path: record.final_path.clone(),
            manifest_digest: record.manifest_digest.clone(),
        }
    }
}

struct LocalIntents {
    root: PathBuf,
    job: PathBuf,
    operation: PathBuf,
    latest: Option<LocalIntent>,
    _state_pins: Vec<Directory>,
}

impl LocalIntents {
    fn open(
        spec: &Spec<'_>,
        request: &Request<'_>,
        destination_id: &Identity,
    ) -> Result<Self, String> {
        let state = spec
            .state
            .as_ref()
            .ok_or("blocked: backup has no local journal")?;
        let state_pins =
            paths::ancestors(state).map_err(|error| context("open local backup journal", error))?;
        let root = state.join("backup-intents");
        let job = root.join(spec.job_id);
        let operation = job.join(request.operation);
        let latest = if optional_metadata(&operation)?.is_some() {
            let _pins = paths::ancestors(&operation)
                .map_err(|error| context("open local backup intent directory", error))?;
            let mut records = read_dir_paths(&operation)?;
            records.sort_unstable();
            records
                .into_iter()
                .rev()
                .find(|path| {
                    path.extension().and_then(|extension| extension.to_str()) != Some("tmp")
                })
                .map(|path| -> Result<LocalIntent, String> {
                    let number = json_stem(&path)?
                        .parse::<u32>()
                        .map_err(|_| "blocked: invalid local publication intent number")?;
                    let intent: LocalIntent = read_record(&path)?;
                    if intent.version != VERSION
                        || intent.intent == 0
                        || intent.intent != number
                        || intent.ordinal == 0
                        || intent.job_id != spec.job_id
                        || intent.operation_id != request.operation
                        || intent.owner != request.owner
                        || intent.generation != spec.generation
                        || &intent.destination_id != destination_id
                    {
                        return Err("blocked: inconsistent local publication intent".into());
                    }
                    paths::published_relative(&intent.final_path)?;
                    Ok(intent)
                })
                .transpose()?
        } else {
            None
        };
        Ok(Self {
            root,
            job,
            operation,
            latest,
            _state_pins: state_pins,
        })
    }

    fn verify_destination(&self, destination: &Path) -> Result<(), String> {
        let Some(local) = &self.latest else {
            return Ok(());
        };
        let destination_receipt = destination
            .join(paths::METADATA)
            .join("pending")
            .join(&local.job_id)
            .join(&local.operation_id)
            .join(intent_file(local.intent));
        let remote: Record = optional_record(&destination_receipt)
            .map_err(|error| format!("uncertain: cannot verify destination intent: {error}"))?
            .ok_or("uncertain: destination intent is missing for the local backup operation")?;
        if remote.status != "pending" || *local != LocalIntent::from(&remote) {
            return Err(
                "uncertain: destination intent conflicts with the local backup operation".into(),
            );
        }
        if manifest_digest(&remote.manifest)? != local.manifest_digest {
            return Err(
                "uncertain: destination intent manifest differs from its local digest".into(),
            );
        }
        Ok(())
    }

    fn matches(&self, record: &Record) -> bool {
        self.latest.as_ref() == Some(&LocalIntent::from(record))
    }

    fn persist(&self, record: &Record) -> Result<(), String> {
        let mut pins = Vec::new();
        for path in [&self.root, &self.job, &self.operation] {
            pins.push(
                paths::create_or_open_directory(path)
                    .map_err(|error| context("create local backup intent directory", error))?,
            );
        }
        write_record(
            &self.operation.join(intent_file(record.intent)),
            &LocalIntent::from(record),
        )
        .map_err(|error| context("persist local publication intent", io::Error::other(error)))
    }
}

fn intent_file(intent: u32) -> String {
    format!("{intent:010}.json")
}

struct Store<'a> {
    destination: &'a Path,
    destination_id: Identity,
    root: PathBuf,
    staging: PathBuf,
    pending: PathBuf,
    manifests: PathBuf,
    groups: PathBuf,
    lock: File,
    destination_pins: Vec<Directory>,
    metadata_pin: Directory,
    _metadata_pins: Vec<Directory>,
}

impl<'a> Store<'a> {
    fn open(destination: &'a Path, expected: Option<&[Directory]>) -> Result<Self, String> {
        let destination_pins =
            paths::ancestors(destination).map_err(|e| context("open backup destination", e))?;
        if expected.is_some_and(|expected| {
            !destination_pins
                .iter()
                .map(|pin| &pin.identity)
                .eq(expected.iter().map(|pin| &pin.identity))
        }) {
            return Err("blocked: destination was remapped during startup".into());
        }
        let destination_id = destination_pins
            .last()
            .ok_or("blocked: missing destination identity")?
            .identity
            .clone();
        let root = destination.join(paths::METADATA);
        let metadata_pin = paths::create_or_open_directory(&root)
            .map_err(|e| context("open destination metadata", e))?;
        let protocol = root.join("protocol.json");
        if optional_metadata(&protocol)?.is_none() && !uninitialized(&root)? {
            return Err(
                "blocked: existing destination metadata is not owned by the backup protocol".into(),
            );
        }

        let lock = lock_destination(&root)?;
        if let Some(protocol) = optional_record::<Protocol>(&protocol)? {
            if protocol.version != VERSION || protocol.destination != destination_id {
                return Err(
                    "blocked: destination identity or backup protocol version changed".into(),
                );
            }
        } else {
            if !uninitialized(&root)? {
                return Err("blocked: destination metadata has no valid protocol record".into());
            }
            write_record(
                &protocol,
                &Protocol {
                    version: VERSION,
                    destination: destination_id.clone(),
                },
            )?;
        }

        let staging = root.join("staging");
        let pending = root.join("pending");
        let manifests = root.join("manifests");
        let groups = root.join("groups");
        let mut metadata_pins = Vec::new();
        for entry in [&staging, &pending, &manifests, &groups] {
            metadata_pins.push(
                paths::create_or_open_directory(entry)
                    .map_err(|e| context("open destination metadata", e))?,
            );
        }
        Ok(Self {
            destination,
            destination_id,
            root,
            staging,
            pending,
            manifests,
            groups,
            lock,
            destination_pins,
            metadata_pin,
            _metadata_pins: metadata_pins,
        })
    }

    fn claim(&self, job: &str, owner: &str) -> Result<(), String> {
        let jobs = self.root.join("jobs");
        let _jobs = paths::create_or_open_directory(&jobs)
            .map_err(|e| context("open ownership records", e))?;
        let path = jobs.join(format!("{job}.json"));
        if let Some(record) = optional_record::<Owner>(&path)? {
            if record.version != VERSION
                || record.owner != owner
                || record.job_id != job
                || record.destination != self.destination_id
            {
                return Err(format!(
                    "blocked: backup job {job:?} has a different owner or destination identity"
                ));
            }
        } else {
            for existing in [self.pending.join(job), self.manifests.join(job)] {
                if optional_metadata(&existing)?.is_some() {
                    return Err(format!(
                        "blocked: backup job {job:?} has records but no owner"
                    ));
                }
            }
            write_record(
                &path,
                &Owner {
                    version: VERSION,
                    owner: owner.to_owned(),
                    job_id: job.to_owned(),
                    destination: self.destination_id.clone(),
                },
            )?;
        }
        Ok(())
    }

    fn validate_destination(&self) -> Result<(), String> {
        let current = paths::ancestors(&self.root)
            .map_err(|error| format!("uncertain: cannot reopen destination metadata: {error}"))?;
        if !current.iter().map(|pin| &pin.identity).eq(self
            .destination_pins
            .iter()
            .chain([&self.metadata_pin])
            .map(|pin| &pin.identity))
        {
            return Err("uncertain: backup destination identity changed".into());
        }
        Ok(())
    }

    fn validate_publication_parent(
        &self,
        parent: &Path,
        groups: &[Directory],
    ) -> Result<(), String> {
        let current = paths::ancestors(parent).map_err(|error| {
            format!("uncertain: cannot reopen snapshot publication parent: {error}")
        })?;
        if !current.iter().map(|pin| &pin.identity).eq(self
            .destination_pins
            .iter()
            .chain(groups)
            .map(|pin| &pin.identity))
        {
            return Err("uncertain: snapshot publication parent identity changed".into());
        }
        Ok(())
    }

    fn validate_lock(&self) -> Result<(), String> {
        #[cfg(test)]
        test_hooks::check(test_hooks::Event::LockValidation)
            .map_err(|error| format!("uncertain: cannot validate destination lock: {error}"))?;
        self.lock
            .sync_all()
            .map_err(|error| format!("uncertain: cannot validate destination lock: {error}"))?;
        self.validate_destination()
    }

    fn manifest_path(&self, job: &str, operation: &str) -> PathBuf {
        self.manifests.join(job).join(format!("{operation}.json"))
    }

    fn validate_record(
        &self,
        record: &Record,
        job: &str,
        operation: &str,
        status: &str,
    ) -> Result<(), String> {
        if record.version != VERSION
            || record.status != status
            || record.job_id != job
            || record.operation_id != operation
            || record.destination_id != self.destination_id
            || !paths::component(&record.attempt_id)
            || record.intent == 0
            || record.ordinal == 0
            || (record.completed.is_some() != (status == "committed"))
        {
            return Err("blocked: inconsistent destination record".into());
        }
        paths::published_relative(&record.final_path)?;
        record
            .manifest
            .validate()
            .map_err(|e| format!("blocked: {e}"))?;
        if record.manifest_digest != manifest_digest(&record.manifest)? {
            return Err("blocked: destination manifest digest does not match".into());
        }
        Ok(())
    }

    fn opened_target(&self, record: &Record) -> Result<Option<Directory>, String> {
        let final_path = self
            .destination
            .join(paths::published_relative(&record.final_path)?);
        if optional_metadata(&final_path)?.is_none() {
            return Ok(None);
        }
        let parent = final_path
            .parent()
            .ok_or("blocked: final folder has no parent")?;
        let _pins =
            paths::ancestors(parent).map_err(|e| context("check final folder ancestors", e))?;
        paths::directory(&final_path)
            .map(Some)
            .map_err(|e| context("open final folder", e))
    }

    fn catalog(&self) -> Result<Vec<Record>, String> {
        let mut entries = Vec::new();
        for job_dir in read_dir_paths(&self.manifests)? {
            let mut ordinals = std::collections::HashSet::new();
            let job = component_name(&job_dir)?;
            let _pin = paths::directory(&job_dir)
                .map_err(|e| context("open job manifest directory", e))?;
            for record_path in read_dir_paths(&job_dir)? {
                if record_path.extension().and_then(|value| value.to_str()) == Some("tmp") {
                    continue;
                }
                let op = json_stem(&record_path)?;
                let record: Record = read_record(&record_path)?;
                self.validate_record(&record, job, op, "committed")?;
                if !ordinals.insert(record.ordinal) {
                    return Err("blocked: duplicate snapshot publication ordinal".into());
                }
                entries.push(record);
            }
        }
        Ok(entries)
    }

    fn staging_path(&self, record: &Record) -> PathBuf {
        self.staging
            .join(&record.operation_id)
            .join(&record.attempt_id)
    }

    fn group_pins(&self, target: &str, catalog: &[Record]) -> Result<Vec<Directory>, String> {
        let mut pins = Vec::new();
        let mut prefix = String::new();
        for part in target
            .split('/')
            .rev()
            .skip(1)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
        {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            if catalog
                .iter()
                .any(|record| record.final_path.to_uppercase() == prefix.to_uppercase())
            {
                return Err("blocked: a snapshot folder cannot contain another snapshot".into());
            }
            let target = self.destination.join(paths::published_relative(&prefix)?);
            let key = blake3::hash(prefix.to_uppercase().as_bytes()).to_hex();
            let record_path = self.groups.join(format!("{key}.json"));
            if let Some(group) = optional_record::<Group>(&record_path)? {
                let pin = paths::directory(&target)
                    .map_err(|e| context("open snapshot grouping directory", e))?;
                if group.version != VERSION
                    || group.path.to_uppercase() != prefix.to_uppercase()
                    || group.identity != pin.identity
                {
                    return Err("blocked: snapshot grouping directory identity changed".into());
                }
                pins.push(pin);
            } else {
                fs::create_dir(&target).map_err(|error| {
                    if error.kind() == io::ErrorKind::AlreadyExists {
                        "blocked: snapshot grouping path is an existing unowned tree".to_owned()
                    } else {
                        context("create snapshot grouping directory", error)
                    }
                })?;
                let pin = paths::directory(&target)
                    .map_err(|e| context("open new snapshot grouping directory", e))?;
                write_record(
                    &record_path,
                    &Group {
                        version: VERSION,
                        path: prefix.clone(),
                        identity: pin.identity.clone(),
                    },
                )?;
                pins.push(pin);
            }
        }
        Ok(pins)
    }
}

fn context(stage: &str, error: io::Error) -> String {
    format!("{stage}: {error}")
}

fn component_name(path: &Path) -> Result<&str, String> {
    path.file_name()
        .and_then(|name| name.to_str())
        .filter(|name| paths::component(name))
        .ok_or_else(|| "blocked: unrecognized destination metadata path".to_owned())
}

fn json_stem(path: &Path) -> Result<&str, String> {
    if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
        return Err("blocked: unrecognized destination metadata file".into());
    }
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| paths::component(stem))
        .ok_or_else(|| "blocked: unsafe destination metadata name".to_owned())
}

fn optional_metadata(path: &Path) -> Result<Option<fs::Metadata>, String> {
    match paths::metadata(path) {
        Ok(data) => Ok(Some(data)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(context("inspect backup path", error)),
    }
}

fn read_dir_paths(path: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = fs::read_dir(path)
        .map_err(|e| context("enumerate destination metadata", e))?
        .map(|entry| {
            entry
                .map(|entry| entry.path())
                .map_err(|e| context("read destination metadata entry", e))
        });
    #[cfg(test)]
    let entries = entries.filter(|entry| {
        !entry.as_ref().is_ok_and(|path| {
            OMIT_DIRECTORY_ENTRY.with(|omit| omit.borrow().as_ref() == Some(path))
        })
    });
    entries.collect()
}

fn uninitialized(path: &Path) -> Result<bool, String> {
    Ok(read_dir_paths(path)?
        .iter()
        .all(|name| name.file_name().is_some_and(|name| name == "root.lock")))
}

fn lock_destination(root: &Path) -> Result<File, String> {
    let path = root.join("root.lock");
    optional_metadata(&path)?;
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0).custom_flags(0x0020_0000);
    }
    let file = options
        .open(&path)
        .map_err(|e| context("acquire destination lock", e))?;
    let data = file
        .metadata()
        .map_err(|e| context("validate destination lock", e))?;
    if !data.is_file() || crate::sync::path_safety::is_reparse_or_symlink_meta(&data) {
        return Err("blocked: destination lock is not a regular file".into());
    }
    file.try_lock()
        .map_err(|e| format!("acquire destination lock: {e}"))?;
    Ok(file)
}

fn optional_record<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    if optional_metadata(path)?.is_some() {
        read_record(path).map(Some)
    } else {
        Ok(None)
    }
}

fn read_record<T: DeserializeOwned>(path: &Path) -> Result<T, String> {
    let parent = path
        .parent()
        .ok_or("blocked: metadata record has no parent")?;
    let _pins = paths::ancestors(parent).map_err(|e| context("open metadata ancestors", e))?;
    let file = paths::read_file(path).map_err(|e| context("open destination record", e))?;
    serde_json::from_reader(io::BufReader::new(file))
        .map_err(|e| format!("blocked: invalid destination metadata: {e}"))
}

fn write_record<T: Serialize>(path: &Path, record: &T) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or("blocked: metadata record has no parent")?;
    let _pins = paths::ancestors(parent).map_err(|e| context("open metadata ancestors", e))?;
    let temporary = parent.join(format!("{}.tmp", Uuid::new_v4()));
    let mut output = io::BufWriter::new(
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|e| context("create temporary destination record", e))?,
    );
    serde_json::to_writer(&mut output, record)
        .map_err(|e| format!("write destination metadata: {e}"))?;
    #[cfg(test)]
    test_hooks::check(test_hooks::Event::MetadataFlush(path))
        .map_err(|e| context("flush destination record", e))?;
    output
        .flush()
        .map_err(|e| context("flush destination record", e))?;
    #[cfg(test)]
    test_hooks::check(test_hooks::Event::MetadataPersist(path))
        .map_err(|e| context("persist destination record", e))?;
    output
        .get_ref()
        .sync_all()
        .map_err(|e| context("persist destination record", e))?;
    drop(output);
    paths::rename_exclusive(&temporary, path).map_err(|e| context("publish destination record", e))
}

fn manifest_digest(manifest: &Manifest) -> Result<String, String> {
    let mut hash = blake3::Hasher::new();
    serde_json::to_writer(&mut hash, manifest)
        .map_err(|e| format!("encode backup manifest: {e}"))?;
    Ok(hash.finalize().to_hex().to_string())
}

fn inspect_stage(store: &Store<'_>, record: &Record) -> Result<Option<Directory>, String> {
    let path = store.staging_path(record);
    if optional_metadata(&path)?.is_none() {
        return Ok(None);
    }
    let parent = path.parent().ok_or("blocked: staging path has no parent")?;
    let _pins = paths::ancestors(parent).map_err(|e| context("validate staging ancestors", e))?;
    let stage = paths::directory(&path).map_err(|e| context("open staged snapshot", e))?;
    if stage.identity != record.directory_id {
        return Err("uncertain: staged directory identity changed".into());
    }
    Ok(Some(stage))
}

fn commit_final(
    store: &Store<'_>,
    mut record: Record,
    cancel: &AtomicBool,
    throttle: &mut dyn FnMut(usize) -> Result<(), String>,
) -> Result<(PathBuf, bool, String), String> {
    let final_path = store
        .destination
        .join(paths::published_relative(&record.final_path)?);
    let pins = paths::ancestors(&final_path)
        .map_err(|error| format!("uncertain: open published snapshot: {error}"))?;
    if pins.last().map(|pin| &pin.identity) != Some(&record.directory_id) {
        return Err("uncertain: published folder has an unexpected identity".into());
    }
    let actual = Manifest::scan(&final_path, cancel, throttle)
        .map_err(|error| format!("uncertain: cannot verify published folder: {error}"))?;
    if !actual.matches(&record.manifest) {
        return Err("uncertain: published folder no longer matches the prepared inventory".into());
    }
    store.validate_lock()?;
    record.status = "committed".to_owned();
    #[cfg(test)]
    crash_at("verified");
    record.completed =
        Some(super::manager::wall_time().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true));
    write_record(
        &store.manifest_path(&record.job_id, &record.operation_id),
        &record,
    )
    .map_err(|error| format!("uncertain: cannot commit destination metadata: {error}"))?;
    #[cfg(test)]
    crash_at("committed");
    store.validate_lock()?;
    tracing::info!(
        job_id = %record.job_id,
        operation_id = %record.operation_id,
        "Backup snapshot verified and committed"
    );
    Ok((final_path, true, record.warning))
}

fn recover(
    store: &Store<'_>,
    spec: &Spec<'_>,
    request: &Request<'_>,
    local: &LocalIntents,
    catalog: &[Record],
    cancel: &AtomicBool,
    throttle: &mut dyn FnMut(usize) -> Result<(), String>,
) -> Result<Option<(PathBuf, bool, String)>, String> {
    if let Some(record) = catalog
        .iter()
        .find(|entry| entry.job_id == spec.job_id && entry.operation_id == request.operation)
    {
        if !local.matches(record) {
            return Err(
                "uncertain: committed snapshot does not match the local publication intent".into(),
            );
        }
        if record.owner != request.owner || record.generation != spec.generation {
            return Err(
                "blocked: committed operation has a different owner or configuration generation"
                    .into(),
            );
        }
        let final_path = store
            .destination
            .join(paths::published_relative(&record.final_path)?);
        let pins = paths::ancestors(&final_path).map_err(|error| {
            format!("uncertain: committed snapshot cannot be reopened: {error}")
        })?;
        if pins.last().map(|pin| &pin.identity) != Some(&record.directory_id) {
            return Err("uncertain: committed snapshot identity changed".into());
        }
        if !Manifest::scan(&final_path, cancel, throttle)
            .map_err(|error| format!("uncertain: cannot verify committed snapshot: {error}"))?
            .matches(&record.manifest)
        {
            return Err("uncertain: committed operation no longer verifies".into());
        }
        store.validate_lock()?;
        return Ok(Some((final_path, true, record.warning.clone())));
    }

    let mut local_intent_still_staged = false;
    for job_dir in read_dir_paths(&store.pending)? {
        let job = component_name(&job_dir)?;
        let _job_pin =
            paths::directory(&job_dir).map_err(|e| context("open pending job directory", e))?;
        for op_dir in read_dir_paths(&job_dir)? {
            let operation = component_name(&op_dir)?;
            if catalog
                .iter()
                .any(|record| record.job_id == job && record.operation_id == operation)
            {
                continue;
            }
            let _op_pin = paths::directory(&op_dir)
                .map_err(|e| context("open pending operation directory", e))?;
            let mut intents = read_dir_paths(&op_dir)?;
            intents.sort_unstable();
            for path in intents.into_iter().rev() {
                if path.extension().and_then(|value| value.to_str()) == Some("tmp") {
                    continue;
                }
                let intent = json_stem(&path)?
                    .parse::<u32>()
                    .map_err(|_| "blocked: invalid pending intent number")?;
                let record: Record = read_record(&path)?;
                store.validate_record(&record, job, operation, "pending")?;
                if record.intent != intent {
                    return Err("blocked: pending intent number does not match its record".into());
                }

                // Only the latest intent for an operation can have renamed the
                // staging folder. Older intents described confirmed collisions.
                let stage = inspect_stage(store, &record)?;
                let final_owner = store.opened_target(&record)?;
                let final_matches =
                    final_owner.as_ref().map(|pin| &pin.identity) == Some(&record.directory_id);
                if stage.is_some() && !final_matches {
                    // A retry can persist a new remote intent and fail before
                    // persisting its local counterpart. Check the earlier
                    // receipt too, but only after proving this attempt stayed
                    // staged. Missing evidence still fences publication.
                    if job == spec.job_id
                        && operation == request.operation
                        && local
                            .latest
                            .as_ref()
                            .is_some_and(|prior| intent > prior.intent)
                    {
                        continue;
                    }
                    local_intent_still_staged |= local.matches(&record);
                    break;
                }
                if job != spec.job_id || operation != request.operation {
                    return Err(
                        "waiting: another backup operation must reconcile its destination".into(),
                    );
                }
                if stage.is_none() && final_matches {
                    if record.owner != request.owner || record.generation != spec.generation {
                        return Err(
                            "uncertain: published directory is owned by another job generation"
                                .into(),
                        );
                    }
                    if !local.matches(&record) {
                        return Err("uncertain: published folder does not match the local publication intent".into());
                    }
                    drop(final_owner);
                    return commit_final(store, record, cancel, throttle).map(Some);
                }
                return Err(
                    "uncertain: cannot prove the outcome of a previous backup publication".into(),
                );
            }
        }
    }
    if local.latest.is_some() && !local_intent_still_staged {
        return Err(
            "uncertain: destination listing did not confirm the local intent is still staged"
                .into(),
        );
    }
    Ok(None)
}

fn source_manifest(
    source: &Path,
    cancel: &AtomicBool,
    throttle: &mut dyn FnMut(usize) -> Result<(), String>,
) -> Result<Manifest, String> {
    let manifest = Manifest::scan(source, cancel, throttle)
        .map_err(|error| context("inventory source", error))?;
    if manifest.files == 0 {
        return Err("backup source has no regular files".into());
    }
    Ok(manifest)
}

fn latest_health(
    store: &Store<'_>,
    record: &Record,
    cancel: &AtomicBool,
    throttle: &mut dyn FnMut(usize) -> Result<(), String>,
) -> Result<bool, String> {
    let final_path = store
        .destination
        .join(paths::published_relative(&record.final_path)?);
    let pins = match paths::ancestors(&final_path) {
        Ok(pins) => pins,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory | io::ErrorKind::InvalidData
            ) =>
        {
            return Ok(false);
        }
        Err(error) => return Err(context("check latest snapshot path", error)),
    };
    if pins.last().map(|pin| &pin.identity) != Some(&record.directory_id) {
        return Ok(false);
    }
    match Manifest::scan(&final_path, cancel, throttle) {
        Ok(actual) => Ok(actual.matches(&record.manifest)),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::InvalidData
            ) =>
        {
            Ok(false)
        }
        Err(error) => Err(context("verify latest snapshot", error)),
    }
}

fn suffix(base: &str, revision: u32) -> Result<String, String> {
    let name = if revision == 1 {
        base.to_owned()
    } else {
        format!("{base}_{revision:02}")
    };
    paths::published_relative(&name)?;
    Ok(name)
}

fn available(store: &Store<'_>, name: &str, catalog: &[Record]) -> Result<bool, String> {
    let key = name.to_uppercase();
    if catalog.iter().any(|record| {
        let path = record.final_path.to_uppercase();
        path == key
            || path
                .strip_prefix(&key)
                .is_some_and(|tail| tail.starts_with('/'))
    }) {
        return Ok(false);
    }
    Ok(optional_metadata(&store.destination.join(paths::published_relative(name)?))?.is_none())
}

fn create_directory(path: &Path, stage: &str) -> Result<Directory, String> {
    fs::create_dir(path).map_err(|error| context(stage, error))?;
    paths::directory(path).map_err(|error| context(stage, error))
}

fn run(
    spec: &Spec<'_>,
    request: Request<'_>,
    cancel: &AtomicBool,
    throttle: &mut dyn FnMut(usize) -> Result<(), String>,
    revalidate: impl Fn() -> Result<(), String>,
) -> Result<(PathBuf, bool, String), String> {
    check_cancel(cancel).map_err(|error| error.to_string())?;
    if [spec.job_id, request.operation, request.attempt]
        .into_iter()
        .any(|id| !paths::component(id))
    {
        return Err("blocked: invalid backup identity".into());
    }
    let started = super::manager::wall_time().with_timezone(&Local);
    let base = paths::expand(spec, &started)?;
    let source_pins =
        paths::ancestors(spec.source).map_err(|error| context("open backup source", error))?;
    let destination_pins = paths::ancestors(spec.destination)
        .map_err(|error| context("open backup destination", error))?;
    let source_id = &source_pins
        .last()
        .ok_or("blocked: missing source identity")?
        .identity;
    let destination_id = &destination_pins
        .last()
        .ok_or("blocked: missing destination identity")?
        .identity;
    if let Some(expected) = request.destination_id {
        let expected: Identity = serde_json::from_str(expected)
            .map_err(|error| format!("blocked: invalid journaled destination identity: {error}"))?;
        if expected != *destination_id {
            return Err("blocked: destination identity differs from the local journal".into());
        }
    }
    if source_pins
        .iter()
        .any(|pin| &pin.identity == destination_id)
        || destination_pins
            .iter()
            .any(|pin| &pin.identity == source_id)
    {
        return Err("blocked: source and destination have overlapping directory identities".into());
    }
    let local = LocalIntents::open(spec, &request, destination_id)?;
    // The journal survives loss of both receipt directories. Never infer
    // that an earlier rename was safe to repeat from missing files alone.
    if let Some(number) = request.journaled_intent
        && local
            .latest
            .as_ref()
            .is_none_or(|intent| intent.intent < number)
    {
        return Err("uncertain: journaled publication is missing its local receipt".into());
    }
    // Check before bootstrapping destination state. A wiped metadata tree must
    // not be recreated if this operation already authorized a folder rename.
    local.verify_destination(spec.destination)?;
    // A successful prior operation rules out an empty destination. Check
    // before bootstrapping, then check the listing again under the root lock.
    let prior = if let Some(previous) = request.previous_publication {
        if !paths::component(previous) {
            return Err("blocked: invalid journaled operation identifier".into());
        }
        let path = spec
            .destination
            .join(paths::METADATA)
            .join("manifests")
            .join(spec.job_id)
            .join(format!("{previous}.json"));
        let record: Record = optional_record(&path)?
            .ok_or("blocked: last journaled publication missing from destination")?;
        let receipt = local.job.join(previous).join(intent_file(record.intent));
        let intent: LocalIntent = optional_record(&receipt)?
            .ok_or("blocked: last journaled publication missing its local receipt")?;
        if record.operation_id != previous
            || record.job_id != spec.job_id
            || record.owner != request.owner
            || record.destination_id != *destination_id
            || record.status != "committed"
            || LocalIntent::from(&record) != intent
        {
            return Err("blocked: previous publication conflicts with the journal".into());
        }
        Some(intent)
    } else {
        None
    };
    #[cfg(test)]
    test_hooks::check(test_hooks::Event::StoreStartup)
        .map_err(|error| context("open destination store", error))?;
    let store = Store::open(spec.destination, Some(&destination_pins))?;
    local.verify_destination(spec.destination)?;
    store.validate_destination()?;
    store.claim(spec.job_id, request.owner)?;
    let catalog = store.catalog()?;
    if let Some(prior) = prior {
        // The current operation may already have committed on the share
        // before its local transaction was interrupted.
        let previous = catalog
            .iter()
            .filter(|r| r.job_id == spec.job_id && r.operation_id != request.operation)
            .max_by_key(|r| r.ordinal);
        if previous.map(LocalIntent::from).as_ref() != Some(&prior) {
            return Err(
                "blocked: destination history differs from the last local publication".into(),
            );
        }
    }
    if let Some(done) = recover(&store, spec, &request, &local, &catalog, cancel, throttle)? {
        return Ok(done);
    }

    if request.journaled_intent == Some(0) {
        return Err("uncertain: legacy attempt has no provable publication outcome".into());
    }
    let source = source_manifest(spec.source, cancel, throttle)?;
    let latest = catalog
        .iter()
        .filter(|record| record.job_id == spec.job_id)
        .max_by_key(|record| record.ordinal);
    let ordinal = latest
        .map_or(0, |record| record.ordinal)
        .checked_add(1)
        .ok_or("blocked: snapshot publication ordinals exhausted")?;
    let mut warnings = Vec::new();
    if let Some(latest) = latest {
        if latest.owner != request.owner {
            return Err("blocked: latest manifest has a different owner".into());
        }
        if latest_health(&store, latest, cancel, throttle)? {
            if spec.skip_unchanged && !request.force && source.matches(&latest.manifest) {
                if !source.matches(&source_manifest(spec.source, cancel, throttle)?) {
                    return Err("source changed while checking for an unchanged snapshot".into());
                }
                // The latest directory can retain its identity while files inside
                // it change during the final source scan.
                if !latest_health(&store, latest, cancel, throttle)? {
                    return Err("latest snapshot changed during unchanged check".into());
                }
                store.validate_lock()?;
                let path = store
                    .destination
                    .join(paths::published_relative(&latest.final_path)?);
                tracing::info!(job_id = %spec.job_id, operation_id = %request.operation, "Backup verified unchanged");
                return Ok((path, false, String::new()));
            }
            if source.files <= latest.manifest.files / 2
                || (latest.manifest.bytes > 0 && source.bytes <= latest.manifest.bytes / 2)
            {
                warnings.push("source file count or byte size fell by at least 50%");
            }
        } else {
            warnings.push("latest snapshot is missing or corrupt");
        }
    }

    store.validate_destination()?;
    let staging_operation = store.staging.join(request.operation);
    let _staging_operation = paths::create_or_open_directory(&staging_operation)
        .map_err(|error| context("open staging operation directory", error))?;
    let staging = staging_operation.join(request.attempt);
    let staging_pin = create_directory(&staging, "create exclusive staging attempt")?;
    #[cfg(test)]
    crash_at("stage");
    tracing::info!(job_id = %spec.job_id, operation_id = %request.operation, "Staging backup snapshot");
    source
        .materialize(spec.source, &staging, cancel, throttle)
        .map_err(|error| context("copy source into staging", error))?;
    #[cfg(test)]
    test_hooks::check(test_hooks::Event::StageVerify(&staging))
        .map_err(|error| context("verify staging inventory", error))?;
    let staged = Manifest::scan(&staging, cancel, throttle)
        .map_err(|error| context("verify staging inventory", error))?;
    let rescanned = source_manifest(spec.source, cancel, throttle)?;
    if !source.matches(&staged) || !source.matches(&rescanned) {
        return Err(
            "the initial source, staged files, and final source inventories do not match".into(),
        );
    }
    let directory_id = staging_pin.identity.clone();
    drop(staging_pin);

    store.validate_lock()?;
    let manifest_job = store.manifests.join(spec.job_id);
    let _manifest_job = paths::create_or_open_directory(&manifest_job)
        .map_err(|error| context("open job manifest directory", error))?;
    let pending_job = store.pending.join(spec.job_id);
    let _pending_job = paths::create_or_open_directory(&pending_job)
        .map_err(|error| context("open pending job directory", error))?;
    let pending_op = pending_job.join(request.operation);
    let _pending_op = paths::create_or_open_directory(&pending_op)
        .map_err(|error| context("open pending operation directory", error))?;
    let mut intent = 0_u32;
    for path in read_dir_paths(&pending_op)? {
        if path.extension().and_then(|extension| extension.to_str()) == Some("tmp") {
            continue;
        }
        let previous = json_stem(&path)?
            .parse()
            .map_err(|_| "blocked: invalid existing pending intent number")?;
        intent = intent.max(previous);
    }
    let warning = warnings.join(". ");
    let mut record = Record {
        version: VERSION,
        status: "pending".into(),
        owner: request.owner.into(),
        job_id: spec.job_id.into(),
        operation_id: request.operation.into(),
        attempt_id: request.attempt.into(),
        intent,
        ordinal,
        generation: spec.generation.into(),
        source_id: source_id.clone(),
        destination_id: destination_id.clone(),
        directory_id,
        source_name: spec
            .source
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(spec.job_name)
            .into(),
        final_path: String::new(),
        started: started.to_rfc3339(),
        due: spec.due.map(|date| date.to_rfc3339()),
        completed: None,
        manifest_digest: manifest_digest(&source)?,
        manifest: source,
        warning,
    };

    let group_pins = store.group_pins(&base, &catalog)?;
    for number in 1..=10_000 {
        let name = suffix(&base, number)?;
        if !available(&store, &name, &catalog)? {
            continue;
        }
        check_cancel(cancel).map_err(|error| error.to_string())?;
        revalidate()?;
        if &paths::directory(spec.destination)
            .map_err(|error| context("revalidate backup destination", error))?
            .identity
            != destination_id
            || &paths::directory(spec.source)
                .map_err(|error| context("revalidate backup source", error))?
                .identity
                != source_id
        {
            return Err("blocked: backup roots changed before publication".into());
        }
        record.final_path = name;
        if inspect_stage(&store, &record)?.is_none() {
            return Err("uncertain: verified staging folder disappeared before publication".into());
        }
        record.intent = record
            .intent
            .checked_add(1)
            .ok_or("blocked: publication intent numbers exhausted")?;
        store.validate_lock()?;
        write_record(&pending_op.join(intent_file(record.intent)), &record)?;
        #[cfg(test)]
        crash_at("pending");
        local.persist(&record)?;
        (request.mark_intent)(record.intent)?;
        #[cfg(test)]
        crash_at("receipt");
        check_cancel(cancel).map_err(|error| error.to_string())?;
        let final_path = store
            .destination
            .join(paths::published_relative(&record.final_path)?);
        store.validate_lock()?;
        #[cfg(test)]
        let publication = test_hooks::check(test_hooks::Event::Publish(&final_path));
        let parent = final_path
            .parent()
            .ok_or("blocked: final folder has no parent")?;
        store.validate_publication_parent(parent, &group_pins)?;
        // Receipt writes can block. Refuse a substituted staging directory
        // before the path-based rename, then verify the identity again at commit.
        if inspect_stage(&store, &record)?.is_none() {
            return Err("uncertain: staged snapshot disappeared before rename".into());
        }
        #[cfg(not(test))]
        let publication = paths::rename_exclusive(&staging, &final_path);
        #[cfg(test)]
        let publication = publication
            .and_then(|()| paths::rename_exclusive(&staging, &final_path))
            .and_then(|()| test_hooks::check(test_hooks::Event::Published(&final_path)));
        match publication {
            Ok(()) => {
                #[cfg(test)]
                crash_at("rename");
                #[cfg(test)]
                if STOP_AFTER_RENAME.with(|stop| stop.replace(false)) {
                    return Err("uncertain: simulated lost rename acknowledgement".into());
                }
                return commit_final(&store, record, cancel, throttle);
            }
            Err(error)
                if error.kind() == io::ErrorKind::AlreadyExists
                    && inspect_stage(&store, &record)?.is_some()
                    && optional_metadata(&final_path)?.is_some() =>
            {
                continue;
            }
            Err(error) => {
                return Err(format!(
                    "uncertain: exclusive directory publication failed: {error}"
                ));
            }
        }
    }
    Err("blocked: snapshot name suffixes exhausted".into())
}

// Test workers can pause here. Crash fixtures exit without unwinding so the
// OS releases all outstanding handles.
#[cfg(test)]
pub(super) fn crash_at(boundary: &str) {
    super::manager::pause_at(boundary);
    if std::env::var("SYNCDIR_UNIT_CRASH").as_deref() == Ok(boundary) {
        std::process::exit(71);
    }
}
