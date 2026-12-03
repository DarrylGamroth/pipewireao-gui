//! Host-owned session candidates and immutable browser attachment contexts.
//! Native discovery remains a hint. Exact retained RTC selection supplies proof.

use crate::{
    configuration::Configuration,
    native_rtc::session::{
        client::select_direct_session,
        discovery::{self, DiscoveryEntry, SessionRecord},
        transport::Binding,
    },
};
use pipewireao_gui::{
    operator_view::{self, ConfigLimits, OperatorViewDocument},
    rtc::RtcSessionRecord,
    session_bridge::{
        self, Action, Choice, ChoiceId, Event, Request, Response, Selected, SessionHint,
    },
};
use std::{
    collections::HashMap,
    fs::File,
    io::Read,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

const MAX_ATTACHMENTS: usize = 64;
const MAX_CONNECTIONS: usize = 16;
static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static CONNECTIONS: AtomicUsize = AtomicUsize::new(0);

fn next_id() -> Result<u64, String> {
    NEXT_ID
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .map_err(|_| "Session identities exhausted".into())
}

#[derive(Clone, Eq, PartialEq)]
enum Candidate {
    Standalone,
    Session(SessionRecord),
}

struct Registry {
    choices: Vec<(ChoiceId, Candidate)>,
    attachments: HashMap<String, (u64, Arc<SessionTarget>)>,
}

/// Immutable target retained by each socket/configuration context using it.
pub(super) struct SessionTarget {
    remote: String,
    record: Option<RtcSessionRecord>,
    configuration: Arc<Configuration>,
    choice_id: ChoiceId,
}
impl SessionTarget {
    pub(super) fn remote(&self) -> &str {
        &self.remote
    }
    pub(super) fn record(&self) -> Option<&RtcSessionRecord> {
        self.record.as_ref()
    }
    pub(super) fn document(&self) -> &OperatorViewDocument {
        &self.configuration.document
    }
    pub(super) fn configuration(&self) -> &Configuration {
        &self.configuration
    }
}

/// One host broker. Choosing never mutates the configured/default attachment.
pub(super) struct SessionBroker {
    runtime: Option<PathBuf>,
    configured_remote: String,
    configuration: Arc<Configuration>,
    registry: Mutex<Registry>,
}
impl SessionBroker {
    pub(super) fn new(remote: String, configuration: Configuration) -> Result<Arc<Self>, String> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        let remote = super::instrument::absolute_remote(&remote)?
            .to_str()
            .ok_or("Bridge remote is not UTF-8")?
            .to_owned();
        Self::at(runtime, remote, configuration)
    }
    fn at(
        runtime: Option<PathBuf>,
        configured_remote: String,
        configuration: Configuration,
    ) -> Result<Arc<Self>, String> {
        operator_view::validate(&configuration.document, limits()).map_err(|e| e.to_string())?;
        Ok(Arc::new(Self {
            runtime,
            configured_remote,
            configuration: Arc::new(configuration),
            registry: Mutex::new(Registry {
                choices: vec![(next_id()?, Candidate::Standalone)],
                attachments: HashMap::new(),
            }),
        }))
    }

    fn discover(&self) -> Result<Vec<DiscoveryEntry>, String> {
        let runtime = self
            .runtime
            .as_deref()
            .ok_or("RTC discovery runtime is unavailable")?;
        discovery::list_sessions(runtime)
    }

    pub(super) fn refresh(&self) -> Result<Event, String> {
        match self.discover() {
            Ok(entries) => self.advertise(entries, None),
            // Standalone observation remains available even without a usable
            // discovery directory; no malformed hint becomes a candidate.
            Err(error) => self.advertise(Vec::new(), Some(bounded(&error))),
        }
    }
    fn advertise(
        &self,
        entries: Vec<DiscoveryEntry>,
        error: Option<String>,
    ) -> Result<Event, String> {
        if entries.len() > discovery::MAX_ENTRIES {
            return Err("Native discovery choice limit exceeded".into());
        }
        let mut registry = self
            .registry
            .lock()
            .map_err(|_| "Session registry unavailable")?;
        let previous = std::mem::take(&mut registry.choices);
        let mut choices = Vec::with_capacity(entries.len() + 1);
        let mut native = Vec::with_capacity(entries.len() + 1);
        for candidate in std::iter::once((Candidate::Standalone, String::new())).chain(
            entries.iter().filter_map(|entry| {
                entry
                    .record
                    .as_ref()
                    .map(|record| (Candidate::Session(record.clone()), entry.detail.clone()))
            }),
        ) {
            let id = previous
                .iter()
                .find(|(_, old)| *old == candidate.0)
                .map(|(id, _)| *id)
                .map(Ok)
                .unwrap_or_else(next_id)?;
            match &candidate.0 {
                Candidate::Standalone => choices.push(Choice::Standalone {
                    id,
                    label: "Configured PipeWire remote".into(),
                }),
                Candidate::Session(record) => {
                    record.validate()?;
                    choices.push(Choice::Session {
                        id,
                        hint: hint(record),
                        detail: bounded(&candidate.1),
                    });
                }
            }
            native.push((id, candidate.0));
        }
        choices.extend(
            entries
                .into_iter()
                .filter(|entry| entry.record.is_none())
                .map(|entry| Choice::Malformed {
                    detail: bounded(&entry.detail),
                }),
        );
        registry.choices = native;
        Ok(Event::Choices { choices, error })
    }

    fn target(
        &self,
        choice_id: ChoiceId,
        current_attachment: Option<&str>,
        verify: impl FnOnce(&SessionRecord) -> Result<(), String>,
    ) -> Result<SessionTarget, String> {
        let candidate = self
            .registry
            .lock()
            .map_err(|_| "Session registry unavailable")?
            .choices
            .iter()
            .find(|(id, _)| *id == choice_id)
            .map(|(_, candidate)| candidate.clone())
            .ok_or("Unknown or retired session choice")?;
        let (remote, record) = match candidate {
            Candidate::Standalone => (self.configured_remote.clone(), None),
            Candidate::Session(record) => {
                verify(&record)?;
                (record.remote.clone(), Some(dto(&record)))
            }
        };
        let configuration = match current_attachment {
            Some(id) => Arc::clone(&self.resolve(id)?.configuration),
            None => Arc::clone(&self.configuration),
        };
        Ok(SessionTarget {
            remote,
            record,
            configuration,
            choice_id,
        })
    }

    fn select(
        &self,
        choice_id: ChoiceId,
        current_attachment: Option<&str>,
    ) -> Result<Selected, String> {
        let target = self.target(choice_id, current_attachment, |record| {
            // Selection is read-only and shares admission with the RTC and engineering
            // paths. The WebSocket driver runs the request off its event loop.
            let deadline = Instant::now() + Duration::from_secs(5);
            let _permit = crate::rtc_adapter::OperationPermit::wait(
                crate::rtc::operation_admission(),
                deadline,
                || false,
            )?;
            select_direct_session(record, deadline)
                .map(drop)
                .map_err(|entry| entry.detail)
        })?;
        self.insert(target)
    }

    fn insert(&self, target: SessionTarget) -> Result<Selected, String> {
        let sequence = next_id()?;
        let mut entropy = [0; 16];
        File::open("/dev/urandom")
            .and_then(|mut file| file.read_exact(&mut entropy))
            .map_err(|e| format!("Cannot create session attachment: {e}"))?;
        let attachment = format!(
            "{}{:016x}",
            entropy
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>(),
            sequence
        );
        let selection = Selected {
            choice_id: target.choice_id,
            attachment: attachment.clone(),
            session: target.record.as_ref().map(|r| SessionHint {
                label: r.label.clone(),
                session_id: r.session_id.clone(),
                owner_pid: r.owner_pid,
                incarnation: r.incarnation,
                node_name: r.node_name.clone(),
            }),
        };
        let mut registry = self
            .registry
            .lock()
            .map_err(|_| "Session registry unavailable")?;
        if registry.attachments.len() >= MAX_ATTACHMENTS {
            let oldest = registry
                .attachments
                .iter()
                .filter(|(_, (_, target))| Arc::strong_count(target) == 1)
                .min_by_key(|(_, (sequence, _))| *sequence)
                .map(|(id, _)| id.clone());
            if let Some(id) = oldest {
                registry.attachments.remove(&id);
            } else {
                return Err(
                    "Session attachment limit reached; disconnect an unused attachment".into(),
                );
            }
        }
        registry
            .attachments
            .insert(attachment, (sequence, Arc::new(target)));
        Ok(selection)
    }

    pub(super) fn resolve(&self, attachment: &str) -> Result<Arc<SessionTarget>, String> {
        session_bridge::validate_attachment(attachment)?;
        self.registry
            .lock()
            .map_err(|_| "Session registry unavailable")?
            .attachments
            .get(attachment)
            .map(|(_, target)| Arc::clone(target))
            .ok_or_else(|| "Unknown or retired session attachment".into())
    }
    pub(super) fn release(&self, attachment: &str) -> Result<(), String> {
        session_bridge::validate_attachment(attachment)?;
        self.registry
            .lock()
            .map_err(|_| "Session registry unavailable")?
            .attachments
            .remove(attachment)
            .ok_or("Unknown or retired session attachment")?;
        Ok(())
    }

    /// Validate browser-supplied resource contents without opening their declared
    /// paths; an entirely new immutable context owns the admitted configuration.
    pub(super) fn configure_target(
        &self,
        attachment: &str,
        text: String,
        catalogs: Vec<String>,
    ) -> Result<Selected, String> {
        session_bridge::validate_configuration(&text, &catalogs)?;
        let current = self.resolve(attachment)?;
        let document = operator_view::parse_and_validate_with_colormaps(&text, &catalogs, limits())
            .map_err(|e| e.to_string())?;
        self.insert(SessionTarget {
            remote: current.remote.clone(),
            record: current.record.clone(),
            choice_id: current.choice_id,
            configuration: Arc::new(Configuration {
                text: text.into_bytes(),
                colormaps: catalogs.into_iter().map(String::into_bytes).collect(),
                document,
            }),
        })
    }

    /// Only native ManagementSession::lookup_reconnect may supply these owner
    /// receipt values. Browser requests never supply a locator or native path.
    pub(super) fn reconnect(
        &self,
        locator: &str,
        expected_uuid: &str,
        current_attachment: Option<&str>,
    ) -> Result<Selected, String> {
        if locator.len() > 4096 || expected_uuid.len() != 36 {
            return Err("Invalid owner reconnect receipt".into());
        }
        let binding = Binding::from_locator(Path::new(locator))?;
        if binding.expected_uuid.as_deref() != Some(expected_uuid) {
            return Err(
                "Replacement locator differs from the completed deployment identity".into(),
            );
        }
        let entries = self.discover()?;
        let mut matches = entries
            .iter()
            .filter_map(|entry| entry.record.as_ref())
            .filter(|record| {
                record.session_id == expected_uuid
                    && record.remote == binding.remote
                    && record.node_name == binding.node
                    && record.owner_pid == binding.owner_pid
                    && record.incarnation == binding.instance
            });
        let record = matches
            .next()
            .ok_or("Replacement session is not advertised with the exact owner receipt identity")?
            .clone();
        if matches.next().is_some() {
            return Err("Replacement session identity is ambiguous".into());
        }
        record.validate()?;
        let configuration = match current_attachment {
            Some(id) => Arc::clone(&self.resolve(id)?.configuration),
            None => Arc::clone(&self.configuration),
        };
        self.insert(SessionTarget {
            remote: record.remote.clone(),
            record: Some(dto(&record)),
            choice_id: next_id()?,
            configuration,
        })
    }
}

/// One bounded, correlated browser discovery channel.
pub(super) struct SessionConnection {
    broker: Arc<SessionBroker>,
    generation: u64,
    last_id: u64,
}
impl SessionConnection {
    pub(super) fn new(broker: Arc<SessionBroker>) -> Result<Self, String> {
        CONNECTIONS
            .try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                (count < MAX_CONNECTIONS).then_some(count + 1)
            })
            .map_err(|_| "Session browser connection limit reached")?;
        match next_id() {
            Ok(generation) => Ok(Self {
                broker,
                generation,
                last_id: 0,
            }),
            Err(error) => {
                CONNECTIONS.fetch_sub(1, Ordering::AcqRel);
                Err(error)
            }
        }
    }
    pub(super) fn hello(&self) -> Response {
        Response {
            generation: self.generation,
            id: 0,
            event: Event::Ready,
        }
    }
    pub(super) fn generation(&self) -> u64 {
        self.generation
    }
    pub(super) fn request(&mut self, request: Request) -> Result<Response, String> {
        if request.generation != self.generation || request.id == 0 || request.id <= self.last_id {
            return Err("Stale session request identity".into());
        }
        self.last_id = request.id;
        let event = match request.action {
            Action::Refresh => self.broker.refresh()?,
            Action::Select {
                choice_id,
                current_attachment,
            } => Event::Selected {
                selection: self
                    .broker
                    .select(choice_id, current_attachment.as_deref())?,
            },
            Action::Release { attachment } => {
                self.broker.release(&attachment)?;
                Event::Released { attachment }
            }
            Action::Configure {
                attachment,
                text,
                catalogs,
            } => Event::Selected {
                selection: self.broker.configure_target(&attachment, text, catalogs)?,
            },
        };
        Ok(Response {
            generation: self.generation,
            id: request.id,
            event,
        })
    }
}
impl Drop for SessionConnection {
    fn drop(&mut self) {
        CONNECTIONS.fetch_sub(1, Ordering::AcqRel);
    }
}

fn limits() -> ConfigLimits {
    ConfigLimits {
        max_views: NonZeroUsize::new(64).unwrap(),
        max_identifier_bytes: NonZeroUsize::new(96).unwrap(),
        max_title_bytes: NonZeroUsize::new(160).unwrap(),
    }
}
fn bounded(detail: &str) -> String {
    DiscoveryEntry::new(None, discovery::Verification::Malformed, detail).detail
}
fn hint(record: &SessionRecord) -> SessionHint {
    SessionHint {
        label: record.label.clone(),
        session_id: record.session_id.clone(),
        owner_pid: record.owner_pid,
        incarnation: record.incarnation,
        node_name: record.node_name.clone(),
    }
}
fn dto(record: &SessionRecord) -> RtcSessionRecord {
    RtcSessionRecord {
        label: record.label.clone(),
        session_id: record.session_id.clone(),
        owner_pid: record.owner_pid,
        incarnation: record.incarnation,
        remote: record.remote.clone(),
        node_name: record.node_name.clone(),
    }
}

#[cfg(test)]
mod tests;
