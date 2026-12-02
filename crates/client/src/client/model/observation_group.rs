use super::*;

#[cfg(test)]
mod tests;

// DISCONT reports a gap before this complete frame, not corrupt contents.
// Frame association still requires an exact sequence and timestamp match.
fn usable(header: &SampleHeader) -> bool {
    !header.corrupted && header.timestamp_nanoseconds.is_some()
}

impl ClientModel {
    fn desired_ndarray_group_roles(&self, view_id: &str) -> Option<Vec<ViewBinding>> {
        let observations = self
            .desired
            .values()
            .filter(|desired| {
                desired.kind == ObservationKind::NdArray && desired.id.view_id == view_id
            })
            .collect::<Vec<_>>();
        let roles =
            ndarray_observation_group_roles(observations.iter().map(|desired| desired.id.binding))?;
        (observations.iter().enumerate().all(|(index, desired)| {
            observations[..index]
                .iter()
                .all(|other| other.source != desired.source)
        }))
        .then(|| roles.to_vec())
    }

    fn has_desired_ndarray_group(&self, view_id: &str) -> bool {
        self.desired_ndarray_group_roles(view_id).is_some()
    }

    pub(super) fn invalidate_ndarray_observation_group(
        &mut self,
        generation: ConnectionGeneration,
        view_id: String,
    ) {
        if self.snapshot.connection_generation != Some(generation)
            || self.snapshot.connection_status != ConnectionStatus::Connected
            || !self.has_desired_ndarray_group(&view_id)
        {
            return;
        }
        let changed = self
            .snapshot
            .ndarray_observation_group_views
            .insert(view_id.clone());
        let removed = self
            .snapshot
            .ndarray_observation_groups
            .remove(&view_id)
            .is_some();
        if changed || removed {
            self.bump_revision();
        }
    }

    pub(super) fn reduce_ndarray_observation_group(
        &mut self,
        generation: ConnectionGeneration,
        view_id: String,
        frames: Vec<NdArrayFrameSnapshot>,
    ) {
        let Some(roles) = self.desired_ndarray_group_roles(&view_id) else {
            return;
        };
        if self.snapshot.connection_generation != Some(generation)
            || self.snapshot.connection_status != ConnectionStatus::Connected
            || frames.len() != roles.len()
            || frames.iter().enumerate().any(|(index, frame)| {
                frames[..index]
                    .iter()
                    .any(|previous| previous.source == frame.source)
            })
            || !frames
                .iter()
                .zip(roles.iter().copied())
                .all(|(frame, role)| {
                    frame.source.connection_generation == generation
                        && self
                            .snapshot
                            .nodes
                            .iter()
                            .any(|node| node.identity == Some(frame.source))
                        && self
                            .desired
                            .get(&(ObservationKind::NdArray, ObservationId::new(&view_id, role)))
                            .is_some_and(|desired| {
                                desired.source == frame.source
                                    && desired
                                        .port
                                        .as_ref()
                                        .is_none_or(|port| port.is_current(&self.snapshot))
                            })
                })
        {
            return;
        }
        if self
            .snapshot
            .ndarray_observation_groups
            .get(&view_id)
            .is_some_and(|previous| {
                frames
                    .iter()
                    .zip(&previous.frames)
                    .any(|(frame, previous)| frame.sample_revision < previous.sample_revision)
                    || frames
                        .iter()
                        .zip(&previous.frames)
                        .all(|(frame, previous)| frame.sample_revision == previous.sample_revision)
            })
        {
            return;
        }
        let Some(header) = frames[0].header.filter(usable) else {
            self.invalidate_ndarray_observation_group(generation, view_id);
            return;
        };
        if frames
            .iter()
            .any(|frame| frame.header.is_none_or(|header| !usable(&header)))
        {
            self.invalidate_ndarray_observation_group(generation, view_id);
            return;
        }
        if !frames.iter().all(|frame| {
            frame.header.is_some_and(|other| {
                other.sequence == header.sequence
                    && other.timestamp_nanoseconds == header.timestamp_nanoseconds
            })
        }) {
            return;
        }
        if let Some(previous) = self.snapshot.ndarray_observation_groups.get(&view_id)
            && header.sequence
                < previous.frames[0]
                    .header
                    .expect("admitted group Header")
                    .sequence
        {
            self.invalidate_ndarray_observation_group(generation, view_id);
            return;
        }
        for role in roles {
            self.desired
                .get_mut(&(ObservationKind::NdArray, ObservationId::new(&view_id, role)))
                .expect("validated group observation")
                .state = ObservationState::Established;
        }
        self.snapshot
            .ndarray_observation_group_views
            .insert(view_id.clone());
        self.snapshot
            .ndarray_observation_groups
            .insert(view_id, NdArrayObservationGroup { frames });
        self.bump_revision();
    }

    pub(super) fn observe_ndarray_group_boundary(&mut self, frame: &NdArrayFrameSnapshot) {
        self.snapshot.ndarray_observation_groups.retain(|_, group| {
            group
                .frames
                .iter()
                .find(|member| member.source == frame.source)
                .is_none_or(|member| {
                    frame.sample_revision < member.sample_revision
                        || frame.header.is_some_and(|header| {
                            usable(&header)
                                && frame.schema == member.schema
                                && frame.native_shape == member.native_shape
                                && frame.native_rank == member.native_rank
                                && frame.rows == member.rows
                                && frame.columns == member.columns
                                && frame.element_type == member.element_type
                                && frame.layout == member.layout
                                && header.sequence
                                    >= member.header.expect("admitted group Header").sequence
                        })
                })
        });
    }

    pub(super) fn reconcile_ndarray_observation_groups(&mut self) {
        let active = self
            .snapshot
            .ndarray_observation_group_views
            .iter()
            .filter(|view_id| {
                self.snapshot.connection_status == ConnectionStatus::Connected
                    && self.has_desired_ndarray_group(view_id)
            })
            .cloned()
            .collect::<BTreeSet<_>>();
        self.snapshot.ndarray_observation_group_views = active;
        let desired = &self.desired;
        let snapshot = &self.snapshot;
        let retained = snapshot
            .ndarray_observation_groups
            .iter()
            .filter(|&(view_id, group)| {
                let Some(roles) = self.desired_ndarray_group_roles(view_id) else {
                    return false;
                };
                snapshot.ndarray_observation_group_views.contains(view_id)
                    && group.frames.len() == roles.len()
                    && group.frames.iter().zip(roles).all(|(frame, role)| {
                        snapshot
                            .nodes
                            .iter()
                            .any(|node| node.identity == Some(frame.source))
                            && desired
                                .get(&(ObservationKind::NdArray, ObservationId::new(view_id, role)))
                                .is_some_and(|desired| {
                                    desired.source == frame.source
                                        && desired.state != ObservationState::Stale
                                        && desired
                                            .port
                                            .as_ref()
                                            .is_none_or(|port| port.is_current(snapshot))
                                })
                    })
            })
            .map(|(view_id, _)| view_id.clone())
            .collect::<BTreeSet<_>>();
        self.snapshot
            .ndarray_observation_groups
            .retain(|view_id, _| retained.contains(view_id));
    }
}
