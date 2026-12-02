use super::*;

impl ClientModel {
    pub(super) fn reduce_observation_stop(
        &mut self,
        observation: ObservationId,
        kind: ObservationKind,
    ) -> Vec<AdapterRequest> {
        let key = (kind, observation.clone());
        let previous = self.desired.remove(&key);
        let retry = self.pending_observation_stops.contains(&key);
        if previous.is_some() || retry {
            self.pending_observation_stops.insert(key);
        }
        self.bump_revision();
        (previous.is_some() || retry)
            .then_some(AdapterRequest::StopObservation { observation, kind })
            .into_iter()
            .collect()
    }

    pub(super) fn reduce_observation_request(
        &mut self,
        observation: ObservationId,
        kind: ObservationKind,
        source: NodeIdentity,
        port: Option<PortObservation>,
        selection: NdArraySelection,
    ) -> Vec<AdapterRequest> {
        let key = (kind, observation.clone());
        let Some(match_criteria) = self.source_match_criteria(source) else {
            self.snapshot.diagnostic = Some("selected source is no longer available".into());
            self.bump_revision();
            return Vec::new();
        };
        let previous = self.desired.remove(&key);
        if previous.as_ref().is_some_and(|desired| {
            desired.submitted.is_some()
                && (desired.source != source
                    || desired.port != port
                    || desired.selection != selection)
        }) {
            self.pending_observation_stops.insert(key.clone());
        }
        let stop_pending = self.pending_observation_stops.contains(&key);
        let submitted = previous.as_ref().and_then(|desired| {
            (desired.source == source && desired.port == port && desired.selection == selection)
                .then_some(desired.submitted)
                .flatten()
        });
        let state = previous
            .as_ref()
            .filter(|desired| {
                desired.source == source && desired.port == port && desired.selection == selection
            })
            .map_or(ObservationState::Requested, |desired| desired.state);
        let mut desired = DesiredObservation {
            id: observation.clone(),
            kind,
            source,
            match_criteria,
            submitted,
            state,
            port,
            selection,
        };
        let stop = stop_pending.then(|| AdapterRequest::StopObservation {
            observation: observation.clone(),
            kind,
        });
        let request = if self.snapshot.connection_status == ConnectionStatus::Connected
            && !stop_pending
            && desired.submitted != Some(source)
        {
            desired.submitted = Some(source);
            Some(if !selection.is_raw() {
                AdapterRequest::RequestSelectedObservation {
                    observation,
                    source,
                    selection,
                    port: desired.port.clone().map(Box::new),
                }
            } else {
                match &desired.port {
                    Some(port) => AdapterRequest::RequestPortObservation {
                        observation,
                        port: Box::new(port.clone()),
                    },
                    None => AdapterRequest::RequestObservation {
                        observation,
                        kind,
                        source,
                    },
                }
            })
        } else {
            None
        };
        self.desired.insert(key, desired);
        self.bump_revision();
        stop.into_iter().chain(request).collect()
    }

    /// Retire every desired binding of the specified views, including pending starts.
    pub fn stop_observations_for_views<'a>(
        &mut self,
        view_ids: impl IntoIterator<Item = &'a str>,
    ) -> Vec<AdapterRequest> {
        let views: BTreeSet<_> = view_ids.into_iter().collect();
        let requests = self.clear_observations(|id| views.contains(id));
        self.refresh_observation_snapshots();
        requests
    }

    pub(super) fn clear_observations(
        &mut self,
        matches: impl Fn(&str) -> bool,
    ) -> Vec<AdapterRequest> {
        let mut requests = Vec::new();
        for ((kind, observation), _) in self
            .desired
            .extract_if(.., |(_, id), _| matches(&id.view_id))
        {
            self.pending_observation_stops
                .insert((kind, observation.clone()));
            requests.push(AdapterRequest::StopObservation { observation, kind });
        }
        self.bump_revision();
        requests
    }

    pub(super) fn collect_desired_observation_requests(&mut self) -> Vec<AdapterRequest> {
        if self.snapshot.connection_generation.is_none()
            || self.snapshot.connection_status != ConnectionStatus::Connected
        {
            return Vec::new();
        }
        let nodes = &self.snapshot.nodes;
        let mut requests = Vec::new();
        for desired in self.desired.values_mut() {
            if self
                .pending_observation_stops
                .contains(&(desired.kind, desired.id.clone()))
            {
                continue;
            }
            if let Some(port) = &desired.port
                && !port.is_current(&self.snapshot)
            {
                if desired.submitted.take().is_some() {
                    self.pending_observation_stops
                        .insert((desired.kind, desired.id.clone()));
                    requests.push(AdapterRequest::StopObservation {
                        observation: desired.id.clone(),
                        kind: desired.kind,
                    });
                }
                desired.state = ObservationState::Stale;
                continue;
            }
            if !nodes
                .iter()
                .any(|node| node.identity == Some(desired.source))
            {
                let replacements = nodes
                    .iter()
                    .filter(|node| SourceMatchCriteria::from_node(node) == desired.match_criteria)
                    .filter_map(|node| node.identity)
                    .collect::<Vec<_>>();
                if let [replacement] = replacements.as_slice() {
                    desired.source = *replacement;
                } else {
                    desired.state = ObservationState::Stale;
                    desired.submitted = None;
                    continue;
                }
            }
            if desired.submitted != Some(desired.source) {
                desired.submitted = Some(desired.source);
                desired.state = ObservationState::Requested;
                requests.push(if !desired.selection.is_raw() {
                    AdapterRequest::RequestSelectedObservation {
                        observation: desired.id.clone(),
                        source: desired.source,
                        selection: desired.selection,
                        port: desired.port.clone().map(Box::new),
                    }
                } else {
                    match &desired.port {
                        Some(port) => AdapterRequest::RequestPortObservation {
                            observation: desired.id.clone(),
                            port: Box::new(port.clone()),
                        },
                        None => AdapterRequest::RequestObservation {
                            observation: desired.id.clone(),
                            kind: desired.kind,
                            source: desired.source,
                        },
                    }
                });
            }
        }
        requests
    }

    fn prune_sample_interests(&mut self) {
        let interests = self
            .desired
            .values()
            .filter(|desired| {
                desired
                    .port
                    .as_ref()
                    .is_none_or(|port| port.is_current(&self.snapshot))
            })
            .map(|desired| (desired.kind, desired.source, desired.selection))
            .collect::<BTreeSet<_>>();
        let requested =
            |source, selection| interests.contains(&(ObservationKind::NdArray, source, selection));
        self.snapshot.video_frames.retain(|source, _| {
            interests.contains(&(ObservationKind::Video, *source, NdArraySelection::default()))
        });
        self.snapshot
            .ndarray_frames
            .retain(|source, _| requested(*source, NdArraySelection::default()));
        self.ndarray_raw_epochs
            .retain(|source, _| requested(*source, NdArraySelection::default()));
        self.snapshot
            .ndarray_trigger_frames
            .retain(|(source, trigger), _| {
                requested(
                    *source,
                    NdArraySelection {
                        optical_classification: None,
                        trigger_state: Some(*trigger),
                    },
                )
            });
        self.snapshot
            .ndarray_optical_frames
            .retain(|(source, optical), _| {
                requested(
                    *source,
                    NdArraySelection {
                        optical_classification: Some(*optical),
                        trigger_state: None,
                    },
                )
            });
        self.snapshot
            .ndarray_pair_frames
            .retain(|(source, optical, trigger), _| {
                requested(
                    *source,
                    NdArraySelection {
                        optical_classification: *optical,
                        trigger_state: *trigger,
                    },
                )
            });
    }

    pub(super) fn refresh_observation_snapshots(&mut self) {
        self.prune_sample_interests();
        self.reconcile_ndarray_observation_groups();
        self.snapshot.observations = self
            .desired
            .values()
            .map(|desired| ObservationSnapshot {
                id: desired.id.clone(),
                kind: desired.kind,
                source: desired.source,
                state: desired.state,
            })
            .collect();
    }
}
