//! Mutations use the SAME worker that publishes this events socket's metadata.
//! Shared numeric counters from independent native connections are never compared.
use crate::{
    native_adapter,
    pipewire_worker::{ConnectionStatus, PipeWireWorker},
};
#[cfg(test)]
pub use pipewireao_gui::engineering::FULL_PROTOCOL;
use pipewireao_gui::{
    client::{AdapterRequest, ConnectionGeneration, LocalRequestId, NodeIdentity, RequestStage},
    engineering::{Event, Request},
};
use std::{sync::Arc, time::Instant};

struct Pending {
    id: u64,
    request: LocalRequestId,
    source: NodeIdentity,
    property: Option<(
        u64,
        u64,
        u64,
        pipewireao_gui::client::PropInfoSnapshot,
        pipewireao_gui::client::PropertyValue,
    )>,
    submitted: bool,
    deadline: Instant,
    // The worker holds the other owner through its readback or barrier.
    // Drop the final owner here before returning a successful completion.
    admission: Arc<crate::rtc_adapter::OperationPermit>,
}
/// One events connection, disabled until its own explicit Enable acknowledgement.
pub struct EngineeringSession {
    allowed: bool,
    enabled: bool,
    generation: Option<u64>,
    last_id: u64,
    pending: Option<Pending>,
    needs_teardown: bool,
}
impl EngineeringSession {
    pub fn new(allowed: bool) -> Self {
        Self {
            allowed,
            enabled: false,
            generation: None,
            last_id: 0,
            pending: None,
            needs_teardown: false,
        }
    }
    pub(crate) fn allowed(&self) -> bool {
        self.allowed
    }

    pub(crate) fn has_pending_request(&self) -> bool {
        self.pending.is_some()
    }

    /// The server must deliver final outcomes, then drop/join the exact native
    /// worker. Uncertain admission is never released while that worker is alive.
    pub fn needs_teardown(&self) -> bool {
        self.needs_teardown
    }
    pub fn request(
        &mut self,
        worker: &PipeWireWorker,
        generation: u64,
        id: u64,
        request: Request,
    ) -> Result<Option<Event>, String> {
        pipewireao_gui::engineering::validate_request(&request)?;
        let snapshot = worker.snapshot();
        if self.needs_teardown {
            return Err("Engineering native connection is retiring".into());
        }
        if !self.allowed {
            return Err("Engineering controls require full host opt-in".into());
        }
        if generation != snapshot.generation
            || self.generation.is_some_and(|current| current != generation)
            || snapshot.connection_status != ConnectionStatus::Connected
        {
            self.enabled = false;
            return Err("Engineering connection identity changed".into());
        }
        if id == 0 || id <= self.last_id {
            return Err("Engineering request correlation is stale".into());
        }
        self.last_id = id;
        self.generation = Some(generation);
        if self.pending.is_some() {
            return Err("Engineering request is pending".into());
        }
        if let Request::Enable(enabled) = request {
            self.enabled = enabled;
            return Ok(Some(Event::Enabled(enabled)));
        }
        if !self.enabled {
            return Err("Direct engineering access is disabled".into());
        }
        let identity = |node: u32, serial: u64| {
            NodeIdentity::with_object_serial(
                ConnectionGeneration(generation),
                u64::from(node),
                Some(serial),
            )
        };
        let native = match request {
            Request::SetProperty {
                request,
                node,
                serial,
                info_revision,
                props_revision,
                key,
                value,
            } => {
                let source = identity(node, serial);
                let info = native_adapter::engineering_property_info(
                    &snapshot,
                    source,
                    info_revision,
                    props_revision,
                    &key,
                )?;
                AdapterRequest::SetProperty {
                    request,
                    source,
                    prop_info_revision: info_revision,
                    base_props_revision: props_revision,
                    info: Box::new(info),
                    value,
                }
            }
            Request::SourceCommand {
                request,
                node,
                serial,
                command,
            } => AdapterRequest::InvokeSourceCommand {
                request,
                source: identity(node, serial),
                command,
            },
            Request::Enable(_) => unreachable!(),
        };
        let local = native
            .request_id()
            .ok_or("Engineering request identity missing")?;
        let permit = Arc::new(crate::rtc::reserve_operation()?);
        let source = match &native {
            AdapterRequest::SetProperty { source, .. }
            | AdapterRequest::InvokeSourceCommand { source, .. } => *source,
            _ => unreachable!(),
        };
        let property = match &native {
            AdapterRequest::SetProperty {
                base_props_revision,
                prop_info_revision,
                info,
                value,
                ..
            } => Some((
                *base_props_revision,
                snapshot
                    .nodes
                    .iter()
                    .find(|node| u64::from(node.id) == source.object_id)
                    .map_or(0, |node| node.property_error_revision),
                *prop_info_revision,
                *info.clone(),
                value.clone(),
            )),
            _ => None,
        };
        let admission = Arc::clone(&permit);
        native_adapter::submit_engineering(worker, native, Some(permit))?;
        self.pending = Some(Pending {
            id,
            request: local,
            source,
            property,
            submitted: false,
            deadline: Instant::now() + crate::rtc_adapter::REQUEST_TIMEOUT,
            admission,
        });
        Ok(None)
    }
    /// Drain only native submission outcomes. Complete Props observations remain
    /// authoritative for value readback; Submitted never establishes adoption.
    pub fn poll(&mut self, worker: &PipeWireWorker) -> Vec<(u64, Event)> {
        let snapshot = worker.snapshot();
        let mut events = Vec::new();
        if !self.allowed || self.generation.is_none() {
            return events;
        }
        if self.needs_teardown {
            return events;
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| Instant::now() >= pending.deadline)
        {
            self.enabled = false;
            self.needs_teardown = true;
            let pending = self.pending.take().unwrap();
            return vec![(
                pending.id,
                Event::Stage {
                    request: pending.request,
                    stage: RequestStage::Indeterminate {
                        reason: "Engineering native readback/barrier deadline expired; not retried"
                            .into(),
                    },
                },
            )];
        }
        if snapshot.connection_status != ConnectionStatus::Connected
            || self
                .generation
                .is_some_and(|generation| generation != snapshot.generation)
        {
            self.enabled = false;
            self.needs_teardown = true;
            if let Some(pending) = self.pending.take() {
                events.push((
                    pending.id,
                    Event::Stage {
                        request: pending.request,
                        stage: RequestStage::Indeterminate {
                            reason: "Native engineering connection was lost; not retried".into(),
                        },
                    },
                ));
            }
            return events;
        }
        for result in worker.request_results() {
            if let Some(mut pending) = self.pending.take() {
                if pending.request != result.request {
                    self.pending = Some(pending);
                    continue;
                }
                let stage = match result.result {
                    Ok(()) => RequestStage::Submitted,
                    Err(reason) => RequestStage::Rejected { reason },
                };
                if matches!(stage, RequestStage::Submitted) {
                    pending.submitted = true;
                    if pending.property.is_some() {
                        events.push((
                            pending.id,
                            Event::Stage {
                                request: pending.request,
                                stage,
                            },
                        ));
                    }
                    self.pending = Some(pending);
                } else {
                    events.push((
                        pending.id,
                        Event::Stage {
                            request: pending.request,
                            stage,
                        },
                    ));
                }
            }
        }
        if self.pending.as_mut().is_some_and(|pending| {
            pending.submitted
                && pending.property.is_none()
                && Arc::get_mut(&mut pending.admission).is_some()
        }) {
            let pending = self.pending.take().unwrap();
            events.push((
                pending.id,
                Event::Stage {
                    request: pending.request,
                    stage: RequestStage::Submitted,
                },
            ));
        }
        if let Some(pending) = &mut self.pending
            && pending.submitted
            && let Some((base, error_revision, info_revision, info, expected)) = &pending.property
        {
            let current = snapshot.nodes.iter().find(|node| {
                u64::from(node.id) == pending.source.object_id
                    && node.object_serial == pending.source.object_serial
            });
            let stage = match current {
                None => Some(RequestStage::Indeterminate {
                    reason: "Engineering source disappeared after submission; not retried".into(),
                }),
                Some(node)
                    if node.property_error_revision != *error_revision
                        || node.prop_info_revision != *info_revision
                        || node.property_error.is_some() =>
                {
                    Some(RequestStage::Indeterminate {
                        reason: "Native property observation failed after submission; not retried"
                            .into(),
                    })
                }
                Some(node) if node.props_revision > *base => {
                    let mut values = std::collections::BTreeMap::new();
                    let parsed = node.props.iter().try_for_each(|(_, bytes)| {
                        for (key, value) in
                            crate::native_property::parse_props(bytes, std::slice::from_ref(info))?
                        {
                            if values.insert(key, value).is_some() {
                                return Err("Duplicate native property observation".into());
                            }
                        }
                        Ok::<(), String>(())
                    });
                    match parsed {
                        Ok(()) if Arc::get_mut(&mut pending.admission).is_none() => None,
                        Ok(()) => Some(RequestStage::ObservedAfterSubmission {
                            matches_requested: values.get(&info.key) == Some(expected),
                        }),
                        Err(reason) => Some(RequestStage::Indeterminate { reason }),
                    }
                }
                _ => None,
            };
            if let Some(stage) = stage {
                let pending = self.pending.take().unwrap();
                if matches!(stage, RequestStage::Indeterminate { .. }) {
                    self.enabled = false;
                    self.needs_teardown = true;
                }
                events.push((
                    pending.id,
                    Event::Stage {
                        request: pending.request,
                        stage,
                    },
                ));
            }
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restricted_and_disabled_profiles_reject_before_native_submission() {
        let worker = PipeWireWorker::for_test_snapshot(crate::pipewire_worker::GraphSnapshot {
            generation: 7,
            connection_status: ConnectionStatus::Connected,
            ..Default::default()
        });
        let mut restricted = EngineeringSession::new(false);
        assert!(
            restricted
                .request(&worker, 7, 1, Request::Enable(true))
                .unwrap_err()
                .contains("host opt-in")
        );
        let mut full = EngineeringSession::new(true);
        assert!(
            full.request(
                &worker,
                7,
                1,
                Request::SourceCommand {
                    request: LocalRequestId(1),
                    node: 3,
                    serial: 9,
                    command: pipewireao_gui::client::SourceCommand::StartAcquisition
                }
            )
            .unwrap_err()
            .contains("disabled")
        );
        assert!(matches!(
            full.request(&worker, 7, 2, Request::Enable(true)).unwrap(),
            Some(Event::Enabled(true))
        ));
        assert!(full.request(&worker, 8, 3, Request::Enable(true)).is_err());
        assert!(!full.enabled);
    }
}

#[cfg(test)]
mod lifetime_tests {
    use super::*;
    use crate::pipewire_worker::{GraphSnapshot, NodeSnapshot};
    use pipewireao_gui::client::{
        PropInfoSnapshot, PropertyKey, PropertyRole, PropertyShape, PropertyValue,
    };
    use std::{
        sync::atomic::{AtomicBool, Ordering},
        time::Duration,
    };
    fn source() -> NodeIdentity {
        NodeIdentity::with_object_serial(ConnectionGeneration(7), 3, Some(9))
    }
    fn worker(nodes: Vec<NodeSnapshot>) -> PipeWireWorker {
        PipeWireWorker::for_test_snapshot(GraphSnapshot {
            generation: 7,
            connection_status: ConnectionStatus::Connected,
            nodes,
            ..Default::default()
        })
    }
    fn node() -> NodeSnapshot {
        NodeSnapshot {
            id: 3,
            object_serial: Some(9),
            prop_info_revision: 4,
            props_revision: 5,
            ..Default::default()
        }
    }
    fn pending_property() -> Pending {
        Pending {
            id: 1,
            request: LocalRequestId(11),
            source: source(),
            property: Some((
                5,
                0,
                4,
                PropInfoSnapshot {
                    key: PropertyKey::Name("gain".into()),
                    name: "gain".into(),
                    display_name: None,
                    description: None,
                    group: None,
                    visibility: None,
                    shape: PropertyShape::Boolean { default: false },
                    writable: true,
                    role: PropertyRole::Value,
                },
                PropertyValue::Boolean(true),
            )),
            submitted: true,
            deadline: Instant::now() + Duration::from_secs(30),
            admission: Arc::new(
                crate::rtc_adapter::OperationPermit::reserve(Arc::new(AtomicBool::new(false)))
                    .unwrap(),
            ),
        }
    }
    fn session(pending: Pending) -> EngineeringSession {
        let mut session = EngineeringSession::new(true);
        session.enabled = true;
        session.generation = Some(7);
        session.pending = Some(pending);
        session
    }
    #[test]
    fn terminal_native_uncertainty_requires_worker_teardown() {
        for nodes in [
            vec![],
            vec![NodeSnapshot {
                property_error: Some("owner rejected".into()),
                property_error_revision: 1,
                ..node()
            }],
            vec![NodeSnapshot {
                prop_info_revision: 5,
                ..node()
            }],
        ] {
            let worker = worker(nodes);
            let mut session = session(pending_property());
            let events = session.poll(&worker);
            assert!(matches!(
                events.as_slice(),
                [(
                    _,
                    Event::Stage {
                        stage: RequestStage::Indeterminate { .. },
                        ..
                    }
                )]
            ));
            assert!(session.needs_teardown());
            assert!(!session.enabled);
        }
    }
    #[test]
    fn stalled_readback_deadline_retires_connection_without_releasing_native_admission() {
        let worker = worker(vec![node()]);
        let busy = Arc::new(AtomicBool::new(false));
        let native =
            Arc::new(crate::rtc_adapter::OperationPermit::reserve(Arc::clone(&busy)).unwrap());
        let mut pending = pending_property();
        pending.admission = Arc::clone(&native);
        let mut session = session(pending);
        assert!(session.poll(&worker).is_empty());
        assert!(!session.needs_teardown());
        session.pending.as_mut().unwrap().deadline = Instant::now() - Duration::from_secs(1);
        assert!(matches!(
            session.poll(&worker).as_slice(),
            [(
                _,
                Event::Stage {
                    stage: RequestStage::Indeterminate { .. },
                    ..
                }
            )]
        ));
        assert!(session.needs_teardown());
        assert!(busy.load(Ordering::Acquire));
        drop(session);
        assert!(
            busy.load(Ordering::Acquire),
            "socket-side state cannot release a native-owned permit"
        );
        drop(native);
        assert!(!busy.load(Ordering::Acquire));
    }
    #[test]
    fn property_readback_waits_for_native_admission_before_releasing_the_next_edit() {
        let worker = worker(vec![NodeSnapshot {
            props_revision: 6,
            ..node()
        }]);
        let busy = Arc::new(AtomicBool::new(false));
        let native =
            Arc::new(crate::rtc_adapter::OperationPermit::reserve(Arc::clone(&busy)).unwrap());
        let mut pending = pending_property();
        pending.admission = Arc::clone(&native);
        let mut session = session(pending);

        // Registry publication can precede the worker's permit retirement timer.
        assert!(session.poll(&worker).is_empty());
        assert!(session.has_pending_request());
        drop(native);
        assert!(matches!(
            session.poll(&worker).as_slice(),
            [(
                _,
                Event::Stage {
                    stage: RequestStage::ObservedAfterSubmission { .. },
                    ..
                }
            )]
        ));
        assert!(!session.has_pending_request());
        let _next = crate::rtc_adapter::OperationPermit::reserve(busy).unwrap();
    }

    #[test]
    fn source_command_submission_waits_for_native_barrier_retention_to_end() {
        let worker = worker(vec![node()]);
        let busy = Arc::new(AtomicBool::new(false));
        let native =
            Arc::new(crate::rtc_adapter::OperationPermit::reserve(Arc::clone(&busy)).unwrap());
        let mut pending = pending_property();
        pending.property = None;
        pending.admission = Arc::clone(&native);
        let mut session = session(pending);
        assert!(session.poll(&worker).is_empty());
        assert!(session.pending.is_some());
        drop(native);
        assert!(matches!(
            session.poll(&worker).as_slice(),
            [(
                _,
                Event::Stage {
                    stage: RequestStage::Submitted,
                    ..
                }
            )]
        ));
        assert!(!session.needs_teardown());
        assert!(session.pending.is_none());
    }
}
