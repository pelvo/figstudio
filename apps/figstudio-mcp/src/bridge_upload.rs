use crate::live::{Snapshot, TabInfo};
use figstudio_fig::Document;
use figstudio_mcp_core::bridge::{TabState, parse_guid};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Weak},
    time::Duration,
};
use tokio::io::AsyncWriteExt;

/// Polling cadence while a closed session waits for in-flight [`Document`] handles to drop.
const REAP_INTERVAL: Duration = Duration::from_millis(25);

struct Upload {
    tab: u64,
    path: PathBuf,
    file: tokio::fs::File,
    expected: u64,
    received: u64,
}

/// Keeps a closed browser session's upload [`tempfile::TempDir`] alive until every in-flight
/// [`Document`] handle has been dropped, then deletes each revision directory and the temp dir.
#[derive(Debug)]
pub(crate) struct RetiredSession {
    dir: tempfile::TempDir,
    retired: Vec<(Weak<Document>, PathBuf)>,
}

impl RetiredSession {
    /// Reaps revision directories as their [`Document`] references drop and exits as soon as
    /// every handle is gone, removing the session [`tempfile::TempDir`].
    pub async fn reap(mut self) {
        let mut tick =
            tokio::time::interval_at(tokio::time::Instant::now() + REAP_INTERVAL, REAP_INTERVAL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            reap_retired_entries(self.dir.path(), &mut self.retired).await;
            if self.retired.is_empty() {
                break;
            }
            tick.tick().await;
        }
        let dir = self.dir;
        let _ = tokio::task::spawn_blocking(move || drop(dir)).await;
    }
}

pub(crate) struct Session {
    pub snapshot: Snapshot,
    dir: Option<tempfile::TempDir>,
    upload: Option<Upload>,
    serial: u64,
    retired: Vec<(Weak<Document>, PathBuf)>,
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(retired) = self.take_retired()
            && let Ok(handle) = tokio::runtime::Handle::try_current()
        {
            handle.spawn(retired.reap());
        }
    }
}

impl Session {
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            snapshot: Snapshot::default(),
            dir: Some(tempfile::tempdir().map_err(|_| "cannot create upload directory")?),
            upload: None,
            serial: 0,
            retired: Vec::new(),
        })
    }

    fn dir_path(&self) -> Option<&Path> {
        self.dir.as_ref().map(tempfile::TempDir::path)
    }

    pub async fn open(
        &mut self,
        tab: u64,
        name: String,
        size: u64,
        cap: u64,
    ) -> Result<(), String> {
        self.discard().await;
        if size > cap {
            return Err("upload exceeds byte limit".into());
        }
        if name.is_empty()
            || name.contains(['/', '\\', ':'])
            || name.chars().any(char::is_control)
            || name == "."
            || name == ".."
        {
            return Err("invalid filename".into());
        }
        let file_name = if name.ends_with(".fig") {
            name
        } else {
            format!("{name}.fig")
        };
        if file_name.len() > 255 {
            return Err("invalid filename".into());
        }
        let Some(root) = self.dir_path().map(Path::to_path_buf) else {
            return Err("cannot create upload directory".into());
        };
        self.serial += 1;
        let dir = root.join(self.serial.to_string());
        tokio::fs::create_dir(&dir)
            .await
            .map_err(|_| "cannot create upload directory")?;
        let path = dir.join(file_name);
        let file = match tokio::fs::File::create(&path).await {
            Ok(file) => file,
            Err(_) => {
                let _ = tokio::fs::remove_dir_all(&dir).await;
                return Err("cannot create upload".into());
            }
        };
        self.upload = Some(Upload {
            tab,
            path,
            file,
            expected: size,
            received: 0,
        });
        Ok(())
    }

    pub fn uploading(&self) -> Option<u64> {
        self.upload.as_ref().map(|upload| upload.tab)
    }

    pub async fn bytes(&mut self, bytes: &[u8]) -> Result<(), String> {
        let Some(upload) = self.upload.as_mut() else {
            return Err("binary frame without upload".into());
        };
        if bytes.len() as u64 > upload.expected.saturating_sub(upload.received) {
            self.discard().await;
            return Err("upload exceeds declared size".into());
        }
        match upload.file.write_all(bytes).await {
            Ok(()) => {
                upload.received += bytes.len() as u64;
                Ok(())
            }
            Err(_) => {
                self.discard().await;
                Err("cannot write upload".into())
            }
        }
    }

    pub async fn end(&mut self, tab: u64) -> Result<(), String> {
        let Some(mut upload) = self.upload.take() else {
            return Err("no upload in progress".into());
        };
        if upload.tab != tab || upload.received != upload.expected {
            drop(upload.file);
            self.remove_revision_dir(&upload.path).await;
            return Err("incomplete upload".into());
        }
        if upload.file.flush().await.is_err() {
            drop(upload.file);
            self.remove_revision_dir(&upload.path).await;
            return Err("cannot finish upload".into());
        }
        drop(upload.file);
        let path = upload.path.clone();
        let result = tokio::task::spawn_blocking(move || Document::open_auto(path)).await;
        let doc = match result {
            Ok(Ok(doc)) => Arc::new(doc),
            _ => {
                self.remove_revision_dir(&upload.path).await;
                return Err("invalid fig file".into());
            }
        };
        let page = doc
            .pages
            .first()
            .copied()
            .unwrap_or(figstudio_fig::Guid(0, 0));
        self.retire_tab(tab);
        self.snapshot.tabs.push(TabInfo {
            id: tab,
            path: upload.path,
            doc,
            page,
            selection: None,
            viewport: None,
        });
        self.snapshot.active = Some(tab);
        Ok(())
    }

    pub fn state(&mut self, tabs: Vec<TabState>, active: Option<u64>) -> Result<(), String> {
        let mut next = self.snapshot.clone();
        for state in tabs {
            let tab = next
                .tabs
                .iter_mut()
                .find(|tab| tab.id == state.tab)
                .ok_or("unknown tab")?;
            if let Some(page) = state.page {
                let page = parse_guid(&page).map_err(|_| "invalid page id")?;
                if !tab.doc.pages.contains(&page) && !tab.doc.internal_pages.contains(&page) {
                    return Err("unknown page".into());
                }
                tab.page = page;
            }
            let parsed_selection = state
                .selection
                .map(|id| parse_guid(&id))
                .transpose()
                .map_err(|_| "invalid selection id")?;
            // Clear selections missing from the uploaded snapshot (e.g., during revision lag
            // after a local browser edit) rather than aborting the whole State update.
            tab.selection = parsed_selection.filter(|id| tab.doc.node(*id).is_some());
            if state.viewport.is_some_and(|rect| {
                rect.iter().any(|v| !v.is_finite()) || rect[2] < 0. || rect[3] < 0.
            }) {
                return Err("invalid viewport".into());
            }
            tab.viewport = state.viewport;
        }
        if active.is_some_and(|id| !next.tabs.iter().any(|tab| tab.id == id)) {
            return Err("unknown active tab".into());
        }
        next.active = active;
        self.snapshot = next;
        Ok(())
    }

    pub async fn close(&mut self, tab: u64) {
        if self.upload.as_ref().is_some_and(|upload| upload.tab == tab) {
            self.discard().await;
        }
        self.retire_tab(tab);
        if self.snapshot.active == Some(tab) {
            self.snapshot.active = None;
        }
    }

    /// Removes completed revision directories whose [`Document`] is no longer referenced by any
    /// published snapshot or in-flight MCP tool call.
    pub async fn reap_retired(&mut self) {
        let Some(root) = self.dir_path().map(Path::to_path_buf) else {
            return;
        };
        reap_retired_entries(&root, &mut self.retired).await;
    }

    /// Retires all remaining open tabs and any in-progress upload. Returns a [`RetiredSession`]
    /// when at least one [`Document`] is still referenced by an in-flight tool call, otherwise
    /// drops the session directory immediately.
    pub fn into_retired(mut self) -> Option<RetiredSession> {
        self.take_retired()
    }

    fn take_retired(&mut self) -> Option<RetiredSession> {
        // Close any open upload file handle before removing or dropping the temp directory.
        if let Some(upload) = self.upload.take() {
            drop(upload.file);
            self.retired.push((Weak::new(), upload.path));
        }
        for old in self.snapshot.tabs.drain(..) {
            self.retired.push((Arc::downgrade(&old.doc), old.path));
        }
        self.snapshot.active = None;
        let dir = self.dir.take()?;
        if self.retired.iter().any(|(doc, _)| doc.strong_count() > 0) {
            Some(RetiredSession {
                dir,
                retired: std::mem::take(&mut self.retired),
            })
        } else {
            self.retired.clear();
            drop(dir);
            None
        }
    }

    fn retire_tab(&mut self, tab: u64) {
        let mut kept = Vec::with_capacity(self.snapshot.tabs.len());
        for old in self.snapshot.tabs.drain(..) {
            if old.id == tab {
                self.retired.push((Arc::downgrade(&old.doc), old.path));
            } else {
                kept.push(old);
            }
        }
        self.snapshot.tabs = kept;
    }

    async fn remove_revision_dir(&self, path: &Path) {
        if let Some(root) = self.dir_path() {
            remove_revision_dir(root, path).await;
        }
    }

    async fn discard(&mut self) {
        if let Some(upload) = self.upload.take() {
            drop(upload.file);
            self.remove_revision_dir(&upload.path).await;
        }
    }
}

async fn reap_retired_entries(root: &Path, retired: &mut Vec<(Weak<Document>, PathBuf)>) {
    let mut ready = Vec::new();
    let mut kept = Vec::with_capacity(retired.len());
    for (doc, path) in retired.drain(..) {
        if doc.strong_count() == 0 {
            ready.push(path);
        } else {
            kept.push((doc, path));
        }
    }
    *retired = kept;
    for path in ready {
        remove_revision_dir(root, &path).await;
    }
}

async fn remove_revision_dir(root: &Path, path: &Path) {
    if let Some(parent) = path.parent()
        && parent.parent() == Some(root)
    {
        let _ = tokio::fs::remove_dir_all(parent).await;
    } else {
        let _ = tokio::fs::remove_file(path).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir_entries(dir: &Path) -> usize {
        std::fs::read_dir(dir).unwrap().count()
    }

    #[tokio::test]
    async fn open_rejects_overlong_names_without_leaking_revision_dir() {
        let mut session = Session::new().unwrap();
        let root = session.dir_path().unwrap().to_path_buf();

        for len in [252, 255] {
            let err = session
                .open(1, "a".repeat(len), 16, 1024)
                .await
                .unwrap_err();
            assert_eq!(err, "invalid filename", "len {len} without .fig");
            assert_eq!(
                dir_entries(&root),
                0,
                "rejected {len}-byte name must not leave an empty revision dir"
            );
        }

        // Exact 255-byte boundary after optional ".fig" suffix succeeds.
        session.open(1, "b".repeat(251), 16, 1024).await.unwrap();
        assert_eq!(dir_entries(&root), 1);
        session.discard().await;
        assert_eq!(dir_entries(&root), 0);

        session
            .open(1, format!("{}.fig", "c".repeat(251)), 16, 1024)
            .await
            .unwrap();
        assert_eq!(dir_entries(&root), 1);
        session.discard().await;
        assert_eq!(dir_entries(&root), 0);
    }

    #[tokio::test]
    async fn bytes_write_failure_discards_upload_and_removes_revision_dir() {
        let mut session = Session::new().unwrap();
        let root = session.dir_path().unwrap().to_path_buf();

        session
            .open(7, "write-fail.fig".into(), 64, 1024)
            .await
            .unwrap();
        let path = session.upload.as_ref().unwrap().path.clone();
        let rev_dir = path.parent().unwrap().to_path_buf();
        assert!(rev_dir.exists());

        // Swap the upload handle for a read-only handle: tokio::fs::File buffers the first write
        // asynchronously and surfaces EBADF on a subsequent write_all.
        session.upload.as_mut().unwrap().file = tokio::fs::File::open(&path).await.unwrap();
        let mut write_err = None;
        for _ in 0..16 {
            match session.bytes(b"abcd").await {
                Ok(()) => tokio::time::sleep(Duration::from_millis(5)).await,
                Err(err) => {
                    write_err = Some(err);
                    break;
                }
            }
        }
        assert_eq!(write_err.as_deref(), Some("cannot write upload"));
        assert!(
            session.uploading().is_none(),
            "failed write_all must discard active upload"
        );
        assert!(
            !rev_dir.exists() && dir_entries(&root) == 0,
            "failed write_all must remove its revision directory"
        );
    }

    #[tokio::test]
    async fn end_flush_failure_removes_revision_dir() {
        let mut session = Session::new().unwrap();
        let root = session.dir_path().unwrap().to_path_buf();

        session
            .open(7, "flush-fail.fig".into(), 7, 1024)
            .await
            .unwrap();
        let path = session.upload.as_ref().unwrap().path.clone();
        let rev_dir = path.parent().unwrap().to_path_buf();
        assert!(rev_dir.exists());

        // Read-only handle makes the buffered single-chunk write fail at flush() inside end().
        session.upload.as_mut().unwrap().file = tokio::fs::File::open(&path).await.unwrap();
        session.bytes(b"payload").await.unwrap();
        let err = session.end(7).await.unwrap_err();
        assert_eq!(err, "cannot finish upload");
        assert!(session.uploading().is_none());
        assert!(
            !rev_dir.exists() && dir_entries(&root) == 0,
            "failed flush in end() must remove its revision directory"
        );
    }
}
