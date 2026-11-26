use crate::live::{Snapshot, TabInfo};
use figstudio_fig::Document;
use figstudio_mcp_core::bridge::{TabState, parse_guid};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Weak},
    time::Duration,
};
use tokio::io::AsyncWriteExt;

/// Polling cadence shared by the WebSocket maintenance tick and retired-session reaper.
pub(crate) const REAP_INTERVAL: Duration = Duration::from_millis(100);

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

enum Cleanup {
    Retire(RetiredSession),
    RemoveDir(tempfile::TempDir),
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
        match self.take_cleanup() {
            Some(Cleanup::Retire(retired)) => {
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    handle.spawn(retired.reap());
                }
            }
            Some(Cleanup::RemoveDir(dir)) => {
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    handle.spawn_blocking(move || drop(dir));
                } else {
                    drop(dir);
                }
            }
            None => {}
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
            self.discard_upload(upload).await;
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
            also: Vec::new(),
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

    /// Retires remaining tabs and removes the session directory when idle.
    ///
    /// Flushes and discards any in-progress upload first. Returns a [`RetiredSession`] when at
    /// least one [`Document`] is still referenced by an in-flight tool call; otherwise removes
    /// the session directory on a blocking thread before returning so idle disconnects never
    /// block the async runtime thread.
    #[must_use]
    pub(crate) async fn finish(mut self) -> Option<RetiredSession> {
        self.discard().await;
        match self.take_cleanup() {
            Some(Cleanup::Retire(retired)) => Some(retired),
            Some(Cleanup::RemoveDir(dir)) => {
                // Intentionally ignore JoinError on runtime shutdown; `dir` is still dropped.
                let _ = tokio::task::spawn_blocking(move || drop(dir)).await;
                None
            }
            None => None,
        }
    }

    fn take_cleanup(&mut self) -> Option<Cleanup> {
        // Fallback for synchronous Drop when finish() was not called: close any open upload handle
        // before retiring or deleting the temp directory.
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
            Some(Cleanup::Retire(RetiredSession {
                dir,
                retired: std::mem::take(&mut self.retired),
            }))
        } else {
            self.retired.clear();
            Some(Cleanup::RemoveDir(dir))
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
            self.discard_upload(upload).await;
        }
    }

    async fn discard_upload(&self, mut upload: Upload) {
        // Wait for any in-flight background write to finish before closing the handle and removing
        // the directory, avoiding file-in-use errors on Windows.
        let _ = upload.file.flush().await;
        drop(upload.file);
        self.remove_revision_dir(&upload.path).await;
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

    fn pipe_upload_file() -> (std::io::PipeReader, tokio::fs::File) {
        let (reader, writer) = std::io::pipe().unwrap();
        #[cfg(unix)]
        let std_file = std::fs::File::from(std::os::fd::OwnedFd::from(writer));
        #[cfg(windows)]
        let std_file = std::fs::File::from(std::os::windows::io::OwnedHandle::from(writer));
        (reader, tokio::fs::File::from_std(std_file))
    }

    async fn assert_flushes_in_flight_write<T>(
        op: impl std::future::Future<Output = T>,
        mut reader: std::io::PipeReader,
        rev_dir: &Path,
        expected_len: usize,
        context: &str,
    ) -> T {
        use std::io::Read;

        let mut op = std::pin::pin!(op);
        assert!(
            tokio::time::timeout(Duration::from_millis(50), &mut op)
                .await
                .is_err(),
            "{context}: must wait for in-flight write_all to flush before closing/removing"
        );
        assert!(
            rev_dir.exists(),
            "{context}: must not remove revision dir while background write is still in flight"
        );
        let drain = tokio::task::spawn_blocking(move || {
            let mut got = Vec::new();
            reader.read_to_end(&mut got).unwrap();
            got
        });
        let output = op.await;
        assert_eq!(drain.await.unwrap().len(), expected_len);
        output
    }

    #[tokio::test]
    async fn discard_and_incomplete_end_flush_writes_before_removing_revision_dir() {
        let mut session = Session::new().unwrap();
        let root = session.dir_path().unwrap().to_path_buf();
        // Exceeds OS pipe buffers (64 KiB on Linux/macOS, 4 KiB on Windows) while staying within
        // tokio::fs::File's single buffered write chunk so bytes() returns while write_all is in flight.
        let payload = vec![0x5Au8; 256 * 1024];

        // 1. discard() path (also used by open/close/bytes overflow).
        session
            .open(
                7,
                "discard-flush.fig".into(),
                payload.len() as u64 + 16,
                1024 * 1024,
            )
            .await
            .unwrap();
        let rev_dir = session
            .upload
            .as_ref()
            .unwrap()
            .path
            .parent()
            .unwrap()
            .to_path_buf();
        let (reader, file) = pipe_upload_file();
        session.upload.as_mut().unwrap().file = file;
        session.bytes(&payload).await.unwrap();
        assert_flushes_in_flight_write(
            session.discard(),
            reader,
            &rev_dir,
            payload.len(),
            "discard()",
        )
        .await;
        assert!(session.uploading().is_none());
        assert!(!rev_dir.exists() && dir_entries(&root) == 0);

        // 2. Incomplete end() path (short byte count).
        session
            .open(
                7,
                "short-flush.fig".into(),
                payload.len() as u64 + 16,
                1024 * 1024,
            )
            .await
            .unwrap();
        let rev_dir = session
            .upload
            .as_ref()
            .unwrap()
            .path
            .parent()
            .unwrap()
            .to_path_buf();
        let (reader, file) = pipe_upload_file();
        session.upload.as_mut().unwrap().file = file;
        session.bytes(&payload).await.unwrap();
        let err = assert_flushes_in_flight_write(
            session.end(7),
            reader,
            &rev_dir,
            payload.len(),
            "incomplete end() (short bytes)",
        )
        .await
        .unwrap_err();
        assert_eq!(err, "incomplete upload");
        assert!(session.uploading().is_none());
        assert!(!rev_dir.exists() && dir_entries(&root) == 0);

        // 3. Incomplete end() path (mismatched tab id with full expected bytes).
        session
            .open(
                7,
                "wrong-tab-flush.fig".into(),
                payload.len() as u64,
                1024 * 1024,
            )
            .await
            .unwrap();
        let rev_dir = session
            .upload
            .as_ref()
            .unwrap()
            .path
            .parent()
            .unwrap()
            .to_path_buf();
        let (reader, file) = pipe_upload_file();
        session.upload.as_mut().unwrap().file = file;
        session.bytes(&payload).await.unwrap();
        let err = assert_flushes_in_flight_write(
            session.end(8),
            reader,
            &rev_dir,
            payload.len(),
            "incomplete end() (wrong tab)",
        )
        .await
        .unwrap_err();
        assert_eq!(err, "incomplete upload");
        assert!(session.uploading().is_none());
        assert!(!rev_dir.exists() && dir_entries(&root) == 0);
    }

    fn fixture_bytes() -> Vec<u8> {
        std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/structure.fig"
        ))
        .unwrap()
    }

    async fn upload_fixture(session: &mut Session, tab: u64, name: &str, bytes: &[u8]) -> PathBuf {
        session
            .open(tab, name.into(), bytes.len() as u64, 8 * 1024 * 1024)
            .await
            .unwrap();
        session.bytes(bytes).await.unwrap();
        session.end(tab).await.unwrap();
        session
            .snapshot
            .tabs
            .iter()
            .find(|entry| entry.id == tab)
            .unwrap()
            .path
            .clone()
    }

    async fn wait_removed(path: &Path) -> bool {
        for _ in 0..100 {
            if !path.exists() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        !path.exists()
    }

    #[tokio::test]
    async fn finish_idle_removes_temp_dir_and_flushes_active_upload_without_reaper() {
        let fixture = fixture_bytes();

        // Clean idle disconnect: removes completed revisions and TempDir immediately, no reaper.
        let mut idle = Session::new().unwrap();
        let idle_root = idle.dir_path().unwrap().to_path_buf();
        let idle_rev = upload_fixture(&mut idle, 1, "structure.fig", &fixture).await;
        assert!(idle_rev.exists());
        assert!(
            idle.finish().await.is_none(),
            "idle session must not return RetiredSession"
        );
        assert!(
            !idle_rev.exists() && !idle_root.exists(),
            "idle finish() must remove session TempDir before returning"
        );

        // Idle disconnect mid-upload: flushes in-flight write before deleting TempDir.
        let payload = vec![0x5Au8; 256 * 1024];
        let mut mid_upload = Session::new().unwrap();
        let root = mid_upload.dir_path().unwrap().to_path_buf();
        let rev_path = upload_fixture(&mut mid_upload, 1, "structure.fig", &fixture).await;
        mid_upload
            .open(
                2,
                "partial.fig".into(),
                payload.len() as u64 + 16,
                1024 * 1024,
            )
            .await
            .unwrap();
        let upload_dir = mid_upload
            .upload
            .as_ref()
            .unwrap()
            .path
            .parent()
            .unwrap()
            .to_path_buf();
        let (reader, file) = pipe_upload_file();
        mid_upload.upload.as_mut().unwrap().file = file;
        mid_upload.bytes(&payload).await.unwrap();

        let retired = assert_flushes_in_flight_write(
            mid_upload.finish(),
            reader,
            &upload_dir,
            payload.len(),
            "finish() idle mid-upload",
        )
        .await;
        assert!(
            retired.is_none(),
            "idle session mid-upload must not return RetiredSession"
        );
        assert!(
            !rev_path.exists() && !upload_dir.exists() && !root.exists(),
            "idle finish() must remove completed revisions, partial upload, and TempDir before returning"
        );
    }

    #[tokio::test]
    async fn finish_with_live_document_returns_retired_session_and_preserves_file_until_drop() {
        let fixture = fixture_bytes();
        let payload = vec![0x5Au8; 256 * 1024];
        let mut session = Session::new().unwrap();
        let root = session.dir_path().unwrap().to_path_buf();

        let live_path = upload_fixture(&mut session, 1, "live.fig", &fixture).await;
        let live_dir = live_path.parent().unwrap().to_path_buf();
        let live_doc = Arc::clone(
            &session
                .snapshot
                .tabs
                .iter()
                .find(|tab| tab.id == 1)
                .unwrap()
                .doc,
        );
        let unref_path = upload_fixture(&mut session, 2, "unreferenced.fig", &fixture).await;
        let unref_dir = unref_path.parent().unwrap().to_path_buf();

        session
            .open(
                3,
                "abandoned.fig".into(),
                payload.len() as u64 + 16,
                1024 * 1024,
            )
            .await
            .unwrap();
        let upload_dir = session
            .upload
            .as_ref()
            .unwrap()
            .path
            .parent()
            .unwrap()
            .to_path_buf();
        let (reader, file) = pipe_upload_file();
        session.upload.as_mut().unwrap().file = file;
        session.bytes(&payload).await.unwrap();

        let retired = assert_flushes_in_flight_write(
            session.finish(),
            reader,
            &upload_dir,
            payload.len(),
            "finish() with live Document",
        )
        .await
        .expect("live Arc<Document> must return Some(RetiredSession)");

        assert!(
            !upload_dir.exists(),
            "abandoned partial upload must be removed before finish() returns"
        );
        assert!(
            live_path.exists() && std::fs::read(&live_path).unwrap() == fixture,
            "live Document file must remain readable after finish()"
        );
        assert!(root.exists());

        let reaper = tokio::spawn(retired.reap());
        assert!(
            wait_removed(&unref_dir).await,
            "unreferenced tab revision dir must be reaped while live Document is held"
        );
        assert!(
            live_path.exists() && root.exists(),
            "live Document and session TempDir must stay alive until Arc<Document> drops"
        );

        drop(live_doc);
        reaper.await.unwrap();
        assert!(
            !live_path.exists() && !live_dir.exists() && !root.exists(),
            "reaper must delete live revision dir and TempDir once the last Arc<Document> drops"
        );
    }

    #[tokio::test]
    async fn drop_safeguard_preserves_live_document_and_cleans_up_idle_sessions() {
        let fixture = fixture_bytes();

        // Unexpected drop with live Arc<Document> inside Tokio runtime spawns the reaper.
        let mut live_session = Session::new().unwrap();
        let live_root = live_session.dir_path().unwrap().to_path_buf();
        let live_path = upload_fixture(&mut live_session, 1, "live-drop.fig", &fixture).await;
        let live_doc = Arc::clone(&live_session.snapshot.tabs[0].doc);
        drop(live_session);

        tokio::time::sleep(REAP_INTERVAL * 2).await;
        assert!(
            live_path.exists() && std::fs::read(&live_path).unwrap() == fixture,
            "Drop safeguard must preserve live revision file until Arc<Document> drops"
        );
        drop(live_doc);
        assert!(
            wait_removed(&live_root).await,
            "Drop safeguard reaper must remove TempDir after live Arc<Document> drops"
        );

        // Unexpected drop when idle inside Tokio runtime cleans up via spawn_blocking.
        let mut idle_session = Session::new().unwrap();
        let idle_root = idle_session.dir_path().unwrap().to_path_buf();
        upload_fixture(&mut idle_session, 1, "idle-drop.fig", &fixture).await;
        drop(idle_session);
        assert!(
            wait_removed(&idle_root).await,
            "Drop safeguard must remove idle TempDir inside Tokio runtime"
        );

        // Drop outside any Tokio runtime cleans up synchronously without panicking.
        let sync_root = std::thread::spawn(|| {
            let session = Session::new().unwrap();
            let root = session.dir_path().unwrap().to_path_buf();
            assert!(root.exists());
            drop(session);
            root
        })
        .join()
        .unwrap();
        assert!(
            !sync_root.exists(),
            "Drop safeguard must remove TempDir synchronously outside Tokio runtime"
        );
    }
}
