use super::tests::{binding, ready};
use super::*;

#[test]
fn controlled_actuators_restrict_shapes_and_preserve_observed_baseline() {
    let (_, snapshot) = ready();
    let mut declared = binding();
    declared.controlled_actuators = Some(vec![true, false]);
    let mut control = ShapeControl::new(declared, 2, "µm OPD").unwrap();
    control.reconcile_source(Some(crate::client::NodeIdentity::new(
        crate::client::ConnectionGeneration(1),
        7,
    )));
    control.reconcile(&snapshot, Some(&[0.01, -0.0]));
    control.edit(&snapshot, true, |mut edit| {
        edit.manual[1] = 5.0;
        *edit.coefficients_mut().next().unwrap().1 = 0.02;
        true
    });
    assert!((control.draft()[0] - 0.03).abs() < 1e-6);
    assert_eq!(control.draft()[1].to_bits(), (-0.0_f32).to_bits());
    assert_eq!(control.manual()[1].to_bits(), (-0.0_f32).to_bits());
    assert!(control.has_queued_edit());
    assert!(control.binding().controls_actuator(0));
    assert!(!control.binding().controls_actuator(1));
    assert!(!control.binding().controls_actuator(2));
}

#[test]
fn queued_shape_cannot_overwrite_changed_unselected_zero_bits() {
    let (_, snapshot) = ready();
    let mut declared = binding();
    declared.controlled_actuators = Some(vec![true, false]);
    let mut control = ShapeControl::new(declared, 2, "µm OPD").unwrap();
    control.reconcile_source(Some(crate::client::NodeIdentity::new(
        crate::client::ConnectionGeneration(1),
        7,
    )));
    control.reconcile(&snapshot, Some(&[0.01, -0.0]));
    control.edit(&snapshot, true, |edit| {
        edit.manual[0] = 0.02;
        true
    });
    assert!(control.has_queued_edit());
    control.reconcile(&snapshot, Some(&[0.01, 0.0]));
    assert!(!control.has_queued_edit());
    assert!(control.take_live_edit(&snapshot, true, 1.0).is_none());
    assert_eq!(control.draft()[1].to_bits(), 0.0_f32.to_bits());
}

#[test]
fn controlled_mask_rejects_wrong_size_empty_selection_and_invisible_modes() {
    for mask in [vec![true], vec![true, true, false], vec![false, false]] {
        let mut declared = binding();
        declared.controlled_actuators = Some(mask);
        assert!(ShapeControl::new(declared, 2, "µm OPD").is_err());
    }
    let mut declared = binding();
    declared.controlled_actuators = Some(vec![true, false]);
    sampled_modes(&mut declared)[0].values = vec![0.0, 1.0];
    assert!(ShapeControl::new(declared, 2, "µm OPD").is_err());
}

#[test]
fn analytic_modes_normalize_over_controlled_actuators_only() {
    let mut declared = binding();
    declared.parameter.shape = vec![4];
    declared.controlled_actuators = Some(vec![true, true, false, false]);
    declared.bases[0].normalization = "sampled_peak".into();
    declared.bases[0].definition = BasisDefinition::Zernike(ZernikeControlBinding {
        positions: vec![[-0.5, 0.0], [0.5, 0.0], [-1.0, 0.0], [1.0, 0.0]],
        modes: vec![ZernikeMode {
            name: "Tilt".into(),
            n: 1,
            m: 1,
        }],
    });
    let control = ShapeControl::new(declared.clone(), 4, "µm OPD").unwrap();
    assert_eq!(control.modes[0].values, [-1.0, 1.0, 0.0, 0.0]);
    declared.bases[0].normalization = "sampled_rms".into();
    declared.bases[0].definition = BasisDefinition::Fourier(FourierControlBinding {
        axis_units: "cycles / source axis".into(),
        positions: vec![[0.0, 0.0], [0.125, 0.0], [0.25, 0.0], [0.375, 0.0]],
        frequencies: vec![[1, 0]],
    });
    let mut control = ShapeControl::new(declared, 4, "µm OPD").unwrap();
    control.edit(&RtcSnapshot::default(), false, |mut edit| {
        let BasisEdit::Fourier { contribution, .. } = edit.bases_mut().next().unwrap() else {
            panic!("Fourier basis")
        };
        contribution.amplitude = 0.02;
        contribution.phase_degrees = 45.0;
        false
    });
    let rms = ((control.draft()[0].powi(2) + control.draft()[1].powi(2)) / 2.0).sqrt();
    assert!((rms - 0.02).abs() < 1e-6);
    assert_eq!(&control.draft()[2..], &[0.0, 0.0]);
}

pub(super) fn fourier_control() -> (ShapeControl, RtcSnapshot) {
    let (_, snapshot) = ready();
    let mut declared = binding();
    declared.parameter.shape = vec![4];
    declared.controlled_actuators = Some(vec![true, true, false, true]);
    sampled_modes(&mut declared)[0].values = vec![1.0, -1.0, 1.0, -1.0];
    let mut fourier = declared.bases[0].clone();
    fourier.id = "fourier".into();
    fourier.normalization = "sampled_rms".into();
    fourier.definition = BasisDefinition::Fourier(FourierControlBinding {
        axis_units: "cycles / source axis".into(),
        positions: vec![[0.0, 0.0], [0.125, 0.05], [0.25, 0.1], [0.375, 0.225]],
        frequencies: vec![[1, 0], [1, 1]],
    });
    declared.bases.push(fourier);
    let mut control = ShapeControl::new(declared, 4, "µm OPD").unwrap();
    control.reconcile_source(Some(crate::client::NodeIdentity::new(
        crate::client::ConnectionGeneration(1),
        7,
    )));
    control.reconcile(&snapshot, Some(&[0.01, 0.02, -0.0, 0.04]));
    (control, snapshot)
}

#[test]
fn selected_fourier_phase_has_rms_amplitude_on_controlled_channels() {
    let (mut control, snapshot) = fourier_control();
    for (frequency, phase) in [([1, 0], 45.0), ([1, 1], -30.0), ([1, 1], 90.0)] {
        control.edit(&snapshot, true, |mut edit| {
            *edit.coefficients_mut().next().unwrap().1 = 0.005;
            let BasisEdit::Fourier { contribution, .. } = edit.bases_mut().nth(1).unwrap() else {
                panic!("Fourier basis")
            };
            *contribution = FourierContribution {
                frequency,
                phase_degrees: phase,
                amplitude: 0.02,
            };
            true
        });
        let positions = [[0.0_f64, 0.0], [0.125, 0.05], [0.25, 0.1], [0.375, 0.225]];
        let sample = |[x, y]: [f64; 2]| {
            (std::f64::consts::TAU * (f64::from(frequency[0]) * x + f64::from(frequency[1]) * y)
                + f64::from(phase).to_radians())
            .sin()
        };
        let norm = ([0, 1, 3]
            .iter()
            .map(|&index| sample(positions[index]).powi(2))
            .sum::<f64>()
            / 3.0)
            .sqrt();
        let baseline = [0.015, 0.015, -0.0, 0.035];
        let mut energy = 0.0;
        for index in [0, 1, 3] {
            let residual = f64::from(control.draft()[index]) - baseline[index];
            assert!((residual - 0.02 * sample(positions[index]) / norm).abs() < 1e-7);
            energy += residual * residual;
        }
        assert!(((energy / 3.0).sqrt() - 0.02).abs() < 1e-7);
        assert_eq!(control.draft()[2].to_bits(), (-0.0_f32).to_bits());
        assert_eq!(control.coefficients(), &[0.005]);
        assert_eq!(control.manual(), &[0.01, 0.02, -0.0, 0.04]);
    }
}

#[test]
fn invalid_fourier_edit_retains_selection_and_external_rebase_clears_amplitude() {
    let (mut control, snapshot) = fourier_control();
    control.edit(&snapshot, true, |mut edit| {
        let BasisEdit::Fourier { contribution, .. } = edit.bases_mut().nth(1).unwrap() else {
            panic!("Fourier basis")
        };
        contribution.amplitude = 0.02;
        true
    });
    let previous = control.fourier.clone();
    let draft = control.draft().to_vec();
    for invalid in 0..4 {
        control.edit(&snapshot, true, |mut edit| {
            let BasisEdit::Fourier { contribution, .. } = edit.bases_mut().nth(1).unwrap() else {
                panic!("Fourier basis")
            };
            match invalid {
                0 => contribution.frequency = [7, 7],
                1 => contribution.amplitude = f32::NAN,
                2 => contribution.amplitude = 1.0,
                _ => contribution.phase_degrees = f32::INFINITY,
            }
            true
        });
        assert_eq!(control.fourier, previous);
        assert_eq!(control.draft(), draft);
        assert!(!control.has_queued_edit());
        assert!(control.take_live_edit(&snapshot, true, 1.0).is_none());
    }
    let observed = [0.02, 0.03, -0.0, 0.05];
    control.reconcile(&snapshot, Some(&observed));
    assert_eq!(control.fourier[1].unwrap().amplitude, 0.0);
    assert_eq!(control.draft(), observed);
    control.edit(&snapshot, true, |_| false);
    assert!(!control.has_queued_edit());
    assert_eq!(control.draft(), observed);
}

#[test]
fn constructor_validates_binding_and_prepares_fixed_length_state() {
    let mut invalid = binding();
    invalid.parameter.shape.clear();
    assert!(ShapeControl::new(invalid, 2, "µm OPD").is_err());

    let mut invalid = binding();
    invalid.parameter.shape = vec![0];
    assert!(ShapeControl::new(invalid, 2, "µm OPD").is_err());

    let mut invalid = binding();
    invalid.parameter.shape = vec![1, 2];
    assert!(ShapeControl::new(invalid, 2, "µm OPD").is_err());

    assert!(ShapeControl::new(binding(), 3, "µm OPD").is_err());
    assert!(ShapeControl::new(binding(), 2, "nm OPD").is_err());

    let mut invalid = binding();
    invalid.parameter.schema = "other/schema".into();
    assert!(ShapeControl::new(invalid, 2, "µm OPD").is_err());

    let mut invalid = binding();
    invalid.bases[0].coefficient_limit = f32::INFINITY;
    assert!(ShapeControl::new(invalid, 2, "µm OPD").is_err());

    let mut invalid = binding();
    sampled_modes(&mut invalid)[0].values[0] = f32::NAN;
    assert!(ShapeControl::new(invalid, 2, "µm OPD").is_err());

    let mut invalid = binding();
    let duplicate = sampled_modes(&mut invalid)[0].clone();
    sampled_modes(&mut invalid).push(duplicate);
    assert!(ShapeControl::new(invalid, 2, "µm OPD").is_err());

    let mut invalid = binding();
    sampled_modes(&mut invalid)[0].name = "  ".into();
    assert!(ShapeControl::new(invalid, 2, "µm OPD").is_err());

    let mut invalid = binding();
    sampled_modes(&mut invalid)[0].values.pop();
    assert!(ShapeControl::new(invalid, 2, "µm OPD").is_err());

    let control = ShapeControl::new(binding(), 2, "µm OPD").unwrap();
    assert_eq!(control.manual().len(), 2);
    assert_eq!(control.draft().len(), 2);
    assert_eq!(control.coefficients().len(), 1);
}

#[test]
fn constructor_rejects_command_count_above_native_dimension_range() {
    let Some(count) = usize::try_from(u32::MAX)
        .ok()
        .and_then(|maximum| maximum.checked_add(3))
    else {
        // No usize value can exceed the native dimension range on this target.
        return;
    };
    // This count would alias the declared dimension 2 through an unchecked u32 cast.
    let mut declared = binding();
    declared.bases.clear();
    assert!(declared.validate(count, "µm OPD").is_err());
    assert!(ShapeControl::new(declared, count, "µm OPD").is_err());
}

#[test]
fn scoped_edits_compose_without_changing_fixed_lengths_or_binding() {
    let (mut control, snapshot) = ready();
    let original_binding = control.binding().clone();
    let coefficient_count = control.coefficients().len();
    let manual_count = control.manual().len();

    control.edit(&snapshot, true, |edit| {
        edit.manual[0] = 0.03;
        false
    });
    assert!((control.draft()[0] - 0.03).abs() < 1.0e-6);
    assert!((control.draft()[1] - 0.02).abs() < 1.0e-6);
    assert!(!control.has_queued_edit());

    control.edit(&snapshot, true, |mut edit| {
        *edit.coefficients_mut().next().unwrap().1 = 0.01;
        true
    });
    assert!((control.draft()[0] - 0.04).abs() < 1.0e-6);
    assert!((control.draft()[1] - 0.01).abs() < 1.0e-6);

    control.edit(&snapshot, true, |edit| {
        edit.manual[1] = 0.06;
        true
    });
    assert!((control.draft()[0] - 0.04).abs() < 1.0e-6);
    assert!((control.draft()[1] - 0.05).abs() < 1.0e-6);
    assert_eq!(control.manual().len(), manual_count);
    assert_eq!(control.coefficients().len(), coefficient_count);
    assert_eq!(control.binding(), &original_binding);
    assert!(control.has_queued_edit());
}

#[test]
fn rejected_live_edit_still_composes_but_does_not_queue() {
    let (mut disconnected, _snapshot) = ready();
    disconnected.edit(&RtcSnapshot::default(), true, |edit| {
        edit.manual[0] = 0.03;
        true
    });
    assert!((disconnected.draft()[0] - 0.03).abs() < 1.0e-6);
    assert!(!disconnected.has_queued_edit());

    let (mut session_mismatch, snapshot) = ready();
    session_mismatch.edit(&snapshot, false, |edit| {
        edit.manual[0] = 0.03;
        true
    });
    assert!((session_mismatch.draft()[0] - 0.03).abs() < 1.0e-6);
    assert!(!session_mismatch.has_queued_edit());
}

fn sampled_modes(binding: &mut ShapeControlBinding) -> &mut Vec<ShapeMode> {
    let BasisDefinition::Sampled { modes, .. } = &mut binding.bases[0].definition else {
        panic!("sampled fixture")
    };
    modes
}

#[test]
fn all_basis_definitions_prepare_in_order_and_sum_with_manual_offsets() {
    let mut declared = binding();
    declared.parameter.shape = vec![4];
    sampled_modes(&mut declared)[0].values = vec![1.0, -1.0, 1.0, -1.0];
    let mut zernike = declared.bases[0].clone();
    zernike.id = "zernike".into();
    zernike.normalization = "sampled_peak".into();
    zernike.definition = BasisDefinition::Zernike(ZernikeControlBinding {
        positions: vec![[-1.0, 0.0], [0.0, 0.0], [1.0, 0.0], [0.0, 0.5]],
        modes: vec![
            ZernikeMode {
                name: "Piston".into(),
                n: 0,
                m: 0,
            },
            ZernikeMode {
                name: "Tilt".into(),
                n: 1,
                m: 1,
            },
        ],
    });
    let mut fourier = zernike.clone();
    fourier.id = "fourier".into();
    fourier.normalization = "sampled_rms".into();
    fourier.definition = BasisDefinition::Fourier(FourierControlBinding {
        axis_units: "cycles / source axis".into(),
        positions: vec![[0.0, 0.0], [0.25, 0.0], [0.5, 0.0], [-0.25, 0.0]],
        frequencies: vec![[1, 0]],
    });
    declared.bases.extend([zernike, fourier]);
    let mut control = ShapeControl::new(declared, 4, "µm OPD").unwrap();
    control.edit(&RtcSnapshot::default(), false, |mut edit| {
        edit.manual.copy_from_slice(&[0.1, 0.2, 0.3, 0.4]);
        let expected_names = ["Mode", "Piston", "Tilt"];
        for (((mode, coefficient), name), weight) in edit
            .coefficients_mut()
            .zip(expected_names)
            .zip([0.02, 0.005, 0.01])
        {
            assert_eq!(mode.name, name);
            *coefficient = weight;
        }
        let BasisEdit::Fourier { contribution, .. } = edit.bases_mut().nth(2).unwrap() else {
            panic!("Fourier basis")
        };
        contribution.amplitude = 0.05;
        contribution.phase_degrees = 36.869896;
        false
    });
    let q = std::f32::consts::SQRT_2;
    let expected = [
        0.1 + 0.02 + 0.005 - 0.01 + 0.03 * q,
        0.2 - 0.02 + 0.005 + 0.04 * q,
        0.3 + 0.02 + 0.005 + 0.01 - 0.03 * q,
        0.4 - 0.02 + 0.005 - 0.04 * q,
    ];
    for (actual, expected) in control.draft().iter().zip(expected) {
        assert!((*actual - expected).abs() < 1e-6);
    }
    assert_eq!(control.coefficients(), [0.02, 0.005, 0.01]);
    assert!(!control.has_queued_edit());
}

#[test]
fn basis_identity_units_normalization_hash_and_bounds_are_checked() {
    for invalid in 0..9 {
        let mut declared = binding();
        match invalid {
            0 => declared.bases[0].id.clear(),
            1 => declared.bases[0].units = "nm OPD".into(),
            2 => declared.bases[0].normalization = "sampled_rms".into(),
            3 => declared.bases[0].name = "a".repeat(129),
            4 => {
                let duplicate = declared.bases[0].clone();
                declared.bases.push(duplicate);
            }
            5 => {
                declared.bases = (0..17)
                    .map(|i| {
                        let mut b = declared.bases[0].clone();
                        b.id = format!("basis-{i}");
                        b
                    })
                    .collect();
            }
            6 => sampled_modes(&mut declared).clear(),
            7 => {
                let mode = sampled_modes(&mut declared)[0].clone();
                *sampled_modes(&mut declared) = (0..65)
                    .map(|i| {
                        let mut m = mode.clone();
                        m.name = i.to_string();
                        m
                    })
                    .collect();
            }
            _ => {
                let BasisDefinition::Sampled {
                    artifact_sha256, ..
                } = &mut declared.bases[0].definition
                else {
                    unreachable!()
                };
                *artifact_sha256 = "A".repeat(64);
            }
        }
        assert!(
            ShapeControl::new(declared, 2, "µm OPD").is_err(),
            "admitted invalid case {invalid}"
        );
    }
    assert!(validate_shape_definition(2, "µm OPD", &[], None).is_ok());
    let mut empty = binding();
    empty.bases.clear();
    assert!(ShapeControl::new(empty, 2, "µm OPD").is_err());
    assert!(
        serde_json::from_value::<Basis>(serde_json::json!({"id":"x", "family":"modal"})).is_err()
    );
}

#[test]
fn sampled_basis_rejects_an_identically_zero_row() {
    let mut declared = binding();
    sampled_modes(&mut declared)[0].values.fill(0.0);
    assert!(ShapeControl::new(declared, 2, "µm OPD").is_err());
}

#[test]
fn owner_prose_and_strict_basis_ids_follow_the_publication_contract() {
    let mut declared = binding();
    declared.bases[0].name = "Multiline\nbasis".into();
    assert!(ShapeControl::new(declared.clone(), 2, "µm OPD").is_ok());
    for id in ["Upper", "1basis", "has space", "bad/id", "nul\0id"] {
        declared.bases[0].id = id.into();
        assert!(ShapeControl::new(declared.clone(), 2, "µm OPD").is_err());
    }
}

#[test]
fn shape_parameter_schemas_require_their_explicit_opd_units() {
    for (schema, units, scale) in [
        (crate::schemas::PDM_ENGINEERING_OFFSET_V1, "µm OPD", 1.0),
        (REQUESTED_PDM_COMMAND_OPD_M_V1, "m OPD", 1e-6),
        (crate::schemas::REQUESTED_PDM_COMMAND_V1, "m OPD", 1e-6),
        (crate::schemas::REQUESTED_PDM_COMMAND_V1, "µm OPD", 1.0),
    ] {
        let mut declared = binding();
        declared.parameter.schema = schema.into();
        declared.parameter.units = Some(units.into());
        declared.bases[0].units = units.into();
        declared.bases[0].coefficient_limit *= scale;
        assert!(ShapeControl::new(declared.clone(), 2, units).is_ok());
        let other_units = if units == "m OPD" { "µm OPD" } else { "m OPD" };
        assert!(ShapeControl::new(declared.clone(), 2, other_units).is_err());
        declared.parameter.units = Some(other_units.into());
        declared.bases[0].units = other_units.into();
        assert_eq!(
            ShapeControl::new(declared, 2, other_units).is_ok(),
            schema == crate::schemas::REQUESTED_PDM_COMMAND_V1
        );
    }
}
