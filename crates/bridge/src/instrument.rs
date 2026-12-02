//! One read-only native session attachment for scientific metadata projection.
//!
//! Discovery records only select a candidate. Scientific bytes come exclusively
//! from the retained client after exact native identity and fresh Status proof.
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use pipewireao_gui::instrument_snapshot::{InstrumentSession, InstrumentSnapshot};

use crate::native_rtc::session::{
    client::select_direct_session,
    discovery::{self, DiscoveryEntry, SessionRecord},
};

const POLL_INTERVAL: Duration = Duration::from_millis(20);
const SELECTION_TIMEOUT: Duration = Duration::from_secs(5);

/// One bounded read-only verification on the selected native endpoint.
/// The owning worker destroys native resources after health loss or cancellation.
pub(super) struct InstrumentObserver {
    snapshot: Arc<Mutex<InstrumentSnapshot>>,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl InstrumentObserver {
    pub(super) fn start(remote: String, label: Option<String>) -> Result<Self, String> {
        Self::start_inner(remote, label, None)
    }

    pub(super) fn start_selected(
        remote: String,
        label: Option<String>,
        record: pipewireao_gui::rtc::RtcSessionRecord,
    ) -> Result<Self, String> {
        Self::start_inner(
            remote,
            label,
            Some(crate::rtc_adapter::record_native(record)),
        )
    }

    fn start_inner(
        remote: String,
        label: Option<String>,
        expected: Option<SessionRecord>,
    ) -> Result<Self, String> {
        let snapshot = Arc::new(Mutex::new(InstrumentSnapshot {
            generation: 1,
            session: None,
            json: None,
            sha256: None,
            error: Some("Fresh native instrument verification is pending".into()),
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let mut observer = Self {
            snapshot,
            stop,
            thread: None,
        };
        let Some(label) = label else {
            observer
                .snapshot
                .lock()
                .expect("instrument snapshot mutex")
                .error = Some("GUI configuration does not select a native session label".into());
            return Ok(observer);
        };
        let snapshot = Arc::clone(&observer.snapshot);
        let stop = Arc::clone(&observer.stop);
        observer.thread = Some(
            thread::Builder::new()
                .name("bridge-instrument".into())
                .spawn(move || {
                    let result = observe(&remote, &label, expected.as_ref(), &snapshot, &stop);
                    if let Err(error) = result {
                        retire(
                            &mut snapshot.lock().expect("instrument snapshot mutex"),
                            error,
                        );
                    }
                })
                .map_err(|error| format!("Cannot start native instrument observer: {error}"))?,
        );
        Ok(observer)
    }

    pub(super) fn snapshot(&self) -> InstrumentSnapshot {
        self.snapshot
            .lock()
            .expect("instrument snapshot mutex")
            .clone()
    }
}

impl Drop for InstrumentObserver {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn retire(snapshot: &mut InstrumentSnapshot, error: String) {
    snapshot.generation = snapshot.generation.saturating_add(1);
    snapshot.session = None;
    snapshot.json = None;
    snapshot.sha256 = None;
    let mut error = error.replace('\0', " ");
    let mut end = error.len().min(512);
    while !error.is_char_boundary(end) {
        end -= 1;
    }
    error.truncate(end);
    snapshot.error = Some(error);
}

/// Match the actual observer remote rather than another socket with the same
/// basename. Native selection separately enforces socket ownership and privacy.
pub(super) fn absolute_remote(remote: &str) -> Result<PathBuf, String> {
    if remote.is_empty() || remote.len() > 2048 {
        return Err("Invalid bridge observation remote".into());
    }
    let path = if Path::new(remote).is_absolute() {
        PathBuf::from(remote)
    } else {
        if Path::new(remote).components().count() != 1 {
            return Err("Bridge remote must be an absolute socket path or a socket name".into());
        }
        let runtime = std::env::var_os("PIPEWIREAO_RUNTIME_DIR")
            .or_else(|| std::env::var_os("XDG_RUNTIME_DIR"))
            .or_else(|| std::env::var_os("USERPROFILE"))
            .ok_or("PipeWire runtime directory is unavailable")?;
        PathBuf::from(runtime).join(remote)
    };
    let parent = path
        .parent()
        .ok_or("Bridge remote has no parent directory")?;
    let name = path.file_name().ok_or("Bridge remote has no socket name")?;
    std::fs::canonicalize(parent)
        .map(|parent| parent.join(name))
        .map_err(|error| format!("Bridge remote directory is unavailable: {error}"))
}

fn select_record(
    entries: &[DiscoveryEntry],
    label: &str,
    remote: &Path,
) -> Result<SessionRecord, String> {
    let mut matches = entries
        .iter()
        .filter_map(|entry| entry.record.as_ref())
        .filter(|record| record.label == label && Path::new(&record.remote) == remote);
    let record = matches
        .next()
        .ok_or("No configured session on the bridge observation remote")?;
    if matches.next().is_some() {
        return Err(
            "Configured session label is ambiguous on the bridge observation remote".into(),
        );
    }
    record.validate()?;
    Ok(record.clone())
}

fn observe(
    remote: &str,
    label: &str,
    expected: Option<&SessionRecord>,
    snapshot: &Mutex<InstrumentSnapshot>,
    stop: &AtomicBool,
) -> Result<(), String> {
    let remote = absolute_remote(remote)?;
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR is required")?;
    let entries = discovery::list_sessions(Path::new(&runtime))?;
    let record = if let Some(expected) = expected {
        if expected.label != label
            || Path::new(&expected.remote) != remote
            || !entries
                .iter()
                .any(|entry| entry.record.as_ref() == Some(expected))
        {
            return Err("Selected instrument session identity changed".into());
        }
        expected.clone()
    } else {
        select_record(&entries, label, &remote)?
    };
    if stop.load(Ordering::Acquire) {
        return Ok(());
    }
    // Selection Status consumes the same owner token as the browser control
    // worker. Hold admission only through verification, then observe health.
    let deadline = Instant::now() + SELECTION_TIMEOUT;
    let mut connection = {
        let _permit = crate::rtc_adapter::OperationPermit::wait(
            crate::rtc::operation_admission(),
            deadline,
            || stop.load(Ordering::Acquire),
        )?;
        select_direct_session(&record, deadline).map_err(|entry| entry.detail)?
    };
    if stop.load(Ordering::Acquire) {
        return Ok(());
    }
    // Drain ready events before exposing bytes. The same health check retires
    // this exact binding on metadata change, owner removal, or native failure.
    connection.poll_health()?;
    let definition = connection
        .instrument_definition()
        .ok_or("The verified RTC endpoint has no instrument definition")??;
    let status = &connection.selected.status;
    *snapshot.lock().expect("instrument snapshot mutex") = InstrumentSnapshot {
        generation: 1,
        session: Some(InstrumentSession {
            label: connection.selected.record.label.clone(),
            session_id: status.session_id.clone(),
            owner_pid: status.owner_pid,
            incarnation: status.incarnation,
            remote: status.remote.clone(),
            node_name: status.node_name.clone(),
            global_id: status.global_id,
            object_serial: status.object_serial,
            query_token: status.query_token,
            profile: status.profile.clone(),
        }),
        json: Some(definition.exact_json().into()),
        sha256: Some(definition.sha256().into()),
        error: None,
    };
    while !stop.load(Ordering::Acquire) {
        thread::sleep(POLL_INTERVAL);
        connection.poll_health()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_rtc::session::discovery::Verification;

    fn record(label: &str, remote: &str) -> DiscoveryEntry {
        DiscoveryEntry::new(
            Some(SessionRecord {
                label: label.into(),
                session_id: "f01e93dc-89ab-4d72-a4c8-cb534bd70214".into(),
                owner_pid: 123,
                incarnation: 1,
                remote: remote.into(),
                node_name: "session".into(),
            }),
            Verification::Unverified,
            "hint",
        )
    }

    #[test]
    fn selection_requires_exact_label_and_remote_and_rejects_ambiguity() {
        let right = record("configured", "/runtime/right");
        let wrong_remote = record("configured", "/other/right");
        let wrong_label = record("other", "/runtime/right");
        let remote = Path::new("/runtime/right");
        assert!(
            select_record(
                &[wrong_remote.clone(), wrong_label.clone()],
                "configured",
                remote
            )
            .is_err()
        );
        assert_eq!(
            select_record(
                &[wrong_remote, wrong_label, right.clone()],
                "configured",
                remote
            )
            .unwrap(),
            right.record.clone().unwrap()
        );
        assert!(select_record(&[right.clone(), right], "configured", remote).is_err());
    }

    #[test]
    fn absent_configuration_does_not_select_or_start_native_observation() {
        let observer = InstrumentObserver::start("not-a-remote".into(), None).unwrap();
        let snapshot = observer.snapshot();
        assert!(snapshot.session.is_none());
        assert!(snapshot.json.is_none());
        assert!(snapshot.error.unwrap().contains("does not select"));
    }

    #[test]
    fn retirement_revokes_all_identity_and_scientific_bytes_and_advances_generation() {
        let mut snapshot = InstrumentSnapshot {
            generation: 9,
            session: None,
            json: Some("old".into()),
            sha256: Some("old".into()),
            error: None,
        };
        retire(&mut snapshot, "Native instrument metadata changed".into());
        assert_eq!(snapshot.generation, 10);
        assert!(snapshot.session.is_none());
        assert!(snapshot.json.is_none());
        assert!(snapshot.sha256.is_none());
        assert_eq!(
            snapshot.error.as_deref(),
            Some("Native instrument metadata changed")
        );
    }
}
