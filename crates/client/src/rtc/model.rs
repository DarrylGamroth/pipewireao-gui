use super::*;

const OUTCOME_HISTORY_LIMIT: usize = 8;
const QUERY_CACHE_LIMIT: usize = 16;

#[derive(Default)]
pub struct RtcModel {
    snapshot: RtcSnapshot,
    next_id: u64,
}

impl RtcModel {
    pub fn new() -> Self {
        Self::default()
    }
    /// An owned snapshot that can outlive the next model update.
    pub fn snapshot(&self) -> RtcSnapshot {
        self.snapshot.clone()
    }

    /// Read the current state without copying property maps or request history.
    pub fn snapshot_ref(&self) -> &RtcSnapshot {
        &self.snapshot
    }

    /// Begin a new connection generation. A pending mutation becomes unknown.
    pub fn connect(&mut self) -> u64 {
        self.connect_generation(self.snapshot.generation.wrapping_add(1))
    }

    /// Bind a host-assigned connection generation, retiring pending requests.
    /// The caller must assign a distinct generation for each new connection.
    pub fn connect_generation(&mut self, generation: u64) -> u64 {
        self.disconnect();
        self.snapshot.generation = generation;
        self.snapshot.connected = true;
        generation
    }

    /// Forget observations and resolve any pending request conservatively.
    pub fn disconnect(&mut self) {
        self.disconnect_with_detail("connection ended before a validated reply");
    }

    fn disconnect_with_detail(&mut self, detail: &str) {
        if let Some(request) = self.snapshot.pending.take() {
            self.set_last(RtcLastOutcome::Unknown {
                request,
                detail: detail.into(),
            });
        }
        self.snapshot.pending_observation = false;
        self.snapshot.connected = false;
        self.snapshot.fresh_status = false;
        self.clear_observations();
    }

    fn clear_observations(&mut self) {
        self.snapshot.session_id = None;
        self.snapshot.state = None;
        self.snapshot.status = None;
        self.snapshot.groups = None;
        self.snapshot.properties.clear();
        self.snapshot.property_generations.clear();
        self.snapshot.parameter_generations.clear();
    }

    /// Admit one request. Mutations require a fresh direct-session status for this generation.
    pub fn request(&mut self, command: RtcCommand) -> Result<RtcRequest, String> {
        self.request_with_origin(command, false)
    }

    /// Admit an automatic read without retaining successful replies in operator history.
    pub fn request_observation(&mut self, command: RtcCommand) -> Result<RtcRequest, String> {
        if command.is_mutation() {
            return Err("RTC observations must be read-only".into());
        }
        self.request_with_origin(command, true)
    }

    fn request_with_origin(
        &mut self,
        command: RtcCommand,
        observation: bool,
    ) -> Result<RtcRequest, String> {
        if !self.snapshot.connected {
            return Err("RTC endpoint is disconnected".into());
        }
        if self.snapshot.pending.is_some() {
            return Err("RTC request already pending".into());
        }
        if command.is_mutation()
            && (!self.snapshot.fresh_status || self.snapshot.session_id.is_none())
        {
            return Err("fresh RTC status is required before a mutation".into());
        }
        self.next_id = self.next_id.wrapping_add(1);
        let request = RtcRequest {
            id: format!("gui-{}-{}", self.snapshot.generation, self.next_id),
            generation: self.snapshot.generation,
            session_id: self.snapshot.session_id.clone(),
            command,
        };
        self.snapshot.pending = Some(request.clone());
        self.snapshot.pending_observation = observation;
        Ok(request)
    }

    pub fn apply(&mut self, event: RtcEvent) {
        let (generation, id) = match &event {
            RtcEvent::ConnectionLost { generation, detail } => {
                if *generation == self.snapshot.generation && self.snapshot.connected {
                    self.disconnect_with_detail(detail);
                }
                return;
            }
            RtcEvent::Reply { generation, reply } => (*generation, reply.id.as_str()),
            RtcEvent::Unknown { generation, id, .. } | RtcEvent::NotSent { generation, id, .. } => {
                (*generation, id.as_str())
            }
        };
        if generation != self.snapshot.generation || !self.snapshot.connected {
            return;
        }
        let Some(pending) = self.snapshot.pending.as_ref() else {
            return;
        };
        if pending.id != id {
            return;
        }
        let request = self.snapshot.pending.take().expect("pending checked");
        let observation = std::mem::take(&mut self.snapshot.pending_observation);
        match event {
            RtcEvent::ConnectionLost { .. } => (),
            RtcEvent::Unknown { detail, .. } => {
                self.snapshot.connected = false;
                self.snapshot.fresh_status = false;
                self.clear_observations();
                self.set_last(RtcLastOutcome::Unknown { request, detail });
            }
            RtcEvent::NotSent { detail, .. } => {
                self.snapshot.connected = false;
                self.snapshot.fresh_status = false;
                self.clear_observations();
                self.set_last(RtcLastOutcome::Rejected {
                    accepted: false,
                    request,
                    rejection: RtcRejection {
                        field: "control.before_send".into(),
                        message: detail,
                    },
                });
            }
            RtcEvent::Reply { reply, .. } => {
                if reply.accepted == Some(false) {
                    if let Err(rejection) = reply.response {
                        self.set_last(RtcLastOutcome::Rejected {
                            accepted: false,
                            request,
                            rejection,
                        });
                    }
                    return;
                }
                if reply.session_id.is_none() {
                    self.snapshot.fresh_status = false;
                    self.clear_observations();
                    self.set_last(RtcLastOutcome::Unknown {
                        request,
                        detail: "RTC reply omitted session identity".into(),
                    });
                    return;
                }
                if let Some(session_id) = &reply.session_id {
                    if self
                        .snapshot
                        .session_id
                        .as_ref()
                        .is_some_and(|old| old != session_id)
                    {
                        self.clear_observations();
                        self.snapshot.fresh_status = false;
                        self.snapshot.session_id = Some(session_id.clone());
                        self.snapshot.state = reply.state;
                        if request.command.is_mutation() {
                            self.set_last(RtcLastOutcome::Unknown {
                                request,
                                detail: "RTC session changed while a mutation was pending".into(),
                            });
                            return;
                        }
                    }
                    self.snapshot.session_id = Some(session_id.clone());
                }
                self.snapshot.state = reply.state;
                match reply.response {
                    Ok((outcome, result)) => {
                        if matches!(request.command, RtcCommand::Status)
                            && let RtcResult::Status {
                                lifecycle_state, ..
                            } = &result
                            && reply.state == Some(*lifecycle_state)
                            && self.snapshot.session_id.is_some()
                        {
                            self.snapshot.fresh_status = true;
                        }
                        self.record(&result);
                        if request.command.is_mutation() {
                            match &request.command {
                                RtcCommand::SessionStart
                                | RtcCommand::SessionStop
                                | RtcCommand::Reset
                                | RtcCommand::StartGroup { .. }
                                | RtcCommand::StopGroup { .. } => {
                                    self.snapshot.status = None;
                                    self.snapshot.groups = None;
                                    self.snapshot.fresh_status = false;
                                }
                                RtcCommand::PropertiesSet { graph, .. } => {
                                    self.snapshot.properties.remove(graph);
                                }
                                RtcCommand::Parameter { .. } => {}
                                _ => {}
                            }
                        }
                        let outcome = RtcLastOutcome::Accepted {
                            request,
                            outcome,
                            result,
                        };
                        if observation {
                            self.snapshot.last = Some(outcome);
                        } else {
                            self.set_last(outcome);
                        }
                    }
                    Err(rejection) => {
                        self.snapshot.fresh_status = false;
                        self.snapshot.status = None;
                        self.snapshot.groups = None;
                        self.set_last(RtcLastOutcome::Rejected {
                            accepted: reply.accepted.unwrap_or(false),
                            request,
                            rejection,
                        })
                    }
                }
            }
        }
    }

    fn set_last(&mut self, outcome: RtcLastOutcome) {
        self.snapshot.last = Some(outcome.clone());
        if self.snapshot.history.len() == OUTCOME_HISTORY_LIMIT {
            let successful_read = |outcome: &RtcLastOutcome| {
                matches!(outcome, RtcLastOutcome::Accepted { request, .. }
                    if !request.command.is_mutation())
            };
            self.snapshot.retired_outcomes = self.snapshot.retired_outcomes.saturating_add(1);
            if let Some(index) = self.snapshot.history.iter().position(successful_read) {
                self.snapshot.history.remove(index);
            } else if successful_read(&outcome) {
                // Background observations must not erase mutation or failure
                // evidence. The latest reply remains available to dispatchers.
                return;
            } else {
                self.snapshot.history.remove(0);
            }
        }
        self.snapshot.history.push(outcome);
    }

    fn record(&mut self, result: &RtcResult) {
        match result {
            RtcResult::Status { .. } => self.snapshot.status = Some(result.clone()),
            RtcResult::Groups(groups) => self.snapshot.groups = Some(groups.clone()),
            RtcResult::Properties { graph, values } => {
                insert_bounded(&mut self.snapshot.properties, graph.clone(), values.clone());
            }
            RtcResult::PropertyGeneration {
                graph,
                node,
                generation,
            } => {
                insert_bounded(
                    &mut self.snapshot.property_generations,
                    (graph.clone(), node.clone()),
                    *generation,
                );
            }
            RtcResult::ParameterGeneration {
                graph,
                node,
                generation,
            } => {
                insert_bounded(
                    &mut self.snapshot.parameter_generations,
                    (graph.clone(), node.clone()),
                    *generation,
                );
            }
            RtcResult::PropertiesSet {
                graph, generations, ..
            } => {
                self.snapshot
                    .property_generations
                    .retain(|(name, _), _| name != graph);
                for (node, generation) in generations {
                    if let Some(generation) = generation {
                        insert_bounded(
                            &mut self.snapshot.property_generations,
                            (graph.clone(), node.clone()),
                            *generation,
                        );
                    }
                }
            }
            RtcResult::Parameter {
                graph,
                parameter,
                generation,
                ..
            } => {
                let node = parameter.split(':').next().unwrap_or(parameter);
                self.snapshot
                    .parameter_generations
                    .remove(&(graph.clone(), node.to_owned()));
                if let Some(generation) = generation {
                    insert_bounded(
                        &mut self.snapshot.parameter_generations,
                        (graph.clone(), node.to_owned()),
                        *generation,
                    );
                }
            }
            RtcResult::Group {
                group,
                observed: Some(state),
                ..
            } => {
                if let Some(groups) = self.snapshot.groups.as_mut() {
                    groups.insert(group.clone(), *state);
                }
            }
            RtcResult::Session { .. } | RtcResult::Group { .. } => {}
        }
    }
}

fn insert_bounded<K: Ord + Clone, V>(map: &mut BTreeMap<K, V>, key: K, value: V) {
    if !map.contains_key(&key)
        && map.len() == QUERY_CACHE_LIMIT
        && let Some(first) = map.keys().next().cloned()
    {
        map.remove(&first);
    }
    map.insert(key, value);
}

#[cfg(test)]
mod generation_tests {
    use super::*;

    #[test]
    fn host_generation_retires_pending_and_preserves_history() {
        let mut model = RtcModel::new();
        assert_eq!(model.connect_generation(u64::MAX - 1), u64::MAX - 1);
        let request = model.request(RtcCommand::Status).unwrap();
        assert_eq!(request.generation, u64::MAX - 1);
        model.connect_generation(u64::MAX);
        let snapshot = model.snapshot();
        assert!(snapshot.connected);
        assert!(!snapshot.fresh_status);
        assert!(snapshot.pending.is_none());
        assert!(
            matches!(snapshot.last, Some(RtcLastOutcome::Unknown { request: retired, .. }) if retired == request)
        );
        assert_eq!(snapshot.history.len(), 1);
        model.apply(RtcEvent::ConnectionLost {
            generation: u64::MAX - 1,
            detail: "old connection".into(),
        });
        assert!(model.snapshot().connected);
        assert_eq!(model.connect(), 0);
        assert_eq!(model.snapshot().history.len(), 1);
    }
}

#[cfg(test)]
#[test]
fn review_loss_order_preserves_only_processed_owner_reply() {
    use crate::rtc::{RtcOutcome, RtcReply, RtcResult, RtcState};
    for reply_first in [false, true] {
        let mut model = RtcModel::new();
        let generation = model.connect_generation(19);
        let request = model.request(RtcCommand::Status).unwrap();
        let reply = RtcEvent::Reply {
            generation,
            reply: RtcReply {
                accepted: Some(true),
                id: request.id,
                session_id: Some("owner".into()),
                state: Some(RtcState::Running),
                response: Ok((
                    RtcOutcome::Observed,
                    RtcResult::Status {
                        lifecycle_state: RtcState::Running,
                        running: true,
                        owned_nodes: 0,
                        owned_links: 0,
                        discarded_buffers: 0,
                    },
                )),
            },
        };
        if reply_first {
            model.apply(reply.clone());
        }
        model.disconnect();
        if !reply_first {
            model.apply(reply);
        }
        let snapshot = model.snapshot();
        assert!(!snapshot.connected);
        assert_eq!(snapshot.history.len(), 1);
        assert_eq!(
            matches!(snapshot.last, Some(RtcLastOutcome::Accepted { .. })),
            reply_first
        );
        assert_eq!(
            matches!(snapshot.last, Some(RtcLastOutcome::Unknown { .. })),
            !reply_first
        );
    }
}
