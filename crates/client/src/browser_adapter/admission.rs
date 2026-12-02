use crate::client::{NodeIdentity, ObservationId, ObservationKind};
use std::collections::BTreeSet;

pub(super) type ActiveStream<'a> = (NodeIdentity, ObservationKind, &'a BTreeSet<ObservationId>);

pub(super) const DEFAULT_SOURCE_LIMIT: usize = 16;
pub(super) const MAX_SOURCE_LIMIT: usize = 16;

/// Return an existing source/kind stream to share, or admit one new socket.
/// Bindings name view roles, so two different views can both use Source.
pub(super) fn admit(
    observation: &ObservationId,
    source: NodeIdentity,
    kind: ObservationKind,
    active: &[ActiveStream<'_>],
    retired: &BTreeSet<ObservationId>,
    source_limit: usize,
) -> Result<Option<usize>, String> {
    if retired.contains(observation) {
        return Err(
            "observation was retired; stop it or reconnect manually before requesting it again"
                .into(),
        );
    }
    if observation.view_id.len() > 256 {
        return Err("observation ID exceeds browser limit".into());
    }
    if active
        .iter()
        .any(|(s, k, ids)| ids.contains(observation) && (*s != source || *k != kind))
    {
        return Err("stop the previous observation before changing its source or kind".into());
    }
    check_budget(observation, active, retired)?;
    if let Some(index) = active
        .iter()
        .position(|(s, k, _)| *s == source && *k == kind)
    {
        let ids = active[index].2;
        if ids.len() >= 128 && !ids.contains(observation) {
            return Err("shared observation limit exceeded".into());
        }
        return Ok(Some(index));
    }
    if active.len() >= source_limit {
        return Err(format!(
            "browser observation source limit ({source_limit}) exhausted"
        ));
    }
    Ok(None)
}

/// Count all routes together, including pending reservations, before sharing one.
pub(super) fn check_budget(
    observation: &ObservationId,
    active: &[ActiveStream<'_>],
    retired: &BTreeSet<ObservationId>,
) -> Result<(), String> {
    let already_present = active.iter().any(|(_, _, ids)| ids.contains(observation));
    if !already_present
        && retired.len() + active.iter().map(|(_, _, ids)| ids.len()).sum::<usize>() >= 256
    {
        return Err("browser observation budget exhausted; reconnect manually".into());
    }
    Ok(())
}
