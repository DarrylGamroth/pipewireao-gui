//! Bounded owner observations shared by native and browser clients.

use super::{RtcCommand, RtcLastOutcome, RtcSnapshot};
use std::collections::BTreeSet;

const REFRESH_INTERVAL_SECONDS: f64 = 0.5;

/// Rotate through configured scalar values and known adoption generations.
/// The caller supplies elapsed time and admission availability; no work is queued.
#[derive(Default)]
pub struct RtcRefresh {
    identity: Option<(u64, String)>,
    cursor: usize,
    generation_cursor: usize,
    generations_next: bool,
    next_at: f64,
    awaiting_idle: bool,
}

impl RtcRefresh {
    /// Read owner state after a newly accepted update, without repeating its mutation.
    /// Both hosts use this policy; attachment and operator admission stay with them.
    pub fn after_update(
        previous: Option<&RtcLastOutcome>,
        snapshot: &RtcSnapshot,
    ) -> Vec<RtcCommand> {
        if !snapshot.graph_refresh_allowed() || snapshot.last.as_ref() == previous {
            return Vec::new();
        }
        let Some(RtcLastOutcome::Accepted { request, .. }) = &snapshot.last else {
            return Vec::new();
        };
        if request.generation != snapshot.generation || request.session_id != snapshot.session_id {
            return Vec::new();
        }
        match &request.command {
            RtcCommand::PropertiesSet { graph, values, .. } => {
                let mut reads = vec![RtcCommand::Properties {
                    graph: graph.clone(),
                }];
                let mut nodes = BTreeSet::new();
                for name in values.keys() {
                    let node = name.split(':').next().unwrap_or(name);
                    if nodes.insert(node) {
                        reads.push(RtcCommand::PropertyGeneration {
                            graph: graph.clone(),
                            node: node.into(),
                        });
                    }
                }
                reads
            }
            // Writes address a graph inlet. Generation reads address an
            // algorithm advertised by graph Props, which can use a different name.
            RtcCommand::Parameter { graph, .. } => {
                vec![RtcCommand::Properties {
                    graph: graph.clone(),
                }]
            }
            _ => Vec::new(),
        }
    }

    /// Select one due read while the host has no urgent work or UI interaction.
    pub fn next_command(
        &mut self,
        snapshot: &RtcSnapshot,
        graphs: &[String],
        now: f64,
        idle: bool,
    ) -> Option<RtcCommand> {
        let identity = snapshot
            .connected
            .then_some(snapshot.session_id.as_deref())
            .flatten();
        let Some(session_id) = identity else {
            *self = Self::default();
            return None;
        };
        if self.identity.as_ref().is_none_or(|(generation, session)| {
            *generation != snapshot.generation || session != session_id
        }) {
            *self = Self {
                identity: Some((snapshot.generation, session_id.to_owned())),
                ..Self::default()
            };
        }
        if !now.is_finite() {
            return None;
        }
        if self.awaiting_idle && snapshot.pending.is_none() {
            // Start the interval when the host observes completion. A slow GUI
            // may receive the reply between frames, without ever observing the
            // pending request. It must still expose an idle frame to controls.
            self.awaiting_idle = false;
            self.next_at = now + REFRESH_INTERVAL_SECONDS;
        }
        if !idle || snapshot.pending.is_some() || now < self.next_at {
            return None;
        }
        if !snapshot.fresh_status {
            // Lifecycle completion invalidates Status. Read it once before
            // resuming other observations; never repeat the control command or
            // turn a failed/unknown Status query into an automatic retry.
            if let Some(RtcLastOutcome::Accepted { request, .. }) = &snapshot.last
                && request.generation == snapshot.generation
                && request.session_id == snapshot.session_id
                && matches!(
                    request.command,
                    RtcCommand::SessionStart
                        | RtcCommand::SessionStop
                        | RtcCommand::Reset
                        | RtcCommand::StartGroup { .. }
                        | RtcCommand::StopGroup { .. }
                )
            {
                self.next_at = now + REFRESH_INTERVAL_SECONDS;
                self.awaiting_idle = true;
                return Some(RtcCommand::Status);
            }
            return None;
        }
        if !snapshot.graph_refresh_allowed() || graphs.is_empty() {
            return None;
        }
        // Marker names are discovery hints from the owner-published FilterGraphPipeWire graph-node Props.
        // Read values only through the existing typed generation operations.
        // Owner reply and query-cache limits bound these borrowed targets.
        let mut generations = BTreeSet::new();
        for (kind, known) in [
            (1, &snapshot.property_generations),
            (2, &snapshot.parameter_generations),
        ] {
            for (graph, node) in known.keys().filter(|(graph, _)| graphs.contains(graph)) {
                generations.insert((kind, graph, node.as_str()));
            }
        }
        for (graph, values) in snapshot
            .properties
            .iter()
            .filter(|(graph, _)| graphs.contains(graph))
        {
            for name in values.keys() {
                for (kind, requested, active) in [
                    (1, ":requested-generation", ":active-generation"),
                    (
                        2,
                        ":requested-parameter-sequence",
                        ":active-parameter-sequence",
                    ),
                ] {
                    if let Some(node) = name.strip_suffix(requested).filter(|node| !node.is_empty())
                        && values.contains_key(&format!("{node}{active}"))
                    {
                        generations.insert((kind, graph, node));
                    }
                }
            }
        }
        self.next_at = now + REFRESH_INTERVAL_SECONDS;
        self.awaiting_idle = true;
        // Interleave scalar reads so adding generation targets cannot starve them.
        if self.generations_next && !generations.is_empty() {
            self.generation_cursor %= generations.len();
            let (kind, graph, node) = generations.iter().nth(self.generation_cursor)?;
            self.generation_cursor = (self.generation_cursor + 1) % generations.len();
            self.generations_next = false;
            Some(if *kind == 1 {
                RtcCommand::PropertyGeneration {
                    graph: (*graph).clone(),
                    node: (*node).into(),
                }
            } else {
                RtcCommand::ParameterGeneration {
                    graph: (*graph).clone(),
                    node: (*node).into(),
                }
            })
        } else {
            self.cursor %= graphs.len();
            let graph = graphs[self.cursor].clone();
            self.cursor = (self.cursor + 1) % graphs.len();
            self.generations_next = true;
            Some(RtcCommand::Properties { graph })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rtc::{RtcGeneration, RtcModel};

    fn snapshot() -> RtcSnapshot {
        RtcSnapshot {
            connected: true,
            generation: 7,
            session_id: Some("session-a".into()),
            fresh_status: true,
            ..Default::default()
        }
    }

    #[test]
    fn fault_keeps_owner_status_until_recovery_without_polling_the_graph() {
        let mut refresh = RtcRefresh::default();
        let mut state = snapshot();
        let graphs = ["classic".to_owned()];
        state.state = Some(crate::rtc::RtcState::Fault);
        for now in [0.0, 1.0, 20.0] {
            assert_eq!(refresh.next_command(&state, &graphs, now, true), None);
        }
        state.state = Some(crate::rtc::RtcState::Running);
        assert_eq!(
            refresh.next_command(&state, &graphs, 21.0, true),
            Some(RtcCommand::Properties {
                graph: graphs[0].clone()
            })
        );
    }

    #[test]
    fn accepted_update_reads_are_shared_deduplicated_and_never_replay_mutations() {
        use crate::rtc::{RtcOutcome, RtcRequest, RtcResult, RtcScalar};
        let mut snapshot = snapshot();
        snapshot.last = Some(RtcLastOutcome::Accepted {
            request: RtcRequest {
                id: "update".into(),
                generation: snapshot.generation,
                session_id: snapshot.session_id.clone(),
                command: RtcCommand::PropertiesSet {
                    guard: None,
                    graph: "processing".into(),
                    values: [
                        ("controller:gain".into(), RtcScalar::Float(0.2)),
                        ("controller:leak".into(), RtcScalar::Float(0.9)),
                    ]
                    .into(),
                },
            },
            outcome: RtcOutcome::Completed,
            result: RtcResult::PropertiesSet {
                graph: "processing".into(),
                generations: Default::default(),
                active_adoption_observed: false,
            },
        });
        assert_eq!(
            RtcRefresh::after_update(None, &snapshot),
            vec![
                RtcCommand::Properties {
                    graph: "processing".into()
                },
                RtcCommand::PropertyGeneration {
                    graph: "processing".into(),
                    node: "controller".into()
                },
            ]
        );
        assert!(RtcRefresh::after_update(snapshot.last.as_ref(), &snapshot).is_empty());
        let accepted = snapshot.last.clone();
        for (connected, fresh, generation, session) in [
            (false, true, 7, "session-a"),
            (true, false, 7, "session-a"),
            (true, true, 8, "session-a"),
            (true, true, 7, "session-b"),
        ] {
            let changed = RtcSnapshot {
                connected,
                fresh_status: fresh,
                generation,
                session_id: Some(session.into()),
                ..snapshot.clone()
            };
            assert!(RtcRefresh::after_update(None, &changed).is_empty());
        }
        let Some(RtcLastOutcome::Accepted { request, .. }) = accepted else {
            unreachable!()
        };
        snapshot.last = Some(RtcLastOutcome::Unknown {
            request,
            detail: "reply lost".into(),
        });
        assert!(RtcRefresh::after_update(None, &snapshot).is_empty());
    }

    #[test]
    fn parameter_completion_discovers_generations_from_graph_properties() {
        use crate::rtc::{RtcOutcome, RtcRequest, RtcResult};
        let mut snapshot = snapshot();
        snapshot.last = Some(RtcLastOutcome::Accepted {
            request: RtcRequest {
                id: "offset".into(),
                generation: snapshot.generation,
                session_id: snapshot.session_id.clone(),
                command: RtcCommand::Parameter {
                    graph: "processing".into(),
                    parameter: "woofer-shape-offset".into(),
                    element_type: "Float32".into(),
                    dimensions: vec![4],
                    schema: "test/offset".into(),
                    path: "/host-owned/artifact".into(),
                },
            },
            outcome: RtcOutcome::Submitted,
            result: RtcResult::Parameter {
                graph: "processing".into(),
                parameter: "woofer-shape-offset".into(),
                generation: None,
                active_adoption_observed: false,
            },
        });
        assert_eq!(
            RtcRefresh::after_update(None, &snapshot),
            vec![RtcCommand::Properties {
                graph: "processing".into(),
            }]
        );
    }

    #[test]
    fn slow_frames_expose_idle_after_read_completion_even_without_pending_snapshot() {
        use crate::rtc::{RtcOutcome, RtcRequest, RtcResult};

        for observe_pending in [false, true] {
            let mut snapshot = snapshot();
            let graphs = vec!["a".into()];
            let mut refresh = RtcRefresh::default();
            let command = refresh.next_command(&snapshot, &graphs, 0.0, true).unwrap();
            let request = RtcRequest {
                id: "automatic-read".into(),
                generation: snapshot.generation,
                session_id: snapshot.session_id.clone(),
                command,
            };
            if observe_pending {
                snapshot.pending = Some(request.clone());
                assert!(
                    refresh
                        .next_command(&snapshot, &graphs, 0.6, true)
                        .is_none()
                );
            }
            snapshot.pending = None;
            snapshot.last = Some(RtcLastOutcome::Accepted {
                request,
                outcome: RtcOutcome::Completed,
                result: RtcResult::Properties {
                    graph: "a".into(),
                    values: Default::default(),
                },
            });
            for now in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
                assert!(
                    refresh
                        .next_command(&snapshot, &graphs, now, true)
                        .is_none()
                );
            }
            // The reply is consumed in a GUI frame later than the send interval.
            assert!(
                refresh
                    .next_command(&snapshot, &graphs, 1.0, true)
                    .is_none()
            );
            assert!(
                refresh
                    .next_command(&snapshot, &graphs, 1.499, true)
                    .is_none()
            );
            assert_eq!(
                refresh.next_command(&snapshot, &graphs, 1.5, true),
                Some(RtcCommand::Properties { graph: "a".into() })
            );
        }
    }

    #[test]
    fn completion_during_ui_interaction_starts_the_idle_interval() {
        let snapshot = snapshot();
        let graphs = vec!["a".into()];
        let mut refresh = RtcRefresh::default();
        assert!(
            refresh
                .next_command(&snapshot, &graphs, 0.0, true)
                .is_some()
        );
        assert!(
            refresh
                .next_command(&snapshot, &graphs, 1.0, false)
                .is_none()
        );
        assert!(
            refresh
                .next_command(&snapshot, &graphs, 1.499, true)
                .is_none()
        );
        assert!(
            refresh
                .next_command(&snapshot, &graphs, 1.5, false)
                .is_none()
        );
        assert!(
            refresh
                .next_command(&snapshot, &graphs, 1.5, true)
                .is_some()
        );
    }

    #[test]
    fn lifecycle_completion_refreshes_status_without_repeating_the_mutation() {
        use crate::rtc::{RtcLastOutcome, RtcOutcome, RtcRequest, RtcResult, RtcState};
        for command in [
            RtcCommand::SessionStart,
            RtcCommand::SessionStop,
            RtcCommand::Reset,
            RtcCommand::StartGroup {
                group: "control".into(),
            },
            RtcCommand::StopGroup {
                group: "control".into(),
            },
        ] {
            let mut snapshot = snapshot();
            snapshot.fresh_status = false;
            let request = RtcRequest {
                id: "completed-control".into(),
                generation: snapshot.generation,
                session_id: snapshot.session_id.clone(),
                command,
            };
            snapshot.last = Some(RtcLastOutcome::Accepted {
                request: request.clone(),
                outcome: RtcOutcome::Completed,
                result: RtcResult::Session {
                    state: RtcState::Ready,
                },
            });
            let mut refresh = RtcRefresh::default();
            assert_eq!(
                refresh.next_command(&snapshot, &[], 0.0, true),
                Some(RtcCommand::Status)
            );
            snapshot.pending = Some(RtcRequest {
                command: RtcCommand::Status,
                ..request.clone()
            });
            assert!(refresh.next_command(&snapshot, &[], 1.0, true).is_none());
            snapshot.pending = None;
            snapshot.last = Some(RtcLastOutcome::Unknown {
                request: RtcRequest {
                    command: RtcCommand::Status,
                    ..request.clone()
                },
                detail: "status timed out".into(),
            });
            assert!(refresh.next_command(&snapshot, &[], 2.0, true).is_none());
            assert!(refresh.next_command(&snapshot, &[], 3.0, true).is_none());
            snapshot.last = Some(RtcLastOutcome::Rejected {
                accepted: false,
                request: RtcRequest {
                    command: RtcCommand::Status,
                    ..request.clone()
                },
                rejection: crate::rtc::RtcRejection {
                    field: "status".into(),
                    message: "status unavailable".into(),
                },
            });
            assert!(refresh.next_command(&snapshot, &[], 4.0, true).is_none());
            snapshot.last = Some(RtcLastOutcome::Accepted {
                request,
                outcome: RtcOutcome::Completed,
                result: RtcResult::Session {
                    state: RtcState::Ready,
                },
            });
            snapshot.generation += 1;
            assert!(refresh.next_command(&snapshot, &[], 5.0, true).is_none());
        }
    }

    #[test]
    fn refresh_rotates_scalars_and_known_generations_without_a_queue() {
        let mut snapshot = snapshot();
        let generation = RtcGeneration {
            requested: 4,
            active: Some(4),
        };
        snapshot
            .property_generations
            .insert(("a".into(), "node".into()), generation);
        snapshot
            .parameter_generations
            .insert(("b".into(), "dm".into()), generation);
        snapshot
            .property_generations
            .insert(("undeclared".into(), "node".into()), generation);
        let graphs = vec!["a".into(), "b".into()];
        let mut refresh = RtcRefresh::default();
        let expected = [
            RtcCommand::Properties { graph: "a".into() },
            RtcCommand::PropertyGeneration {
                graph: "a".into(),
                node: "node".into(),
            },
            RtcCommand::Properties { graph: "b".into() },
            RtcCommand::ParameterGeneration {
                graph: "b".into(),
                node: "dm".into(),
            },
        ];
        for index in 0..12 {
            let now = index as f64;
            assert_eq!(
                refresh.next_command(&snapshot, &graphs, now, true),
                Some(expected[index % 4].clone())
            );
            assert!(
                refresh
                    .next_command(&snapshot, &graphs, now + 0.499, true)
                    .is_none()
            );
        }
        // A long stall produces one current read, without accumulated catch-up work.
        assert_eq!(
            refresh.next_command(&snapshot, &graphs, 100.0, true),
            Some(expected[0].clone())
        );
        assert!(
            refresh
                .next_command(&snapshot, &graphs, 100.0, true)
                .is_none()
        );
    }

    #[test]
    fn admission_preserves_identity_and_defers_pending_work() {
        let mut snapshot = snapshot();
        let graphs = vec!["a".into(), "b".into()];
        let mut refresh = RtcRefresh::default();
        assert!(
            refresh
                .next_command(&snapshot, &graphs, 0.0, false)
                .is_none()
        );
        let mut model = RtcModel::new();
        model.connect();
        snapshot.pending = Some(model.request(RtcCommand::Status).unwrap());
        assert!(
            refresh
                .next_command(&snapshot, &graphs, 0.0, true)
                .is_none()
        );
        snapshot.pending = None;
        snapshot.fresh_status = false;
        assert!(
            refresh
                .next_command(&snapshot, &graphs, 0.0, true)
                .is_none()
        );
        snapshot.fresh_status = true;
        assert_eq!(
            refresh.next_command(&snapshot, &graphs, 0.0, true),
            Some(RtcCommand::Properties { graph: "a".into() })
        );
        snapshot.generation += 1;
        assert_eq!(
            refresh.next_command(&snapshot, &graphs, 0.1, true),
            Some(RtcCommand::Properties { graph: "a".into() })
        );
        snapshot.session_id = Some("session-b".into());
        assert_eq!(
            refresh.next_command(&snapshot, &graphs, 0.2, true),
            Some(RtcCommand::Properties { graph: "a".into() })
        );
        snapshot.connected = false;
        assert!(
            refresh
                .next_command(&snapshot, &graphs, 0.3, true)
                .is_none()
        );
        snapshot.connected = true;
        assert_eq!(
            refresh.next_command(&snapshot, &graphs, 0.4, true),
            Some(RtcCommand::Properties { graph: "a".into() })
        );
    }
}

#[cfg(test)]
mod discovery_tests {
    use super::*;
    use crate::rtc::RtcScalar;
    #[test]
    fn owner_markers_discover_typed_queries_without_promoting_their_values() {
        let snapshot = RtcSnapshot {
            connected: true,
            generation: 1,
            session_id: Some("s".into()),
            fresh_status: true,
            properties: std::collections::BTreeMap::from([(
                "graph".into(),
                [
                    ("loop:gain", RtcScalar::Float(-0.3)),
                    ("loop:requested-generation", RtcScalar::Long(99)),
                    ("loop:active-generation", RtcScalar::Long(98)),
                    ("offset:requested-parameter-sequence", RtcScalar::Long(8)),
                    ("offset:active-parameter-sequence", RtcScalar::Long(7)),
                    (":requested-generation", RtcScalar::Long(1)),
                    (":active-generation", RtcScalar::Long(1)),
                    ("half:requested-generation", RtcScalar::Long(1)),
                ]
                .into_iter()
                .map(|(key, value)| (key.into(), value))
                .collect(),
            )]),
            ..Default::default()
        };
        let graphs = vec!["graph".into()];
        let mut refresh = RtcRefresh::default();
        let expected = [
            RtcCommand::Properties {
                graph: "graph".into(),
            },
            RtcCommand::PropertyGeneration {
                graph: "graph".into(),
                node: "loop".into(),
            },
            RtcCommand::Properties {
                graph: "graph".into(),
            },
            RtcCommand::ParameterGeneration {
                graph: "graph".into(),
                node: "offset".into(),
            },
        ];
        for (index, command) in expected.into_iter().enumerate() {
            let now = index as f64;
            assert_eq!(
                refresh.next_command(&snapshot, &graphs, now, true),
                Some(command)
            );
            assert!(
                refresh
                    .next_command(&snapshot, &graphs, now + 0.1, true)
                    .is_none()
            );
        }
        assert!(snapshot.property_generations.is_empty());
        assert!(snapshot.parameter_generations.is_empty());
    }
}
