use super::*;

fn bank() -> FourierControlBinding {
    FourierControlBinding {
        axis_units: "cycles / source axis".into(),
        positions: vec![[0.0, 0.0], [0.25, 0.0], [0.5, 0.0], [-0.25, 0.0]],
        frequencies: vec![[1, 0]],
    }
}

#[test]
fn fourier_phase_preserves_rms_amplitude_and_adds_to_existing_components() {
    let bank = bank();
    bank.validate(4).unwrap();
    for phase in [0.0, 45.0, 90.0, 180.0, 270.0, 360.0] {
        let mut values = [0.125; 4];
        bank.compose([1, 0], phase, 0.05, &mut values).unwrap();
        let rms = (values
            .iter()
            .map(|value| f64::from(*value - 0.125).powi(2))
            .sum::<f64>()
            / 4.0)
            .sqrt();
        assert!((rms - 0.05).abs() < 1e-7);
        let phase_radians = f64::from(phase).to_radians();
        let raw = bank
            .positions
            .iter()
            .map(|[x, _]| (2.0 * std::f64::consts::PI * f64::from(*x) + phase_radians).sin())
            .collect::<Vec<_>>();
        let raw_rms = (raw.iter().map(|sample| sample.powi(2)).sum::<f64>() / 4.0).sqrt();
        for (value, sample) in values.iter().zip(raw) {
            let expected = 0.125 + 0.05 * sample / raw_rms;
            assert!((f64::from(*value) - expected).abs() < 1e-7);
        }
    }
}

#[test]
fn fourier_requires_valid_geometry_and_non_degenerate_samples() {
    for invalid in 0..7 {
        let mut bank = bank();
        match invalid {
            0 => bank.positions[0][0] = f32::NAN,
            1 => bank.positions[0][0] = 0.75,
            2 => {
                bank.positions.pop();
            }
            3 => {
                let duplicate = bank.frequencies[0];
                bank.frequencies.push(duplicate);
            }
            4 => bank.frequencies[0] = [0, 0],
            5 => bank.frequencies[0] = [1, -1],
            _ => bank.positions = vec![[0.0, -0.25], [0.0, 0.0], [0.0, 0.25], [0.0, 0.5]],
        }
        assert!(bank.validate(4).is_err());
    }
    let bank = bank();
    assert!(bank.compose([2, 0], 0.0, 0.05, &mut [0.0; 4]).is_err());
    assert!(bank.compose([1, 0], f32::NAN, 0.05, &mut [0.0; 4]).is_err());
}

#[test]
fn fourier_composition_follows_owner_command_order() {
    let original = bank();
    let mut reordered = original.clone();
    reordered.positions.reverse();
    let mut a = [0.0; 4];
    let mut b = [0.0; 4];
    original.compose([1, 0], 45.0, 0.05, &mut a).unwrap();
    reordered.compose([1, 0], 45.0, 0.05, &mut b).unwrap();
    a.reverse();
    assert_eq!(a, b);
}
