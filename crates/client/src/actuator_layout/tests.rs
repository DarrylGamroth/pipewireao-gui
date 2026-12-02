use super::*;

pub(crate) const STUDY: &str = r#"
schema_version: 1
name: "Source-grid study"
command_order: "Owner command-vector order"
axis_labels: ["source column", "source row"]
grid_shape: [4, 3]
command_positions: [[4, 3], [1, 1], [2, 3]]
"#;

#[test]
fn preserves_command_order_without_row_major_sorting() {
    let layout = ActuatorLayout::parse(STUDY).unwrap();
    assert_eq!(layout.command_positions(), &[[4, 3], [1, 1], [2, 3]]);
    assert_eq!(layout.grid_shape(), [4, 3]);
    assert_eq!(layout.axis_labels()[0], "source column");
    let json = serde_json::to_string(&layout).unwrap();
    assert!(!json.contains("provenance"));
    assert_eq!(
        serde_json::from_str::<ActuatorLayout>(&json).unwrap(),
        layout
    );
    assert_eq!(layout.axis_labels()[1], "source row");
}

#[test]
fn rejects_malformed_unknown_missing_and_wrong_version_input() {
    for input in [
        "not YAML",
        &STUDY.replace(": ", " = "),
        &format!("{STUDY}\nvalues: [0.0]"),
        &STUDY.replace("schema_version: 1", "schema_version: 2"),
        &STUDY.replace("schema_version: 1", "schema_version: -1"),
        &STUDY.replace("grid_shape: [4, 3]", ""),
        &STUDY.replace(
            "axis_labels: [\"source column\", \"source row\"]",
            "axis_labels: [\"x\"]",
        ),
    ] {
        assert!(ActuatorLayout::parse(input).is_err(), "Accepted {input}");
    }
}

#[test]
fn rejects_invalid_bounds_duplicates_and_empty_metadata() {
    for (original, replacement) in [
        ("grid_shape: [4, 3]", "grid_shape: [0, 3]"),
        ("grid_shape: [4, 3]", "grid_shape: [4097, 3]"),
        ("[[4, 3], [1, 1], [2, 3]]", "[]"),
        ("[[4, 3], [1, 1], [2, 3]]", "[[0, 1]]"),
        ("[[4, 3], [1, 1], [2, 3]]", "[[1, 4]]"),
        ("[[4, 3], [1, 1], [2, 3]]", "[[1, 1], [1, 1]]"),
        ("name: \"Source-grid study\"", "name: \" \""),
    ] {
        assert!(ActuatorLayout::parse(&STUDY.replace(original, replacement)).is_err());
    }
    let oversized_metadata = STUDY.replace("Source-grid study", &"a".repeat(4097));
    assert!(ActuatorLayout::parse(&oversized_metadata).is_err());
    assert!(ActuatorLayout::parse(&" ".repeat(MAX_LAYOUT_BYTES + 1)).is_err());
    let too_many = (1..=4097)
        .map(|index| format!("[{}, 1]", index))
        .collect::<Vec<_>>()
        .join(",");
    assert!(
        ActuatorLayout::parse(&STUDY.replace("[[4, 3], [1, 1], [2, 3]]", &format!("[{too_many}]")))
            .is_err()
    );
}

#[test]
fn accepts_exact_metadata_grid_and_actuator_limits() {
    let positions = (1..=4096)
        .map(|index| format!("[{index}, 1]"))
        .collect::<Vec<_>>()
        .join(",");
    let input = STUDY
        .replace("Source-grid study", &"a".repeat(4096))
        .replace("grid_shape: [4, 3]", "grid_shape: [4096, 4096]")
        .replace("[[4, 3], [1, 1], [2, 3]]", &format!("[{positions}]"));
    assert_eq!(
        ActuatorLayout::parse(&input)
            .unwrap()
            .command_positions()
            .len(),
        4096
    );
}
