use super::*;

fn positions() -> Vec<[f64; 2]> {
    (-4..=4)
        .flat_map(|iy| (-4..=4).map(move |ix| [ix as f64 / 8.0, iy as f64 / 8.0]))
        .collect()
}

fn mode(name: &str, n: u8, m: i8) -> ZernikeMode {
    ZernikeMode {
        name: name.into(),
        n,
        m,
    }
}

fn shape_binding(count: usize) -> ShapeControlBinding {
    ShapeControlBinding {
        controlled_actuators: None,
        parameter: crate::artifact::ParameterBinding {
            title: "Offset".into(),
            graph: "rtc".into(),
            parameter: "engineering-offset".into(),
            shape: vec![count as u32],
            layout: crate::artifact::ArrayLayout::RowMajor,
            schema: crate::schemas::PDM_ENGINEERING_OFFSET_V1.into(),
            units: Some("µm OPD".into()),
        },
        bases: vec![Basis {
            id: "zernike".into(),
            name: "Zernike".into(),
            units: "µm OPD".into(),
            coefficient_limit: 0.05,
            normalization: "sampled_peak".into(),
            definition: BasisDefinition::Zernike(ZernikeControlBinding {
                positions: positions(),
                modes: vec![mode("Focus", 2, 0)],
            }),
        }],
    }
}

fn reference(n: u8, m: i8, [x, y]: [f64; 2]) -> f64 {
    let r2 = x * x + y * y;
    match (n, m) {
        (0, 0) => 1.0,
        (1, 1) => x,
        (1, -1) => y,
        (2, 0) => 2.0 * r2 - 1.0,
        (2, 2) => x * x - y * y,
        (2, -2) => 2.0 * x * y,
        (3, 1) => (3.0 * r2 - 2.0) * x,
        (3, -1) => (3.0 * r2 - 2.0) * y,
        (4, 0) => 6.0 * r2 * r2 - 6.0 * r2 + 1.0,
        _ => panic!("reference polynomial not listed"),
    }
}

#[test]
fn declared_subset_order_and_names_survive_decode_and_prepare() {
    let json = serde_json::json!({
        "positions": positions(),
        "modes": [
            {"name": "Focus", "n": 2, "m": 0},
            {"name": "Horizontal tilt", "n": 1, "m": 1},
            {"name": "Primary coma", "n": 3, "m": -1}
        ]
    });
    let binding: ZernikeControlBinding = serde_json::from_value(json).unwrap();
    let prepared = binding.prepare(binding.positions.len()).unwrap();
    assert_eq!(
        prepared.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(),
        ["Focus", "Horizontal tilt", "Primary coma"]
    );
    assert_eq!(
        prepared.iter().map(|m| m.values.len()).collect::<Vec<_>>(),
        [81; 3]
    );
}

#[test]
fn peak_normalization_matches_independent_low_order_cartesian_polynomials() {
    let positions = positions();
    let cases = [
        ("Piston", 0, 0),
        ("Tip", 1, 1),
        ("Tilt", 1, -1),
        ("Defocus", 2, 0),
        ("Astigmatism 0", 2, 2),
        ("Astigmatism 45", 2, -2),
        ("Coma x", 3, 1),
        ("Coma y", 3, -1),
        ("Spherical", 4, 0),
    ];
    let binding = ZernikeControlBinding {
        positions: positions.clone(),
        modes: cases
            .iter()
            .map(|(name, n, m)| mode(name, *n, *m))
            .collect(),
    };
    let prepared = binding.prepare(positions.len()).unwrap();
    for ((_, n, m), actual) in cases.iter().zip(prepared) {
        let expected: Vec<f32> = positions
            .iter()
            .map(|&p| reference(*n, *m, p) as f32)
            .collect();
        let peak = expected.iter().fold(0.0_f32, |a, b| a.max(b.abs()));
        for (a, e) in actual.values.iter().zip(expected) {
            assert!(
                (*a - e / peak).abs() < 2e-6,
                "({n}, {m}) actual={a}, expected={}",
                e / peak
            );
        }
        assert!((actual.values.iter().fold(0.0_f32, |a, b| a.max(b.abs())) - 1.0).abs() < 1e-6);
    }
}

#[test]
fn invalid_orders_names_duplicates_and_sample_dimensions_are_rejected() {
    let positions = positions();
    let valid = |modes| ZernikeControlBinding {
        positions: positions.clone(),
        modes,
    };
    for modes in [
        vec![],
        vec![mode("", 0, 0)],
        vec![mode("   ", 0, 0)],
        vec![mode("same", 0, 0), mode("same", 1, 1)],
        vec![mode("same", 1, 1), mode("other", 1, 1)],
        vec![mode("bad parity", 2, 1)],
        vec![mode("m too large", 2, 3)],
        vec![mode("too high", 13, 1)],
    ] {
        assert!(valid(modes).validate(positions.len()).is_err());
    }
    assert!(
        valid(vec![mode("good", 0, 0)])
            .validate(positions.len() + 1)
            .is_err()
    );
    let mut mismatched = shape_binding(positions.len() + 1);
    assert!(mismatched.validate(positions.len(), "µm OPD").is_err());
    mismatched = shape_binding(positions.len());
    assert!(mismatched.validate(positions.len() + 1, "µm OPD").is_err());
}

#[test]
fn mode_identity_is_explicit_nm_and_unknown_fields_are_rejected() {
    let decoded: ZernikeMode = serde_json::from_str(r#"{"name":"Focus","n":2,"m":0}"#).unwrap();
    assert_eq!(decoded, mode("Focus", 2, 0));
    assert!(
        serde_json::from_str::<ZernikeMode>(r#"{"name":"Focus","n":2,"m":0,"index":4}"#).is_err()
    );
}
