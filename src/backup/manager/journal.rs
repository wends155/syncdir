//! Local operation journal. Each transaction ends before the worker touches a destination.

use super::super::Job;
use super::super::snapshot::paths;
use super::calendar::{Calendar, Slot};
use super::{Outcome, REQUEST_CAPACITY, new_id};
use chrono::{DateTime, Local, NaiveDateTime, Utc};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, Transaction, params};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const APPLICATION_ID: i32 = 0x5344424b;
const VERSION: i32 = 2;
const ADD_PUBLICATION_INTENT: &str = "ALTER TABLE requests ADD COLUMN publication_intent INTEGER
     CHECK(publication_intent BETWEEN 0 AND 4294967295)";
#[cfg(windows)]
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

pub(super) struct Journal {
    connection: Connection,
    pub owner: String,
    _lock: File,
    _directory_pins: Vec<paths::Directory>,
}

pub(super) struct Generation {
    pub id: String,
    pub calendar: Calendar,
    pub next: Option<Slot>,
}

pub(super) struct Pending {
    pub id: String,
    pub job_id: String,
    pub force: bool,
    pub slot: Option<Slot>,
    pub retry_at: Option<DateTime<Utc>>,
    pub failures: u32,
    pub error: Option<String>,
    pub publication_intent: Option<u32>,
}

pub(super) struct History {
    pub publication: Option<(String, u32)>,
    pub last_check: DateTime<Utc>,
    pub last_snapshot: Option<DateTime<Utc>>,
    pub latest: PathBuf,
    pub warning: String,
}

impl Journal {
    pub(super) fn open(directory: &Path) -> Result<Self, String> {
        let directory = std::path::absolute(directory)
            .map_err(|error| format!("Resolve backup state directory: {error}"))?;
        let directory_pins = prepare_directory(&directory)?;
        let lock_path = directory.join("backup_state.lock");
        let path = directory.join("backup_state.db");
        let lock_exists = regular_file(&lock_path)?;
        if !lock_exists {
            if regular_file(&path)? {
                return Err("Backup journal lock is missing and requires recovery".into());
            }
            match fs::symlink_metadata(directory.join("backup-intents")) {
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(format!("Inspect local backup intents: {error}")),
                Ok(_) => return Err("Backup journal is missing and requires recovery".into()),
            }
            check_companions(&directory, false)?;
        }
        let mut options = File::options();
        options.read(true).write(true).create_new(!lock_exists);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // Keep the locked file at its original path until the writer drains.
            options
                .share_mode(3)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
        let lock = options
            .open(lock_path)
            .map_err(|error| format!("Open backup journal lock: {error}"))?;
        let metadata = lock
            .metadata()
            .map_err(|error| format!("Inspect backup journal lock: {error}"))?;
        check_file(&metadata)?;
        #[cfg(unix)]
        check_link_count(&metadata)?;
        #[cfg(windows)]
        check_link_count(&lock)?;
        lock.try_lock()
            .map_err(|error| format!("Lock backup journal: {error}"))?;
        let database_exists = regular_file(&path)?;
        if lock_exists != database_exists {
            return Err("Backup journal and lock do not match and require recovery".into());
        }
        check_companions(&directory, database_exists)?;
        let mut flags = OpenFlags::default() | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        if database_exists {
            flags.remove(OpenFlags::SQLITE_OPEN_CREATE);
        }
        let mut connection = Connection::open_with_flags(path, flags).map_err(db)?;
        connection
            .execute_batch("PRAGMA foreign_keys = ON; PRAGMA synchronous = FULL;")
            .map_err(db)?;
        let version: i32 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(db)?;
        let application_id: i32 = connection
            .pragma_query_value(None, "application_id", |row| row.get(0))
            .map_err(db)?;
        let tables: i64 = connection
            .query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))
            .map_err(db)?;
        if !database_exists && version == 0 && application_id == 0 && tables == 0 {
            initialize(&mut connection)?;
        } else if !matches!(version, 1 | VERSION) || application_id != APPLICATION_ID {
            return Err("Backup journal has an unsupported format".into());
        }
        let check: String = connection
            .query_row("PRAGMA quick_check(1)", [], |row| row.get(0))
            .map_err(db)?;
        if check != "ok" {
            return Err("Backup journal is damaged and requires recovery".into());
        }
        let owner: String = connection
            .query_row(
                "SELECT id FROM workstation WHERE (SELECT count(*) FROM workstation) = 1",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(db)?
            .ok_or("Backup journal workstation identity is missing or ambiguous")?;
        uuid::Uuid::parse_str(&owner)
            .map_err(|_| "Invalid backup journal workstation identity".to_owned())?;
        if version == 1 {
            let tx = connection.transaction().map_err(db)?;
            tx.execute_batch(ADD_PUBLICATION_INTENT).map_err(db)?;
            // Zero means an older build attempted this request without
            // recording the intent number. Only positive proof of publication
            // permits completion. Never issue another rename for this request.
            tx.execute_batch(
                "UPDATE requests SET publication_intent = 0
                 WHERE EXISTS (SELECT 1 FROM attempts WHERE operation = requests.id)
                   AND NOT EXISTS (SELECT 1 FROM completions WHERE operation = requests.id)",
            )
            .map_err(db)?;
            tx.pragma_update(None, "user_version", VERSION)
                .map_err(db)?;
            tx.commit().map_err(db)?;
        }
        connection
            .execute(
                "UPDATE attempts SET finished = ?1 WHERE finished IS NULL",
                [Utc::now().timestamp()],
            )
            .map_err(db)?;
        Ok(Self {
            connection,
            owner,
            _lock: lock,
            _directory_pins: directory_pins,
        })
    }

    pub(super) fn configure(
        &mut self,
        jobs: &[Job],
        now: DateTime<Utc>,
    ) -> Result<Vec<Generation>, String> {
        let tx = self.connection.transaction().map_err(db)?;
        let configured: Vec<_> = jobs.iter().map(|job| job.id.to_ascii_lowercase()).collect();
        let mut active = tx
            .prepare("SELECT job_id FROM generations WHERE active = 1")
            .map_err(db)?;
        let existing = active
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(db)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(db)?;
        drop(active);
        for id in existing {
            if !configured.contains(&id) {
                tx.execute(
                    "UPDATE generations SET active = 0 WHERE job_id = ?1 AND active = 1",
                    [&id],
                )
                .map_err(db)?;
            }
        }
        let generations = jobs.iter().zip(configured).map(|(job, id)| {
            let calendar = Calendar::parse(&job.schedule)?;
            let uses_name = job.folder_pattern.contains("{job_name}");
            let configuration = serde_json::to_string(&(
                &job.source_dir, &job.destination_dir, job.enabled, &job.folder_pattern,
                job.skip_unchanged, &job.schedule, uses_name.then_some(&job.name),
            )).map_err(|error| format!("Encode backup job: {error}"))?;
            let active: Option<(String, String, Option<Slot>)> = tx.query_row(
                "SELECT id, configuration, next_civil, next_utc, next_offset FROM generations WHERE job_id = ?1 AND active = 1",
                [&id],
                |row| Ok((row.get(0)?, row.get(1)?, read_slot(row, 2)?)),
            ).optional().map_err(db)?;
            if let Some((id, previous, next)) = active
                && previous == configuration
            {
                return Ok(Generation { id, calendar, next });
            }
            tx.execute("UPDATE generations SET active = 0 WHERE job_id = ?1 AND active = 1", [&id]).map_err(db)?;
            let generation = new_id();
            let next = job.enabled.then(|| calendar.next(&Local, now, None)).transpose()?;
            tx.execute(
                "INSERT INTO generations(id, job_id, configuration, active) VALUES (?1, ?2, ?3, 1)",
                params![generation, id, configuration],
            ).map_err(db)?;
            if let Some(slot) = next {
                write_next(&tx, &generation, &slot)?;
            }
            Ok(Generation { id: generation, calendar, next })
        }).collect::<Result<Vec<_>, String>>()?;
        tx.commit().map_err(db)?;
        Ok(generations)
    }

    pub(super) fn bound_identity(&self, path: &Path) -> Result<Option<String>, String> {
        let key = destination_key(path.to_str().ok_or("Invalid backup destination")?);
        let mut stmt = self
            .connection
            .prepare("SELECT path,identity FROM destinations")
            .map_err(db)?;
        let mut rows = stmt.query([]).map_err(db)?;
        while let Some(row) = rows.next().map_err(db)? {
            if destination_key(&row.get::<_, String>(0).map_err(db)?) == key {
                return row.get(1).map(Some).map_err(db);
            }
        }
        Ok(None)
    }

    pub(super) fn bind_destination(&mut self, path: &Path, identity: &str) -> Result<(), String> {
        let path = path
            .to_str()
            .ok_or_else(|| "Invalid backup destination path encoding".to_owned())?;
        let key = destination_key(path);
        let tx = self.connection.transaction().map_err(db)?;
        let parked_destinations = parked_publication_destinations(&tx)?;
        let parked_error =
            "uncertain: Backup destination has an unresolved publication from previous settings";
        if parked_destinations.contains(&key) {
            return Err(parked_error.into());
        }
        let mut known = false;
        {
            let mut statement = tx
                .prepare("SELECT path, identity FROM destinations")
                .map_err(db)?;
            let mut bindings = statement.query([]).map_err(db)?;
            while let Some(row) = bindings.next().map_err(db)? {
                let recorded_path: String = row.get(0).map_err(db)?;
                let recorded_key = destination_key(&recorded_path);
                let recorded_identity: String = row.get(1).map_err(db)?;
                if recorded_identity == identity && parked_destinations.contains(&recorded_key) {
                    return Err(parked_error.into());
                }
                if recorded_key == key {
                    if recorded_identity != identity {
                        return Err(
                            "blocked: Backup destination identity changed and requires recovery"
                                .into(),
                        );
                    }
                    known = true;
                }
            }
        }
        if !known {
            tx.execute(
                "INSERT INTO destinations(path, identity) VALUES (?1, ?2)",
                params![key, identity],
            )
            .map_err(db)?;
        }
        tx.commit().map_err(db)
    }

    pub(super) fn set_next(&self, generation: &str, slot: &Slot) -> Result<(), String> {
        write_next(&self.connection, generation, slot)
    }

    pub(super) fn request(
        &mut self,
        generation: &str,
        force: bool,
        now: DateTime<Utc>,
    ) -> Result<String, String> {
        let tx = self.connection.transaction().map_err(db)?;
        let queued: usize = tx
            .query_row(
                "SELECT count(*) FROM requests r JOIN generations g ON r.generation = g.id
             LEFT JOIN completions c ON c.operation = r.id LEFT JOIN slots s ON s.operation = r.id
             WHERE g.active = 1 AND c.operation IS NULL AND s.operation IS NULL",
                [],
                |row| row.get(0),
            )
            .map_err(db)?;
        if queued >= REQUEST_CAPACITY {
            return Err("Backup request queue is full".into());
        }
        let operation = insert_request(&tx, generation, force, now)?;
        tx.commit().map_err(db)?;
        Ok(operation)
    }

    pub(super) fn enqueue_slot(
        &mut self,
        generation: &str,
        slot: &Slot,
        now: DateTime<Utc>,
    ) -> Result<String, String> {
        let tx = self.connection.transaction().map_err(db)?;
        let civil = encode_civil(slot.civil);
        let existing: Option<String> = tx
            .query_row(
                "SELECT operation FROM slots WHERE generation = ?1 AND due_civil = ?2",
                params![generation, civil],
                |row| row.get(0),
            )
            .optional()
            .map_err(db)?;
        if let Some(existing) = existing {
            return Ok(existing);
        }
        let operation = insert_request(&tx, generation, false, now)?;
        tx.execute(
            "INSERT INTO slots(generation, due_civil, due_utc, due_offset, operation) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![generation, civil, slot.utc.timestamp(), slot.offset_seconds, operation],
        ).map_err(db)?;
        tx.commit().map_err(db)?;
        Ok(operation)
    }

    pub(super) fn pending(&self) -> Result<Vec<Pending>, String> {
        let mut query = self.connection.prepare(
            "SELECT r.id, g.job_id, r.force, s.due_civil, s.due_utc, s.due_offset, r.retry_at,
                    (SELECT count(*) FROM attempts a WHERE a.operation = r.id AND a.error IS NOT NULL),
                    r.error, r.publication_intent
             FROM requests r JOIN generations g ON r.generation = g.id
             LEFT JOIN completions c ON c.operation = r.id LEFT JOIN slots s ON s.operation = r.id
             WHERE g.active = 1 AND c.operation IS NULL ORDER BY r.seq",
        ).map_err(db)?;
        query
            .query_map([], |row| {
                Ok(Pending {
                    id: row.get(0)?,
                    job_id: row.get(1)?,
                    force: row.get(2)?,
                    slot: read_slot(row, 3)?,
                    retry_at: read_timestamp(row, 6)?,
                    failures: row.get(7)?,
                    error: row.get(8)?,
                    publication_intent: row.get(9)?,
                })
            })
            .map_err(db)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(db)
    }

    pub(super) fn parked(&self, id: &str) -> Result<usize, String> {
        self.connection
            .query_row(
                "SELECT count(*) FROM requests r JOIN generations g ON r.generation = g.id
             LEFT JOIN completions c ON c.operation = r.id
             WHERE g.job_id = ?1 AND g.active = 0 AND c.operation IS NULL",
                [id],
                |row| row.get(0),
            )
            .map_err(db)
    }

    pub(super) fn history(&self, generation: &str) -> Result<Option<History>, String> {
        let mut history = self
            .connection
            .query_row(
                "SELECT c.checked_at, c.path, c.warning,
                original.checked_at, original.operation, publication.publication_intent
             FROM completions c JOIN requests r ON r.id = c.operation
             JOIN generations g ON g.id = r.generation
             LEFT JOIN completions original ON original.seq = (
                 SELECT c2.seq FROM completions c2 JOIN requests r2 ON r2.id = c2.operation
                 JOIN generations g2 ON g2.id = r2.generation
                 WHERE g2.job_id = g.job_id AND c2.path = c.path AND c2.created = 1
                   AND c2.seq <= c.seq ORDER BY c2.seq DESC LIMIT 1)
             LEFT JOIN requests publication ON publication.id = original.operation
             WHERE r.generation = ?1 ORDER BY c.seq DESC LIMIT 1",
                [generation],
                |row| {
                    Ok(History {
                        publication: row
                            .get::<_, Option<String>>(4)?
                            .zip(Some(row.get::<_, Option<u32>>(5)?.unwrap_or_default())),
                        last_check: read_timestamp(row, 0)?.ok_or(rusqlite::Error::InvalidQuery)?,
                        latest: PathBuf::from(row.get::<_, String>(1)?),
                        warning: row.get(2)?,
                        last_snapshot: read_timestamp(row, 3)?,
                    })
                },
            )
            .optional()
            .map_err(db)?;
        // A verified unchanged check may use a different spelling of the same
        // bound root. Only carry the date across if the relative path agrees.
        if let Some(item) = history.as_mut()
            && item.publication.is_none()
        {
            let (job, root):(String,String)=self.connection.query_row(
                "SELECT job_id, json_extract(configuration,'$[1]') FROM generations WHERE id=?1",
                [generation],|r|Ok((r.get(0)?,r.get(1)?))).map_err(db)?;
            if let Some(op) = self.previous_publication(&job, Path::new(&root))? {
                let (original, folder, when, intent):(String,String,_,Option<u32>)=self.connection.query_row(
                    "SELECT json_extract(g.configuration,'$[1]'),c.path,c.checked_at,r.publication_intent
                     FROM completions c JOIN requests r ON r.id=c.operation
                     JOIN generations g ON g.id=r.generation WHERE c.operation=?1",
                    [&op], |r|Ok((r.get(0)?,r.get(1)?,read_timestamp(r,2)?,r.get(3)?))).map_err(db)?;
                if let Ok(relative) = Path::new(&folder).strip_prefix(original)
                    && item.latest == Path::new(&root).join(relative)
                {
                    item.last_snapshot = when;
                    item.publication = Some((op, intent.unwrap_or_default()));
                }
            }
        }
        Ok(history)
    }

    pub(super) fn previous_publication(
        &self,
        job_id: &str,
        destination: &Path,
    ) -> Result<Option<String>, String> {
        let destination = destination_key(
            destination
                .to_str()
                .ok_or("Invalid backup destination path encoding")?,
        );
        let mut aliases = HashSet::from([destination.clone()]);
        let mut bindings = self
            .connection
            .prepare("SELECT path, identity FROM destinations")
            .map_err(db)?;
        let entries = bindings
            .query_map([], |row| {
                Ok((
                    destination_key(&row.get::<_, String>(0)?),
                    row.get::<_, String>(1)?,
                ))
            })
            .map_err(db)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(db)?;
        if let Some((_, identity)) = entries.iter().find(|(key, _)| key == &destination) {
            aliases.extend(
                entries
                    .iter()
                    .filter(|(_, id)| id == identity)
                    .map(|(key, _)| key.clone()),
            );
        }
        let mut statement = self
            .connection
            .prepare(
                "SELECT c.operation, json_extract(g.configuration, '$[1]')
             FROM completions c JOIN requests r ON r.id = c.operation
             JOIN generations g ON g.id = r.generation
             WHERE g.job_id = ?1 AND c.created = 1 ORDER BY c.seq DESC",
            )
            .map_err(db)?;
        let mut completed = statement.query([job_id]).map_err(db)?;
        while let Some(row) = completed.next().map_err(db)? {
            let configured: String = row.get(1).map_err(db)?;
            if aliases.contains(&destination_key(&configured)) {
                return row.get(0).map(Some).map_err(db);
            }
        }
        Ok(None)
    }

    pub(super) fn begin_attempt(
        &self,
        operation: &str,
        now: DateTime<Utc>,
    ) -> Result<String, String> {
        let attempt = new_id();
        self.connection
            .execute(
                "INSERT INTO attempts(id, operation, started) VALUES (?1, ?2, ?3)",
                params![attempt, operation, now.timestamp()],
            )
            .map_err(db)?;
        Ok(attempt)
    }

    pub(super) fn mark_publication_intent(
        &self,
        operation: &str,
        attempt: &str,
        intent: u32,
    ) -> Result<(), String> {
        let changed = self.connection.execute(
            "UPDATE requests SET publication_intent = ?3 WHERE id = ?1
             AND ?3 > 0 AND (publication_intent IS NULL OR publication_intent BETWEEN 1 AND ?3)
             AND EXISTS (SELECT 1 FROM attempts WHERE id = ?2 AND operation = ?1 AND finished IS NULL)",
            params![operation, attempt, intent],
        ).map_err(db)?;
        if changed != 1 {
            return Err("Backup journal could not authorize the publication intent".into());
        }
        Ok(())
    }

    pub(super) fn interrupt(
        &mut self,
        operation: &str,
        attempt: &str,
        now: DateTime<Utc>,
    ) -> Result<(), String> {
        let tx = self.connection.transaction().map_err(db)?;
        finish_attempt(&tx, operation, attempt, now, None)?;
        tx.commit().map_err(db)
    }

    pub(super) fn fail(
        &mut self,
        operation: &str,
        attempt: &str,
        now: DateTime<Utc>,
        retry_at: Option<DateTime<Utc>>,
        error: Option<&str>,
    ) -> Result<(), String> {
        let tx = self.connection.transaction().map_err(db)?;
        finish_attempt(&tx, operation, attempt, now, error)?;
        tx.execute(
            "UPDATE requests SET retry_at = ?2, error = ?3 WHERE id = ?1",
            params![operation, retry_at.map(|time| time.timestamp()), error],
        )
        .map_err(db)?;
        tx.commit().map_err(db)
    }

    pub(super) fn complete(
        &mut self,
        operation: &str,
        attempt: &str,
        now: DateTime<Utc>,
        outcome: &Outcome,
        next: Option<(&str, &Slot)>,
    ) -> Result<(), String> {
        let path = outcome
            .0
            .to_str()
            .ok_or_else(|| "Backup path cannot be represented in the journal".to_owned())?;
        let tx = self.connection.transaction().map_err(db)?;
        finish_attempt(&tx, operation, attempt, now, None)?;
        tx.execute(
            "INSERT INTO completions(operation, checked_at, path, created, warning) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![operation, now.timestamp(), path, outcome.1, outcome.2],
        ).map_err(db)?;
        if let Some((generation, slot)) = next {
            write_next(&tx, generation, slot)?;
        }
        tx.commit().map_err(db)
    }
}

fn parked_publication_destinations(connection: &Connection) -> Result<HashSet<String>, String> {
    let mut query = connection
        .prepare(
            "SELECT DISTINCT json_extract(g.configuration, '$[1]')
         FROM requests r JOIN generations g ON g.id = r.generation
         LEFT JOIN completions c ON c.operation = r.id
         WHERE g.active = 0 AND c.operation IS NULL
         AND (r.publication_intent IS NOT NULL OR r.error LIKE 'uncertain:%')",
        )
        .map_err(db)?;
    let destinations = query
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(db)?;
    destinations
        .map(|path| path.map(|path| destination_key(&path)))
        .collect::<rusqlite::Result<_>>()
        .map_err(db)
}

fn initialize(connection: &mut Connection) -> Result<(), String> {
    let tx = connection.transaction().map_err(db)?;
    tx.execute_batch(
        "CREATE TABLE workstation(id TEXT NOT NULL PRIMARY KEY);
         CREATE TABLE destinations(path TEXT NOT NULL PRIMARY KEY, identity TEXT NOT NULL);
         CREATE TABLE generations(
             id TEXT NOT NULL PRIMARY KEY, job_id TEXT NOT NULL, configuration TEXT NOT NULL,
             active INTEGER NOT NULL CHECK(active IN (0,1)), next_civil TEXT, next_utc INTEGER, next_offset INTEGER
         );
         CREATE UNIQUE INDEX active_generation ON generations(job_id) WHERE active = 1;
         CREATE TABLE requests(
             seq INTEGER PRIMARY KEY, id TEXT NOT NULL UNIQUE, generation TEXT NOT NULL REFERENCES generations(id),
             accepted INTEGER NOT NULL, force INTEGER NOT NULL CHECK(force IN (0,1)), retry_at INTEGER, error TEXT
         );
         CREATE INDEX request_generation ON requests(generation);
         CREATE TABLE slots(
             generation TEXT NOT NULL REFERENCES generations(id), due_civil TEXT NOT NULL,
             due_utc INTEGER NOT NULL, due_offset INTEGER NOT NULL, operation TEXT NOT NULL UNIQUE REFERENCES requests(id),
             PRIMARY KEY(generation, due_civil)
         );
         CREATE TABLE attempts(
             id TEXT NOT NULL PRIMARY KEY, operation TEXT NOT NULL REFERENCES requests(id), started INTEGER NOT NULL,
             finished INTEGER, error TEXT
         );
         CREATE UNIQUE INDEX running_attempt ON attempts(operation) WHERE finished IS NULL;
         CREATE INDEX attempt_operation ON attempts(operation);
         CREATE TABLE completions(
             seq INTEGER PRIMARY KEY, operation TEXT NOT NULL UNIQUE REFERENCES requests(id),
             checked_at INTEGER NOT NULL, path TEXT NOT NULL, created INTEGER NOT NULL CHECK(created IN (0,1)),
             warning TEXT NOT NULL
         );",
    ).map_err(db)?;
    tx.execute_batch(ADD_PUBLICATION_INTENT).map_err(db)?;
    tx.execute("INSERT INTO workstation(id) VALUES (?1)", [new_id()])
        .map_err(db)?;
    tx.pragma_update(None, "user_version", VERSION)
        .map_err(db)?;
    tx.pragma_update(None, "application_id", APPLICATION_ID)
        .map_err(db)?;
    tx.commit().map_err(db)
}

fn insert_request(
    tx: &Transaction<'_>,
    generation: &str,
    force: bool,
    now: DateTime<Utc>,
) -> Result<String, String> {
    let operation = new_id();
    tx.execute(
        "INSERT INTO requests(id, generation, force, accepted) VALUES (?1, ?2, ?3, ?4)",
        params![operation, generation, force, now.timestamp()],
    )
    .map_err(db)?;
    Ok(operation)
}

fn finish_attempt(
    tx: &Transaction<'_>,
    operation: &str,
    attempt: &str,
    now: DateTime<Utc>,
    error: Option<&str>,
) -> Result<(), String> {
    let changed = tx.execute(
        "UPDATE attempts SET finished = ?3, error = ?4 WHERE operation = ?1 AND id = ?2 AND finished IS NULL",
        params![operation, attempt, now.timestamp(), error],
    ).map_err(db)?;
    if changed == 1 {
        Ok(())
    } else {
        Err("Backup journal lost the active attempt".into())
    }
}

fn write_next(connection: &Connection, generation: &str, slot: &Slot) -> Result<(), String> {
    connection
        .execute(
            "UPDATE generations SET next_civil = ?2, next_utc = ?3, next_offset = ?4 WHERE id = ?1",
            params![
                generation,
                encode_civil(slot.civil),
                slot.utc.timestamp(),
                slot.offset_seconds
            ],
        )
        .map_err(db)?;
    Ok(())
}

fn encode_civil(civil: NaiveDateTime) -> String {
    civil.format("%Y-%m-%d %H:%M:%S").to_string()
}

#[cfg(windows)]
pub(super) fn destination_key(path: &str) -> String {
    Path::new(&path.replace('/', "\\"))
        .components()
        .collect::<PathBuf>()
        .to_string_lossy()
        .to_lowercase()
}

#[cfg(not(windows))]
fn destination_key(path: &str) -> String {
    path.to_owned()
}

fn read_timestamp(row: &Row<'_>, index: usize) -> rusqlite::Result<Option<DateTime<Utc>>> {
    row.get::<_, Option<i64>>(index)?
        .map(|value| DateTime::from_timestamp(value, 0).ok_or(rusqlite::Error::InvalidQuery))
        .transpose()
}

fn read_slot(row: &Row<'_>, index: usize) -> rusqlite::Result<Option<Slot>> {
    row.get::<_, Option<String>>(index)?
        .map(|value| {
            let civil = NaiveDateTime::parse_from_str(&value, "%Y-%m-%d %H:%M:%S")
                .map_err(|_| rusqlite::Error::InvalidQuery)?;
            let utc = read_timestamp(row, index + 1)?.ok_or(rusqlite::Error::InvalidQuery)?;
            let offset_seconds = row.get(index + 2)?;
            Ok(Slot {
                civil,
                utc,
                offset_seconds,
            })
        })
        .transpose()
}

fn prepare_directory(path: &Path) -> Result<Vec<paths::Directory>, String> {
    let ancestors: Vec<_> = path.ancestors().filter(|p| p.is_absolute()).collect();
    let mut pins = Vec::with_capacity(ancestors.len());
    for ancestor in ancestors.into_iter().rev() {
        let pinned = match paths::directory(ancestor) {
            Err(error) if error.kind() == ErrorKind::NotFound => {
                match fs::create_dir(ancestor) {
                    Ok(()) => {}
                    Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(format!("Create backup state directory: {error}")),
                }
                paths::directory(ancestor)
            }
            result => result,
        };
        pins.push(pinned.map_err(|error| format!("Open backup state directory: {error}"))?);
    }
    Ok(pins)
}

fn check_companions(directory: &Path, database_exists: bool) -> Result<(), String> {
    for companion in [
        "backup_state.db-journal",
        "backup_state.db-wal",
        "backup_state.db-shm",
    ] {
        if regular_file(&directory.join(companion))? && !database_exists {
            return Err("Backup journal database is missing and requires recovery".into());
        }
    }
    Ok(())
}

pub(super) fn regular_file(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            check_file(&metadata)?;
            #[cfg(unix)]
            check_link_count(&metadata)?;
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                const FILE_READ_ATTRIBUTES: u32 = 0x80;
                let file = File::options()
                    .access_mode(FILE_READ_ATTRIBUTES)
                    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                    .open(path)
                    .map_err(|error| format!("Open backup journal file: {error}"))?;
                let opened = file
                    .metadata()
                    .map_err(|error| format!("Inspect backup journal file: {error}"))?;
                check_file(&opened)?;
                check_link_count(&file)?;
            }
            Ok(true)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("Inspect backup journal file: {error}")),
    }
}

fn check_file(metadata: &fs::Metadata) -> Result<(), String> {
    if crate::sync::path_safety::is_reparse_or_symlink_meta(metadata) {
        return Err("Backup journal files cannot use reparse points".into());
    }
    if !metadata.is_file() {
        return Err("Backup journal path does not identify a regular file".into());
    }
    Ok(())
}

#[cfg(unix)]
fn check_link_count(metadata: &fs::Metadata) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    if metadata.nlink() != 1 {
        return Err("Backup journal files cannot use hard links".into());
    }
    Ok(())
}

#[cfg(windows)]
fn check_link_count(file: &File) -> Result<(), String> {
    use std::os::windows::io::{AsRawHandle, RawHandle};

    #[repr(C)]
    struct HandleInformation {
        attributes: u32,
        creation_time: [u32; 2],
        last_access_time: [u32; 2],
        last_write_time: [u32; 2],
        volume_serial_number: u32,
        file_size_high: u32,
        file_size_low: u32,
        number_of_links: u32,
        file_index_high: u32,
        file_index_low: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandle(file: RawHandle, info: *mut HandleInformation) -> i32;
    }

    let mut info = std::mem::MaybeUninit::<HandleInformation>::uninit();
    // SAFETY: file supplies a live handle and info matches BY_HANDLE_FILE_INFORMATION.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) } == 0 {
        return Err(format!(
            "Inspect backup journal links: {}",
            std::io::Error::last_os_error()
        ));
    }
    // SAFETY: the successful call filled the output buffer.
    if unsafe { info.assume_init() }.number_of_links != 1 {
        return Err("Backup journal files cannot use hard links".into());
    }
    Ok(())
}

fn db(error: rusqlite::Error) -> String {
    format!("Backup journal: {error}")
}
