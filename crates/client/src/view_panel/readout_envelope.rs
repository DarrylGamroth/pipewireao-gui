//! GUI display persistence, independent of source values and owner decisions.

/// Direction in which a readout approaches a new extreme quickly.
#[derive(Clone, Copy, Debug)]
pub(super) enum AttackDirection {
    Lower,
    Higher,
}

/// Time-correct exponential readouts for one displayed product and source.
///
/// Snapshot identity gates target acceptance. Repaints can integrate a held
/// target, but cannot replace it or restart an attack. Call once per real GUI
/// frame, before any invisible layout measurement or repeated rendering.
#[derive(Clone, Default)]
pub(super) struct ReadoutEnvelope<const N: usize> {
    state: Option<EnvelopeState<N>>,
}

#[derive(Clone)]
struct EnvelopeState<const N: usize> {
    scope: egui::Id,
    snapshot: egui::Id,
    time: f64,
    targets: [f64; N],
    displayed: [f64; N],
    peak: [f64; N],
}

impl<const N: usize> ReadoutEnvelope<N> {
    pub(super) fn reset(&mut self) {
        self.state = None;
    }

    /// Returns no display value for invalid time or nonfinite input.
    /// A new scope or backwards clock starts directly at the current target.
    pub(super) fn update(
        &mut self,
        time: f64,
        scope: egui::Id,
        snapshot: egui::Id,
        targets: [f64; N],
        directions: [AttackDirection; N],
    ) -> Option<[f64; N]> {
        if !time.is_finite() || targets.iter().any(|target| !target.is_finite()) {
            self.reset();
            return None;
        }
        if self
            .state
            .as_ref()
            .is_none_or(|state| state.scope != scope || time < state.time)
        {
            self.state = Some(EnvelopeState {
                scope,
                snapshot,
                time,
                targets,
                displayed: targets,
                peak: targets.map(f64::abs),
            });
            return Some(targets);
        }
        let state = self.state.as_mut().expect("initialized envelope");
        if snapshot != state.snapshot {
            state.snapshot = snapshot;
            state.targets = targets;
            for (peak, target) in state.peak.iter_mut().zip(targets) {
                *peak = peak.max(target.abs());
            }
        }
        let elapsed = time - state.time;
        state.time = time;
        for (index, direction) in directions.into_iter().enumerate() {
            let target = state.targets[index];
            let shown = state.displayed[index];
            let attacking = match direction {
                AttackDirection::Lower => target < shown,
                AttackDirection::Higher => target > shown,
            };
            let tau = if attacking { 0.050 } else { 0.600 };
            let fraction = -(-elapsed / tau).exp_m1();
            state.displayed[index] = shown + (target - shown) * fraction;
        }
        Some(state.displayed)
    }

    /// Only accepted snapshots can extend the scale. Baseline, time and
    /// source changes follow exactly the same reset rules as the envelope.
    pub(super) fn peak(&self) -> Option<[f64; N]> {
        self.state.as_ref().map(|state| state.peak)
    }

    pub(super) fn is_settling(&self) -> bool {
        self.state.as_ref().is_some_and(|state| {
            state
                .displayed
                .iter()
                .zip(state.targets)
                .zip(state.peak)
                // A fixed floor of one masks changes in metre-scale OPD inputs.
                .any(|((shown, target), peak)| (shown - target).abs() > 1.0e-6 * peak)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn id(value: u64) -> egui::Id {
        egui::Id::unique(value)
    }

    #[test]
    fn exponential_envelope_is_invariant_to_repaint_time_partition() {
        for direction in [AttackDirection::Lower, AttackDirection::Higher] {
            for target in [-2.0, 2.0] {
                let mut single = ReadoutEnvelope::<1>::default();
                let mut partitioned = ReadoutEnvelope::<1>::default();
                for envelope in [&mut single, &mut partitioned] {
                    envelope.update(0.0, id(1), id(1), [0.0], [direction]);
                    envelope.update(0.0, id(1), id(2), [target], [direction]);
                }
                let expected = single
                    .update(0.6, id(1), id(2), [target], [direction])
                    .unwrap()[0];
                let mut actual = 0.0;
                for time in [0.02, 0.07, 0.15, 0.22, 0.6] {
                    actual = partitioned
                        .update(time, id(1), id(2), [target], [direction])
                        .unwrap()[0];
                }
                assert!((actual - expected).abs() < 1.0e-12);
                let tau = match (direction, target < 0.0) {
                    (AttackDirection::Lower, true) | (AttackDirection::Higher, false) => 0.05,
                    _ => 0.6,
                };
                assert!((actual - target * (1.0 - (-0.6_f64 / tau).exp())).abs() < 1.0e-12);
            }
        }
    }

    #[test]
    fn duplicate_snapshot_keeps_target_and_same_time_does_not_integrate_twice() {
        let mut envelope = ReadoutEnvelope::<1>::default();
        envelope.update(0.0, id(1), id(1), [0.0], [AttackDirection::Higher]);
        let first = envelope
            .update(0.05, id(1), id(2), [1.0], [AttackDirection::Higher])
            .unwrap();
        assert_eq!(
            envelope
                .update(0.05, id(1), id(2), [99.0], [AttackDirection::Higher])
                .unwrap(),
            first
        );
        let later = envelope
            .update(0.1, id(1), id(2), [99.0], [AttackDirection::Higher])
            .unwrap()[0];
        assert!((later - (1.0 - (-2.0_f64).exp())).abs() < 1.0e-12);
    }

    #[test]
    fn signed_extrema_attack_outward_and_decay_toward_the_new_interior() {
        let mut envelope = ReadoutEnvelope::<3>::default();
        let directions = [
            AttackDirection::Lower,
            AttackDirection::Higher,
            AttackDirection::Higher,
        ];
        envelope.update(0.0, id(1), id(1), [0.0; 3], directions);
        let outward = envelope
            .update(0.05, id(1), id(2), [-2.0, 2.0, 1.0], directions)
            .unwrap();
        assert!((outward[0] + 2.0 * (1.0 - (-1.0_f64).exp())).abs() < 1.0e-12);
        assert_eq!(outward[0], -outward[1]);
        assert!((outward[2] - (1.0 - (-1.0_f64).exp())).abs() < 1.0e-12);
        let inward = envelope
            .update(0.65, id(1), id(3), [0.0; 3], directions)
            .unwrap();
        for index in 0..3 {
            assert!((inward[index] - outward[index] * (-1.0_f64).exp()).abs() < 1.0e-12);
        }
    }

    #[test]
    fn scope_disconnect_nonfinite_and_backwards_time_reset_history() {
        let mut envelope = ReadoutEnvelope::<1>::default();
        let update = |envelope: &mut ReadoutEnvelope<1>, time, scope, value| {
            envelope.update(time, id(scope), id(1), [value], [AttackDirection::Higher])
        };
        assert_eq!(update(&mut envelope, 1.0, 1, 2.0), Some([2.0]));
        assert_eq!(update(&mut envelope, 2.0, 2, 3.0), Some([3.0]));
        assert_eq!(update(&mut envelope, 0.5, 2, 4.0), Some([4.0]));
        assert_eq!(update(&mut envelope, 0.6, 2, f64::NAN), None);
        assert_eq!(update(&mut envelope, 0.7, 2, 5.0), Some([5.0]));
        assert_eq!(update(&mut envelope, f64::NAN, 2, 6.0), None);
        assert_eq!(update(&mut envelope, 0.8, 2, 7.0), Some([7.0]));
        envelope.reset();
        assert_eq!(update(&mut envelope, 0.9, 2, 8.0), Some([8.0]));
    }
}
