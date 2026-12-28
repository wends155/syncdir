//! Backup menu controls. Filesystem access and durable request submission run off the UI thread.

mod folders;
mod requests;
#[cfg(test)]
mod tests;

use self::{
    folders::{FolderActions, FolderKind},
    requests::{Feedback, Request},
};
use crate::{
    backup::{
        Job,
        manager::{Handle, Manager},
    },
    error::SyncError,
};
use std::{
    cell::Cell,
    sync::{
        Arc,
        mpsc::{SyncSender, TrySendError, sync_channel},
    },
    thread::JoinHandle,
};
use tray_icon::menu::{Menu, MenuId, MenuItem, Submenu};

struct Controls {
    job: Job,
    now: MenuItem,
    force: MenuItem,
    latest: MenuItem,
    folder: MenuItem,
    status: MenuItem,
}

pub(super) struct BackupMenu {
    controls: Vec<Controls>,
    all: MenuItem,
    handle: Handle,
    commands: Option<SyncSender<Request>>,
    thread: Option<JoinHandle<()>>,
    sequence: Cell<u64>,
    feedback: Arc<Feedback>,
    folders: Option<FolderActions>,
}

impl BackupMenu {
    pub(super) fn attach(menu: &Menu, jobs: Vec<Job>, manager: Manager) -> Result<Self, SyncError> {
        let handle = manager.handle();
        let all = MenuItem::new("Back Up All Now", true, None);
        let root = Submenu::new("Backups", true);
        let error = |e| SyncError::tray_with_source("Could not create backup menu", e);
        root.append(&all).map_err(error)?;
        let mut controls = Vec::new();
        for job in jobs {
            let now = MenuItem::new("Back Up Now", true, None);
            let force = MenuItem::new("Force New Snapshot", true, None);
            let latest = MenuItem::new("Open Latest Backup", false, None);
            let folder = MenuItem::new("Open Backup Location", false, None);
            let status = MenuItem::new("Checking schedule…", false, None);
            let sub = Submenu::with_items(
                job.name.replace('&', "&&"),
                true,
                &[&now, &force, &latest, &folder, &status],
            )
            .map_err(error)?;
            root.append(&sub).map_err(error)?;
            tracing::debug!(pid=std::process::id(),job=%job.id,backup_id=%now.id().0,force_id=%force.id().0,"Backup menu ready");
            controls.push(Controls {
                job,
                now,
                force,
                latest,
                folder,
                status,
            });
        }
        menu.append(&root).map_err(error)?;
        let folders = FolderActions::start(handle.clone(), controls.len())?;
        let feedback = Arc::new(Feedback::default());
        let reports = feedback.clone();
        let (tx, rx) = sync_channel::<Request>(32);
        let thread = std::thread::Builder::new()
            .name("backup-actions".into())
            .spawn(move || {
                let worker = manager.handle();
                for request in rx {
                    request.submit(&reports, |id, force| worker.request(id, force));
                }
                drop(manager);
            })?;
        Ok(Self {
            controls,
            all,
            handle,
            commands: Some(tx),
            thread: Some(thread),
            sequence: Cell::new(0),
            feedback,
            folders: Some(folders),
        })
    }

    pub(super) fn refresh(&self) {
        let Some(folders) = &self.folders else { return };
        folders.refresh(&self.handle, &self.controls);
        for (job, c) in self.controls.iter().enumerate() {
            let mut status = folders.status(job, &self.handle.status(&c.job.id));
            if let Some(reason) = self.feedback.rejection(&c.job.id) {
                status.push_str(&format!(" | Request rejected ({reason})"));
            }
            c.status.set_text(status.replace('&', "&&"));
            c.latest
                .set_enabled(folders.available(job, FolderKind::Latest));
            c.folder
                .set_enabled(folders.available(job, FolderKind::Location));
        }
    }

    pub(super) fn dispatch(&self, id: &MenuId) {
        let Some(folders) = &self.folders else { return };
        if id == self.all.id() {
            self.request(
                self.controls.iter().map(|c| c.job.id.clone()).collect(),
                false,
            );
            return;
        }
        for (job, c) in self.controls.iter().enumerate() {
            if id == c.now.id() || id == c.force.id() {
                self.request(vec![c.job.id.clone()], id == c.force.id());
            } else if id == c.folder.id() {
                folders.open(job, FolderKind::Location, &c.job.id);
            } else if id == c.latest.id() {
                folders.open(job, FolderKind::Latest, &c.job.id);
            } else {
                continue;
            }
            break;
        }
    }

    fn request(&self, jobs: Vec<String>, force: bool) {
        let Some(sender) = &self.commands else { return };
        let sequence = self.sequence.get() + 1;
        self.sequence.set(sequence);
        let request = Request {
            sequence,
            jobs,
            force,
        };
        if let Err(error) = sender.try_send(request) {
            let (request, reason) = match error {
                TrySendError::Full(request) => (request, "Backup action queue is full"),
                TrySendError::Disconnected(request) => (request, "Backup action worker is stopped"),
            };
            request.submit(&self.feedback, |_, _| Err(reason.into()));
        }
    }

    pub(super) fn stop(&mut self) {
        self.folders.take();
        self.commands.take();
        self.all.set_enabled(false);
        for c in &self.controls {
            c.now.set_enabled(false);
            c.force.set_enabled(false);
            c.latest.set_enabled(false);
            c.folder.set_enabled(false);
            c.status.set_text("Waiting for backup worker to stop…");
        }
    }

    pub(super) fn stopping(&self) -> bool {
        self.commands.is_none()
    }
    pub(super) fn finished(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

impl Drop for BackupMenu {
    fn drop(&mut self) {
        self.folders.take();
        self.commands.take();
        if let Some(t) = self.thread.take()
            && t.join().is_err()
        {
            tracing::error!("Backup action thread terminated unexpectedly");
        }
    }
}
