use super::{fs, paths};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{File, FileTimes, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

const BUFFER_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum EntryKind {
    File,
    Directory,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Entry {
    pub(super) path: String,
    pub(super) kind: EntryKind,
    pub(super) bytes: u64,
    pub(super) hash: String,
    modified: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Manifest {
    pub(super) entries: Vec<Entry>,
    pub(super) fingerprint: String,
    pub(super) files: u64,
    pub(super) bytes: u64,
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

pub(super) fn check_cancel(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Acquire) {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "backup cancelled",
        ))
    } else {
        Ok(())
    }
}

fn modified(data: &fs::Metadata) -> Option<String> {
    data.modified()
        .ok()
        .map(|modified| DateTime::<Utc>::from(modified).to_rfc3339())
}

fn account(throttle: &mut dyn FnMut(usize) -> Result<(), String>, bytes: usize) -> io::Result<()> {
    throttle(bytes).map_err(io::Error::other)
}

fn transfer(
    mut input: &File,
    mut output: Option<&File>,
    cancel: &AtomicBool,
    throttle: &mut dyn FnMut(usize) -> Result<(), String>,
) -> io::Result<(u64, String)> {
    let before = input.metadata()?;
    let mut buffer = [0; BUFFER_BYTES];
    let mut hash = blake3::Hasher::new();
    let mut bytes = 0_u64;
    loop {
        check_cancel(cancel)?;
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        super::update_metrics(|m| m.read_bytes = m.read_bytes.saturating_add(read as u64));
        account(throttle, read)?;
        check_cancel(cancel)?;
        let chunk = &buffer[..read];
        if let Some(output) = output.as_mut() {
            #[cfg(test)]
            super::test_hooks::check(super::test_hooks::Event::StageWrite)?;
            output.write_all(chunk)?;
            super::update_metrics(|m| {
                m.written_bytes = m.written_bytes.saturating_add(read as u64)
            });
            #[cfg(test)]
            super::crash_at("write");
            account(throttle, read)?;
        }
        hash.update(chunk);
        bytes = bytes
            .checked_add(read as u64)
            .ok_or_else(|| invalid("file size overflow"))?;
    }
    let after = input.metadata()?;
    if bytes != before.len()
        || before.len() != after.len()
        || before.modified()? != after.modified()?
    {
        return Err(invalid("file changed while reading"));
    }
    Ok((bytes, hash.finalize().to_hex().to_string()))
}

fn walk(
    root: &Path,
    relative: &str,
    entries: &mut Vec<Entry>,
    cancel: &AtomicBool,
    throttle: &mut dyn FnMut(usize) -> Result<(), String>,
) -> io::Result<()> {
    let _directory = paths::directory(root)?;
    paths::require_ordinary_streams(root)?;
    #[cfg(test)]
    super::test_hooks::check(super::test_hooks::Event::InventoryDirectory(root))?;
    for item in fs::read_dir(root)? {
        check_cancel(cancel)?;
        let item = item?;
        let path = item.path();
        #[cfg(test)]
        {
            super::test_hooks::check(super::test_hooks::Event::InventoryEntry(&path))?;
            if super::OMIT_DIRECTORY_ENTRY.with(|omit| omit.borrow().as_ref() == Some(&path)) {
                continue;
            }
        }
        let name = item.file_name();
        let name = name
            .to_str()
            .ok_or_else(|| invalid("project entry is not representable as UTF-8"))?;
        if !paths::component(name) {
            return Err(invalid(format!("unsafe project path component {name:?}")));
        }
        let data = paths::metadata(&path)?;
        let entry_path = if relative.is_empty() {
            name.to_owned()
        } else {
            format!("{relative}/{name}")
        };
        paths::relative(&entry_path).map_err(invalid)?;
        let (kind, bytes, hash) = if data.is_dir() {
            walk(&path, &entry_path, entries, cancel, throttle)?;
            (EntryKind::Directory, 0, String::new())
        } else if data.is_file() {
            let file = paths::read_file(&path)?;
            paths::require_ordinary_streams(&path)?;
            let (bytes, hash) = transfer(&file, None, cancel, throttle)?;
            (EntryKind::File, bytes, hash)
        } else {
            return Err(invalid("unsupported project entry type"));
        };
        entries.push(Entry {
            path: entry_path,
            kind,
            bytes,
            hash,
            modified: modified(&data),
        });
    }
    Ok(())
}

fn summarize(mut entries: Vec<Entry>) -> io::Result<Manifest> {
    entries.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    let mut seen = HashSet::with_capacity(entries.len());
    let mut hash = blake3::Hasher::new();
    hash.update(b"syncdir snapshot content v1\0");
    let (mut files, mut bytes) = (0_u64, 0_u64);
    for entry in &entries {
        paths::relative(&entry.path).map_err(invalid)?;
        if !seen.insert(entry.path.to_uppercase()) {
            return Err(invalid("project paths collide under Windows casing"));
        }
        hash.update(&(entry.path.len() as u64).to_le_bytes());
        hash.update(entry.path.as_bytes());
        hash.update(&entry.bytes.to_le_bytes());
        match entry.kind {
            EntryKind::Directory if entry.hash.is_empty() && entry.bytes == 0 => {
                hash.update(&[0]);
            }
            EntryKind::File => {
                let digest = blake3::Hash::from_hex(&entry.hash)
                    .map_err(|_| invalid("invalid BLAKE3 digest"))?;
                hash.update(&[1]);
                hash.update(digest.as_bytes());
                files = files
                    .checked_add(1)
                    .ok_or_else(|| invalid("file count overflow"))?;
                bytes = bytes
                    .checked_add(entry.bytes)
                    .ok_or_else(|| invalid("byte count overflow"))?;
            }
            EntryKind::Directory => return Err(invalid("invalid directory entry")),
        }
    }
    Ok(Manifest {
        entries,
        fingerprint: hash.finalize().to_hex().to_string(),
        files,
        bytes,
    })
}

impl Manifest {
    pub(super) fn scan(
        root: &Path,
        cancel: &AtomicBool,
        throttle: &mut dyn FnMut(usize) -> Result<(), String>,
    ) -> io::Result<Self> {
        let start = std::time::Instant::now();
        let mut entries = Vec::new();
        let result = check_cancel(cancel)
            .and_then(|()| walk(root, "", &mut entries, cancel, throttle))
            .and_then(|()| summarize(entries));
        super::update_metrics(|m| {
            m.scan_us = m.scan_us.saturating_add(start.elapsed().as_micros() as u64)
        });
        result
    }

    pub(super) fn validate(&self) -> io::Result<()> {
        let normalized = summarize(self.entries.clone())?;
        if self.files == 0 || !self.matches(&normalized) {
            return Err(invalid("manifest metadata does not match its inventory"));
        }
        Ok(())
    }

    pub(super) fn matches(&self, other: &Self) -> bool {
        self.fingerprint == other.fingerprint
            && self.files == other.files
            && self.bytes == other.bytes
    }

    pub(super) fn materialize(
        &self,
        source: &Path,
        staging: &Path,
        cancel: &AtomicBool,
        throttle: &mut dyn FnMut(usize) -> Result<(), String>,
    ) -> io::Result<()> {
        for entry in &self.entries {
            check_cancel(cancel)?;
            let relative = paths::relative(&entry.path).map_err(invalid)?;
            let from = source.join(&relative);
            let into = staging.join(&relative);
            let _staging_pins = paths::ancestors(
                into.parent()
                    .ok_or_else(|| invalid("staging entry has no parent"))?,
            )?;
            if entry.kind == EntryKind::Directory {
                fs::create_dir(&into)?;
                continue;
            }
            let _source_pins = paths::ancestors(
                from.parent()
                    .ok_or_else(|| invalid("source entry has no parent"))?,
            )?;
            let input = paths::read_file(&from)?;
            paths::require_ordinary_streams(&from)?;
            let output = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&into)?;
            let (bytes, hash) = transfer(&input, Some(&output), cancel, throttle)?;
            if bytes != entry.bytes || hash != entry.hash {
                return Err(invalid("source content changed after initial inventory"));
            }
            let times = FileTimes::new().set_modified(input.metadata()?.modified()?);
            match output.set_times(times) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                    tracing::warn!("Backup storage does not support restoring last-write times");
                }
                Err(error) => return Err(error),
            }
            #[cfg(test)]
            super::test_hooks::check(super::test_hooks::Event::StageFlush(&into))?;
            output.sync_all()?;
            #[cfg(test)]
            super::crash_at("flush");
        }
        Ok(())
    }
}
