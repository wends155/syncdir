//! Backup menu controls. Filesystem access and durable request submission run off the UI thread.

use crate::{
    backup::{
        Job,
        manager::{Handle, Manager},
    },
    error::SyncError,
};
use std::{
    path::PathBuf,
    sync::mpsc::{SyncSender, sync_channel},
    thread::JoinHandle,
};
use tray_icon::menu::{Menu, MenuId, MenuItem, Submenu};

enum Command {
    Backup(String, bool),
    Open(PathBuf),
}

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
    commands: Option<SyncSender<Command>>,
    thread: Option<JoinHandle<()>>,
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
            let folder = MenuItem::new("Open Backup Location", true, None);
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
        let (tx, rx) = sync_channel(32);
        let thread = std::thread::Builder::new()
            .name("backup-actions".into())
            .spawn(move || {
                let worker = manager.handle();
                for action in rx {
                    let result = match action {
                        Command::Backup(id, force) => worker.request(&id, force),
                        Command::Open(path) => super::open_path(&path).map_err(|e| e.to_string()),
                    };
                    if let Err(error) = result {
                        tracing::error!(%error,"Backup action failed");
                        super::show_error_dialog(
                            "Backup action failed",
                            "Check backup status and View Logs for details.",
                        );
                    }
                }
                drop(manager);
            })?;
        Ok(Self {
            controls,
            all,
            handle,
            commands: Some(tx),
            thread: Some(thread),
        })
    }

    pub(super) fn refresh(&self) {
        for c in &self.controls {
            c.status
                .set_text(self.handle.status(&c.job.id).replace('&', "&&"));
            c.latest
                .set_enabled(self.handle.latest(&c.job.id).is_some());
        }
    }

    pub(super) fn dispatch(&self, id: &MenuId) {
        let Some(sender) = &self.commands else { return };
        for c in &self.controls {
            let action = if id == self.all.id() || id == c.now.id() || id == c.force.id() {
                Command::Backup(c.job.id.clone(), id == c.force.id())
            } else if id == c.folder.id() {
                Command::Open(c.job.destination_dir.clone())
            } else if id == c.latest.id() {
                let Some(p) = self.handle.latest(&c.job.id) else {
                    return;
                };
                Command::Open(p)
            } else {
                continue;
            };
            if sender.try_send(action).is_err() {
                super::show_error_dialog(
                    "Backup queue busy",
                    "Some actions could not be queued. Check backup status before retrying.",
                );
                break;
            }
        }
    }

    pub(super) fn stop(&mut self) {
        self.commands.take();
        self.all.set_enabled(false);
        for c in &self.controls {
            c.now.set_enabled(false);
            c.force.set_enabled(false);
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
        self.commands.take();
        if let Some(t) = self.thread.take()
            && t.join().is_err()
        {
            tracing::error!("Backup action thread terminated unexpectedly");
        }
    }
}
