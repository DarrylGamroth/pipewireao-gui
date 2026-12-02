//! Animated actuator clipping indication for preview and owner feedback.

use super::fixture::ActuatorClipping;

const ATTACK_SECONDS: f32 = 0.08;
const HOLD_SECONDS: f32 = 0.24;
const FADE_SECONDS: f32 = 1.4;

/// Animated clipping indication.
#[derive(Default)]
pub(super) struct ClippingEnvelope {
    levels: Vec<f32>,
    holds: Vec<f32>,
    seen: Vec<u64>,
    last_time: Option<f64>,
}

impl ClippingEnvelope {
    pub(super) fn update(&mut self, time_seconds: f64, clipping: &[ActuatorClipping]) -> bool {
        self.resize(clipping.len());
        let elapsed = self
            .last_time
            .replace(time_seconds)
            .map_or(0.0, |previous| {
                (time_seconds - previous).clamp(0.0, 0.1) as f32
            });

        for (index, clipping) in clipping.iter().enumerate() {
            if clipping.last_sequence > self.seen[index] {
                self.seen[index] = clipping.last_sequence;
                self.holds[index] = ATTACK_SECONDS + HOLD_SECONDS;
            }
            advance_clip(
                &mut self.levels[index],
                &mut self.holds[index],
                elapsed,
                clipping.side.is_some(),
            );
        }

        self.is_animating(clipping)
    }

    pub(super) fn actuator_levels(&self) -> &[f32] {
        &self.levels
    }

    #[cfg(test)]
    pub(super) fn clip_level(&self) -> f32 {
        self.levels.iter().copied().fold(0.0_f32, f32::max)
    }

    fn resize(&mut self, actuator_count: usize) {
        self.levels.resize(actuator_count, 0.0);
        self.holds.resize(actuator_count, 0.0);
        self.seen.resize(actuator_count, 0);
    }

    fn is_animating(&self, clipping: &[ActuatorClipping]) -> bool {
        self.levels.iter().enumerate().any(|(index, level)| {
            let current = clipping
                .get(index)
                .is_some_and(|clipping| clipping.side.is_some());
            let target = if current { 1.0 } else { 0.0 };
            self.holds[index] > 0.0 || (*level - target).abs() > 1.0e-3
        })
    }
}

fn advance_clip(level: &mut f32, hold: &mut f32, elapsed: f32, current: bool) {
    if current {
        *hold = HOLD_SECONDS;
    } else {
        *hold = (*hold - elapsed).max(0.0);
    }
    let target = if current || *hold > 0.0 { 1.0 } else { 0.0 };
    *level = approach(*level, target, elapsed);
}

fn approach(level: f32, target: f32, elapsed: f32) -> f32 {
    let duration = if target > level {
        ATTACK_SECONDS
    } else {
        FADE_SECONDS
    };
    let maximum_change = elapsed / duration;
    if target > level {
        (level + maximum_change).min(target)
    } else {
        (level - maximum_change).max(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view_panel::deformable_mirror::fixture::ClipSide;

    fn clipping(side: Option<ClipSide>, last_sequence: u64) -> ActuatorClipping {
        ActuatorClipping {
            side,
            last_sequence,
        }
    }

    #[test]
    fn clip_attack_hold_and_fade_match_the_declared_durations() {
        let mut meter = ClippingEnvelope::default();
        meter.update(0.0, &[clipping(None, 0)]);
        for step in 1..=8 {
            meter.update(
                f64::from(step) * 0.01,
                &[clipping(Some(ClipSide::Upper), 1)],
            );
            let expected = step as f32 / 8.0;
            assert!((meter.actuator_levels()[0] - expected).abs() < 1.0e-5);
        }
        // Full intensity persists for the 240 ms hold after the last active sample.
        for step in 9..32 {
            meter.update(f64::from(step) * 0.01, &[clipping(None, 1)]);
            assert_eq!(meter.actuator_levels()[0], 1.0);
        }
        // A frame containing hold expiry may begin fading one frame early/late.
        // Thereafter the linear envelope falls by elapsed / 1.4 s, not exponentially.
        for step in 32..=174 {
            let time = f64::from(step) * 0.01;
            meter.update(time, &[clipping(None, 1)]);
            let expected = (1.0 - ((time - 0.32) / 1.4) as f32).clamp(0.0, 1.0);
            assert!((meter.actuator_levels()[0] - expected).abs() <= 0.01 / 1.4 + 1.0e-5);
        }
        assert_eq!(meter.actuator_levels()[0], 0.0);
    }

    #[test]
    fn ongoing_clipping_holds_intensity_and_new_events_retrigger_it() {
        let mut meter = ClippingEnvelope::default();
        meter.update(0.0, &[clipping(None, 0)]);
        for step in 1..=100 {
            meter.update(
                f64::from(step) * 0.04,
                &[clipping(Some(ClipSide::Lower), 1)],
            );
            if step >= 2 {
                assert_eq!(meter.actuator_levels()[0], 1.0);
            }
        }
        for step in 101..=150 {
            meter.update(f64::from(step) * 0.04, &[clipping(None, 1)]);
        }
        assert_eq!(meter.actuator_levels()[0], 0.0);
        // The GUI can miss the active clipping frame but still receive its event sequence.
        meter.update(6.04, &[clipping(None, 2)]);
        assert!((meter.actuator_levels()[0] - 0.5).abs() < 1.0e-5);
        meter.update(6.08, &[clipping(None, 2)]);
        assert_eq!(meter.actuator_levels()[0], 1.0);
    }

    #[test]
    fn clip_envelope_attacks_and_fades() {
        let mut meter = ClippingEnvelope::default();
        meter.update(0.0, &[clipping(None, 0)]);
        meter.update(0.04, &[clipping(Some(ClipSide::Upper), 1)]);
        let attack_level = meter.actuator_levels()[0];

        assert!(attack_level > 0.0 && attack_level < 1.0);
        meter.update(0.12, &[clipping(None, 1)]);
        assert_eq!(meter.actuator_levels()[0], 1.0);
        for time in [0.22, 0.32, 0.42, 0.52] {
            meter.update(time, &[clipping(None, 1)]);
        }
        assert!(meter.actuator_levels()[0] < 1.0);
        assert!(meter.actuator_levels()[0] > 0.0);
    }

    #[test]
    fn missed_clip_still_pulses() {
        let mut meter = ClippingEnvelope::default();
        meter.update(10.0, &[clipping(None, 7)]);
        meter.update(10.04, &[clipping(None, 7)]);

        assert!(meter.actuator_levels()[0] > 0.0);
    }
}
