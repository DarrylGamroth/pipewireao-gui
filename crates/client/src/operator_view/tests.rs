use std::num::NonZeroUsize;

use super::*;

fn limits() -> ConfigLimits {
    ConfigLimits {
        max_views: NonZeroUsize::new(8).unwrap(),
        max_identifier_bytes: NonZeroUsize::new(96).unwrap(),
        max_title_bytes: NonZeroUsize::new(160).unwrap(),
    }
}

#[test]
fn layout_presets_resolve_ordered_views_and_reject_ambiguous_references() {
    use crate::workspace::{
        PanelTab,
        arrange::{Layout, LayoutPanel, Template},
    };
    let document = r#"schema_version: 11
view:
  - {kind: ndarray, id: a, title: A, source: {node_name: detector, media_name: pixels}}
  - {kind: ndarray, id: b, title: B, source: {node_name: camera, media_name: pixels}}
"#;
    assert!(
        parse_and_validate(document, limits())
            .unwrap()
            .layout_presets()
            .is_empty()
    );
    let preset = "{name: Observing, template: two_columns, views: [b, a]}";
    let parse = |entries: &str| {
        parse_and_validate(&format!("{document}layout_preset: [{entries}]"), limits())
    };
    let parsed = parse(preset).unwrap();
    assert_eq!(
        parsed.layout_presets()[0].layout(),
        Layout {
            template: Template::TwoColumns,
            panels: ["b", "a"]
                .map(|id| LayoutPanel::Tab(PanelTab::View(id.into())))
                .into(),
        }
    );
    for wrong in ["[]", "[b, x]", "[a, a]"] {
        assert!(parse(&preset.replace("[b, a]", wrong)).is_err());
    }
    assert!(parse(&format!("{preset}, {preset}")).is_err());
    let too_many = (0..=limits().max_views.get())
        .map(|i| preset.replace("Observing", &format!("Preset {i}")))
        .collect::<Vec<_>>()
        .join(", ");
    assert!(parse(&too_many).is_err());
    assert!(parse(&preset.replace("Observing", "' '")).is_err());
    assert!(parse(&preset.replace("Observing", "' Observing'")).is_err());
    assert!(parse(&preset.replace("two_columns", "circular")).is_err());
}

#[test]
fn measurement_defaults_are_typed_ordered_and_optional() {
    let source = r#"
schema_version: 11
view:
- kind: "ndarray"
  id: "focal"
  title: "Focal image"
  source: { node_name: "science", media_name: "image" }
  egui: { open_on_start: true, colormap: "viridis", preserve_square_elements: true, measurements: { scope: "whole_image", selected: ["minimum", "maximum", "mean", "standard_deviation", "finite_sample_count"] } }
"#;
    let document = parse_and_validate(source, limits()).unwrap();
    let OperatorViewSpec::NdArray(view) = &document.views()[0] else {
        panic!("ndarray")
    };
    assert_eq!(
        view.egui.as_ref().unwrap().measurements.selected,
        vec![
            crate::array_display::RegionStatistic::Minimum,
            crate::array_display::RegionStatistic::Maximum,
            crate::array_display::RegionStatistic::Mean,
            crate::array_display::RegionStatistic::StandardDeviation,
            crate::array_display::RegionStatistic::FiniteSampleCount,
        ]
    );
    for invalid in [
        source.replace("\"maximum\"", "\"minimum\""),
        source.replace("\"maximum\"", "\"strehl\""),
        source.replace("whole_image", "viewport"),
        source.replace("selected: ", "unknown_selection: "),
    ] {
        assert!(parse_and_validate(&invalid, limits()).is_err());
    }
}

fn add_instance_suffix(value: &mut serde_json::Value, suffix: &str) {
    match value {
        serde_json::Value::Object(table) => {
            for (key, value) in table {
                if matches!(
                    key.as_str(),
                    "node_name" | "media_name" | "component" | "product"
                ) && let serde_json::Value::String(binding) = value
                {
                    binding.push_str(suffix);
                } else {
                    add_instance_suffix(value, suffix);
                }
            }
        }
        serde_json::Value::Array(values) => {
            for value in values {
                add_instance_suffix(value, suffix);
            }
        }
        _ => {}
    }
}

fn change_instance_defaults(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(table) => {
            for (key, value) in table {
                match (key.as_str(), value) {
                    (
                        "open_on_start"
                        | "preserve_square_pixels"
                        | "preserve_square_elements"
                        | "show_quiver",
                        serde_json::Value::Bool(value),
                    ) => *value = !*value,
                    ("colormap", serde_json::Value::String(value)) => {
                        *value = if value == "grayscale" {
                            "viridis"
                        } else {
                            "grayscale"
                        }
                        .to_owned();
                    }
                    ("presentation", serde_json::Value::String(value)) if value == "statistics" => {
                        *value = "graphical_handoff".to_owned();
                    }
                    (_, value) => change_instance_defaults(value),
                }
            }
        }
        serde_json::Value::Array(values) => {
            for value in values {
                change_instance_defaults(value);
            }
        }
        _ => {}
    }
}

#[test]
fn parses_the_repository_example() {
    let document = parse_and_validate(
        include_str!("../../../../config/operator-views.example.yaml"),
        limits(),
    )
    .unwrap();
    assert_eq!(document.schema_version(), OPERATOR_VIEW_SCHEMA_VERSION);
    assert_eq!(document.views().len(), 6);
    assert_eq!(document.overlays().len(), 2);
    assert_eq!(
        document.views()[0].overlay(),
        Some("high-order-wavefront-sensor")
    );
    assert_eq!(
        document.views()[1].overlay(),
        Some("high-order-wavefront-sensor")
    );
    assert_eq!(
        document.views()[4].overlay(),
        Some("pyramid-wavefront-sensor")
    );
    assert_eq!(
        document.views()[5].overlay(),
        Some("pyramid-wavefront-sensor")
    );
}

#[test]
fn parses_science_camera_pixel_template_without_inventing_science_view_kinds() {
    let document = parse_and_validate(
        include_str!("../../../../config/science-camera.example.yaml"),
        limits(),
    )
    .unwrap();
    assert_eq!(document.views().len(), 6);
    assert_eq!(document.groups().len(), 3);
    assert!(document.overlays().is_empty());
    assert!(matches!(
        document.views()[0],
        OperatorViewSpec::VideoSource(_)
    ));
    for view in &document.views()[1..] {
        assert!(matches!(view, OperatorViewSpec::NdArray(_)));
        assert!(view.overlay().is_none());
    }
    assert_eq!(document.views()[1].group(), Some("science-camera"));
    for view in &document.views()[2..] {
        assert_eq!(view.group(), Some("simulation"));
    }
    for view in &document.views()[3..] {
        let OperatorViewSpec::NdArray(view) = view else {
            unreachable!();
        };
        assert!(!view.egui.as_ref().unwrap().open_on_start);
    }
}

#[test]
fn parses_repeated_instances_of_every_closed_view_kind_with_independent_bindings_and_defaults() {
    let mut source: serde_json::Value = serde_yaml_ng::from_str(include_str!(
        "../../../../config/operator-views.example.yaml"
    ))
    .unwrap();
    let original_views = source["view"].as_array().unwrap().clone();
    let mut repeated_views = original_views.clone();
    for mut view in original_views.iter().cloned() {
        let table = view.as_object_mut().unwrap();
        let id = table["id"].as_str().unwrap().to_owned();
        table.insert(
            "id".to_owned(),
            serde_json::Value::String(format!("{id}-second")),
        );
        let title = table["title"].as_str().unwrap().to_owned();
        table.insert(
            "title".to_owned(),
            serde_json::Value::String(format!("{title} (second)")),
        );
        add_instance_suffix(&mut view, "-second");
        change_instance_defaults(&mut view);
        repeated_views.push(view);
    }
    source["view"] = serde_json::Value::Array(repeated_views);
    let encoded = serde_yaml_ng::to_string(&source).unwrap();
    let limits = ConfigLimits {
        max_views: NonZeroUsize::new(16).unwrap(),
        ..limits()
    };

    let document = parse_and_validate(&encoded, limits).unwrap();

    assert_eq!(document.views().len(), 12);
    for (first, second) in document
        .views()
        .split_at(6)
        .0
        .iter()
        .zip(&document.views()[6..])
    {
        assert_ne!(first.id(), second.id());
        assert!(second.id().ends_with("-second"));
        assert_ne!(first, second);
        match (first, second) {
            (OperatorViewSpec::VideoSource(first), OperatorViewSpec::VideoSource(second)) => {
                assert_ne!(first.title, second.title);
                assert_ne!(first.source, second.source);
                assert_ne!(first.egui, second.egui);
                assert_ne!(first.ratatui, second.ratatui);
            }
            (OperatorViewSpec::NdArray(first), OperatorViewSpec::NdArray(second)) => {
                assert_ne!(first.title, second.title);
                assert_ne!(first.source, second.source);
                assert_ne!(first.egui, second.egui);
                assert_ne!(first.ratatui, second.ratatui);
            }
            (
                OperatorViewSpec::DeformableMirrorActuatorMap(first),
                OperatorViewSpec::DeformableMirrorActuatorMap(second),
            ) => {
                assert_ne!(first.title, second.title);
                assert_ne!(first.layout, second.layout);
                assert_ne!(first.demanded, second.demanded);
                assert_ne!(first.applied, second.applied);
                assert_ne!(first.engineering_offset, second.engineering_offset);
                assert_ne!(first.egui, second.egui);
            }
            (
                OperatorViewSpec::ComponentStatus(first),
                OperatorViewSpec::ComponentStatus(second),
            ) => {
                assert_ne!(first.title, second.title);
                assert_ne!(first.component, second.component);
            }
            _ => panic!("repeated instance changed its closed semantic view kind"),
        }
    }
}

#[test]
fn rejects_unknown_fields_and_view_kinds() {
    let unknown_field = r#"
schema_version: 11
view:
- id: "image"
  kind: "video_source"
  title: "Image"
  unexpected: true
  source:
    node_name: "source"
    media_name: "image"
"#;
    assert!(matches!(
        parse_and_validate(unknown_field, limits()),
        Err(ConfigError::Decode(_))
    ));

    let unknown_kind = unknown_field
        .replace("kind: \"video_source\"", "kind: \"generic_widget\"")
        .replace("unexpected: true\n", "");
    assert!(matches!(
        parse_and_validate(&unknown_kind, limits()),
        Err(ConfigError::Decode(_))
    ));
}

#[test]
fn rejects_duplicate_view_id() {
    let source = r#"
schema_version: 11
view:
- id: "image"
  kind: "video_source"
  title: "Image"
  source:
    node_name: "source"
    media_name: "image"
- id: "image"
  kind: "ndarray"
  title: "Array"
  source:
    node_name: "source"
    media_name: "array"
"#;
    assert_eq!(
        parse_and_validate(source, limits()),
        Err(ConfigError::DuplicateViewId("image".to_owned()))
    );
}

#[test]
fn accepts_only_schema_version_11() {
    for version in [0, 5, 6, 7, 8, 9, 10, 12] {
        assert_eq!(
            parse_and_validate(&format!("schema_version: {version}\nview: []\n"), limits()),
            Err(ConfigError::UnsupportedSchemaVersion(version))
        );
    }
    assert!(parse_and_validate("schema_version: 11\nview: []\n", limits()).is_ok());
}

#[path = "tests/bindings.rs"]
mod bindings;

fn group_document(groups: &str, view_group: Option<&str>) -> String {
    let groups = groups.replace("group:\n", "");
    let groups = if groups.is_empty() {
        String::new()
    } else {
        format!("group:\n{groups}")
    };
    let group_field = view_group.map_or_else(String::new, |id| format!("  group: {id:?}\n"));
    format!(
        "schema_version: 11\n{groups}\nview:\n- id: \"image\"\n  kind: \"video_source\"\n  title: \"Image\"\n{group_field}  source:\n    node_name: \"source\"\n    media_name: \"image\"\n"
    )
}

#[test]
fn parses_nested_groups_with_forward_parent_references_and_separate_id_namespaces() {
    let source = group_document(
        "group:\n- id: \"image\"\n  title: \"Detector\"\n  parent: \"wfs\"\n- id: \"wfs\"\n  title: \"Wavefront sensors\"\n",
        Some("image"),
    );
    let document = parse_and_validate(&source, limits()).unwrap();
    assert_eq!(document.groups().len(), 2);
    assert_eq!(document.groups()[0].parent.as_deref(), Some("wfs"));
    assert_eq!(document.groups()[1].parent, None);
    assert_eq!(document.views()[0].group(), Some("image"));
    assert_eq!(document.views()[0].id(), "image");
}

#[test]
fn accepts_ungrouped_views() {
    let ungrouped = group_document("", None);
    let document = parse_and_validate(&ungrouped, limits()).unwrap();
    assert_eq!(document.schema_version(), 11);
    assert!(document.groups().is_empty());
    assert_eq!(document.views()[0].group(), None);
}

#[test]
fn every_view_kind_supports_optional_grouping() {
    let mut source: serde_json::Value = serde_yaml_ng::from_str(include_str!(
        "../../../../config/operator-views.example.yaml"
    ))
    .unwrap();
    for view in source["view"].as_array_mut().unwrap() {
        view.as_object_mut().unwrap().insert(
            "group".to_owned(),
            serde_json::Value::String("high-order-wfs".to_owned()),
        );
    }
    let document =
        parse_and_validate(&serde_yaml_ng::to_string(&source).unwrap(), limits()).unwrap();
    assert!(
        document
            .views()
            .iter()
            .all(|view| view.group() == Some("high-order-wfs"))
    );
    source.as_object_mut().unwrap().remove("group");
    for view in source["view"].as_array_mut().unwrap() {
        view.as_object_mut().unwrap().remove("group");
    }
    let ungrouped =
        parse_and_validate(&serde_yaml_ng::to_string(&source).unwrap(), limits()).unwrap();
    assert_eq!(ungrouped.views().len(), 6);
    assert!(ungrouped.groups().is_empty());
}

#[test]
fn rejects_duplicate_groups_and_unknown_references() {
    let group = "group:\n- id: \"wfs\"\n  title: \"WFS\"\n";
    assert_eq!(
        parse_and_validate(&group_document(&group.repeat(2), None), limits()),
        Err(ConfigError::DuplicateGroupId("wfs".to_owned()))
    );
    assert_eq!(
        parse_and_validate(&group_document(group, Some("missing")), limits()),
        Err(ConfigError::UnknownGroupId("missing".to_owned()))
    );
    assert_eq!(
        parse_and_validate(
            &group_document(&format!("{group}  parent: \"missing\"\n"), None),
            limits()
        ),
        Err(ConfigError::UnknownGroupId("missing".to_owned()))
    );
}

#[test]
fn rejects_self_parent_and_nested_parent_cycles() {
    for groups in [
        "group:\n- id: \"a\"\n  title: \"A\"\n  parent: \"a\"\n",
        "group:\n- id: \"a\"\n  title: \"A\"\n  parent: \"b\"\n- id: \"b\"\n  title: \"B\"\n  parent: \"c\"\n- id: \"c\"\n  title: \"C\"\n  parent: \"b\"\n",
    ] {
        assert!(matches!(
            parse_and_validate(&group_document(groups, None), limits()),
            Err(ConfigError::GroupCycle(_))
        ));
    }
}

#[test]
fn bounds_groups_independently_of_views() {
    let groups = "group:\n- id: \"a\"\n  title: \"A\"\n- id: \"b\"\n  title: \"B\"\n";
    let source = group_document(groups, None);
    assert!(
        parse_and_validate(
            &source,
            ConfigLimits {
                max_views: NonZeroUsize::new(2).unwrap(),
                ..limits()
            }
        )
        .is_ok()
    );
    assert_eq!(
        parse_and_validate(
            &source,
            ConfigLimits {
                max_views: NonZeroUsize::new(1).unwrap(),
                ..limits()
            }
        ),
        Err(ConfigError::TooManyGroups {
            actual: 2,
            maximum: 1
        })
    );
}

#[test]
fn validates_group_fields_with_existing_identifier_and_title_bounds() {
    for (groups, expected) in [
        (
            "group:\n- id: \"bad/id\"\n  title: \"A\"\n",
            ConfigError::InvalidIdentifier("bad/id".to_owned()),
        ),
        (
            "group:\n- id: \"a\"\n  title: \" \"\n",
            ConfigError::InvalidTitle(" ".to_owned()),
        ),
        (
            "group:\n- id: \"a\"\n  title: \"A\"\n  parent: \"bad/id\"\n",
            ConfigError::InvalidIdentifier("bad/id".to_owned()),
        ),
    ] {
        assert_eq!(
            parse_and_validate(&group_document(groups, None), limits()),
            Err(expected)
        );
    }
    let valid = group_document("group:\n- id: \"wfs\"\n  title: \"WFS\"\n", Some("wfs"));
    assert_eq!(
        parse_and_validate(
            &valid,
            ConfigLimits {
                max_identifier_bytes: NonZeroUsize::new(2).unwrap(),
                ..limits()
            }
        ),
        Err(ConfigError::InvalidIdentifier("wfs".to_owned()))
    );
    assert_eq!(
        parse_and_validate(
            &valid,
            ConfigLimits {
                max_title_bytes: NonZeroUsize::new(2).unwrap(),
                ..limits()
            }
        ),
        Err(ConfigError::InvalidTitle("WFS".to_owned()))
    );
    assert_eq!(
        parse_and_validate(&group_document("", Some("bad/id")), limits()),
        Err(ConfigError::InvalidIdentifier("bad/id".to_owned()))
    );
}

#[test]
fn rejects_unknown_group_fields_and_unsupported_grouped_versions() {
    let groups = "group:\n- id: \"wfs\"\n  title: \"WFS\"\n";
    assert!(matches!(
        parse_and_validate(
            &group_document(&format!("{groups}  role: \"device\"\n"), None),
            limits()
        ),
        Err(ConfigError::Decode(_))
    ));
    assert_eq!(
        parse_and_validate(
            &group_document(groups, Some("wfs"))
                .replace("schema_version: 11", "schema_version: 12"),
            limits()
        ),
        Err(ConfigError::UnsupportedSchemaVersion(12))
    );
}

fn overlay_declaration(id: &str) -> String {
    format!(
        "overlay:\n- id: {id:?}\n  kind: \"shack_hartmann_wavefront_sensor\"\n  layout:\n    component: \"wfs\"\n    product: \"layout\"\n  slopes:\n    component: \"wfs\"\n    product: \"slopes\"\n  flux:\n    component: \"wfs\"\n    product: \"flux\"\n  validity:\n    component: \"wfs\"\n    product: \"validity\"\n  egui:\n    show_quiver: true\n"
    )
}

fn overlay_document(overlays: &str, reference: Option<&str>) -> String {
    let overlays = overlays.replace("overlay:\n", "");
    let overlays = if overlays.trim().is_empty() || overlays.trim() == "overlay: []" {
        String::new()
    } else {
        format!("overlay:\n{overlays}")
    };
    let overlay_field = reference.map_or_else(String::new, |id| format!("  overlay: {id:?}\n"));
    format!(
        "schema_version: 11\n{overlays}\nview:\n- id: \"image\"\n  kind: \"video_source\"\n  title: \"Image\"\n{overlay_field}  source:\n    node_name: \"source\"\n    media_name: \"image\"\n"
    )
}

fn pyramid_overlay_declaration(id: &str) -> String {
    format!(
        "overlay:\n- id: {id:?}\n  kind: \"pyramid_wavefront_sensor\"\n  regions:\n    component: \"pwfs\"\n    product: \"regions\"\n  flux:\n    component: \"pwfs\"\n    product: \"flux\"\n  egui:\n    show_regions: true\n    show_region_centers: false\n"
    )
}

#[test]
fn parses_pyramid_overlay_bindings_and_display_defaults() {
    for kind in ["video_source", "ndarray"] {
        let source = overlay_document(&pyramid_overlay_declaration("pwfs"), Some("pwfs"))
            .replace("video_source", kind);
        let document = parse_and_validate(&source, limits()).unwrap();
        let overlay = &document.overlays()[0];
        assert_eq!(overlay.id(), "pwfs");
        assert_eq!(document.views()[0].overlay(), Some("pwfs"));
        let bindings = overlay.bindings();
        assert_eq!(bindings.len(), 2);
        assert_eq!(bindings[0].component, "pwfs");
        assert_eq!(bindings[0].product, "regions");
        assert_eq!(bindings[1].product, "flux");
        let OverlaySpec::PyramidWavefrontSensor(overlay) = overlay else {
            panic!("expected pyramid overlay");
        };
        let egui = overlay.egui.as_ref().unwrap();
        assert!(egui.show_regions);
        assert!(!egui.show_region_centers);
    }
}

#[test]
fn rejects_unknown_or_missing_pyramid_overlay_fields() {
    let declaration = pyramid_overlay_declaration("pwfs");
    for invalid in [
        declaration.replace(
            "  regions:\n    component: \"pwfs\"\n    product: \"regions\"\n",
            "",
        ),
        declaration.replace(
            "  flux:\n    component: \"pwfs\"\n    product: \"flux\"\n",
            "",
        ),
        declaration.replace(
            "product: \"regions\"",
            "product: \"regions\"\nunknown: true",
        ),
        declaration.replace("  regions:", "title: \"Detector\"\n  regions:"),
        declaration.replace("  regions:", "group: \"pwfs\"\n  regions:"),
        declaration.replace("  regions:", "unknown: true\n  regions:"),
        declaration.replace(
            "show_regions: true",
            "show_regions: true\nshow_quiver: true",
        ),
        declaration.replace(
            "show_regions: true",
            "show_regions: true\nopen_on_start: true",
        ),
        declaration.replace("show_region_centers: false", "unknown: false"),
        declaration.replace("show_region_centers: false", ""),
        declaration.replace("show_regions: true", "show_regions: \"true\""),
    ] {
        assert!(matches!(
            parse_and_validate(&overlay_document(&invalid, None), limits()),
            Err(ConfigError::Decode(_))
        ));
    }
    let standalone = format!(
        "schema_version: 11\n{}",
        declaration.replace("overlay", "view")
    );
    assert!(matches!(
        parse_and_validate(&standalone, limits()),
        Err(ConfigError::Decode(_))
    ));
}

#[test]
fn validates_pyramid_overlay_identifiers_and_shared_namespace() {
    let declaration = pyramid_overlay_declaration("pwfs");
    for invalid in [
        pyramid_overlay_declaration("bad/id"),
        declaration.replace("component: \"pwfs\"", "component: \"bad/id\""),
        declaration.replace("product: \"regions\"", "product: \"bad/id\""),
        declaration.replace("product: \"flux\"", "product: \"bad/id\""),
    ] {
        assert_eq!(
            parse_and_validate(&overlay_document(&invalid, None), limits()),
            Err(ConfigError::InvalidIdentifier("bad/id".to_owned()))
        );
    }
    let duplicate = format!(
        "{}{}",
        overlay_declaration("wfs"),
        pyramid_overlay_declaration("wfs")
    );
    assert_eq!(
        parse_and_validate(&overlay_document(&duplicate, None), limits()),
        Err(ConfigError::DuplicateOverlayId("wfs".to_owned()))
    );
    let document = overlay_document(
        &format!("{}{}", overlay_declaration("wfs"), declaration),
        Some("pwfs"),
    );
    assert_eq!(
        parse_and_validate(
            &document,
            ConfigLimits {
                max_views: NonZeroUsize::new(1).unwrap(),
                ..limits()
            }
        ),
        Err(ConfigError::TooManyOverlays {
            actual: 2,
            maximum: 1
        })
    );
    assert_eq!(
        parse_and_validate(
            &overlay_document(&pyramid_overlay_declaration("pwfs"), Some("missing")),
            limits()
        ),
        Err(ConfigError::UnknownOverlayId("missing".to_owned()))
    );
}

#[test]
fn pyramid_overlay_display_defaults_are_optional() {
    let declaration = pyramid_overlay_declaration("pwfs").replace(
        "  egui:\n    show_regions: true\n    show_region_centers: false\n",
        "",
    );
    let document =
        parse_and_validate(&overlay_document(&declaration, Some("pwfs")), limits()).unwrap();
    let OverlaySpec::PyramidWavefrontSensor(overlay) = &document.overlays()[0] else {
        panic!("expected pyramid overlay");
    };
    assert!(overlay.egui.is_none());
}

#[test]
fn round_trips_exact_overlay_specs_with_preview_declaration_fields() {
    let source = overlay_document(
        &format!(
            "{}{}",
            overlay_declaration("wfs"),
            pyramid_overlay_declaration("pwfs")
        ),
        None,
    );
    let document = parse_and_validate(&source, limits()).unwrap();
    for overlay in document.overlays() {
        let encoded = serde_yaml_ng::to_string(overlay).unwrap();
        let decoded: OverlaySpec = serde_yaml_ng::from_str(&encoded).unwrap();
        assert_eq!(&decoded, overlay);
        let value: serde_json::Value = serde_yaml_ng::from_str(&encoded).unwrap();
        for name in match overlay {
            OverlaySpec::ShackHartmannWavefrontSensor(_) => {
                vec!["layout", "slopes", "flux", "validity"]
            }
            OverlaySpec::PyramidWavefrontSensor(_) => vec!["regions", "flux"],
        } {
            let binding = value[name].as_object().unwrap();
            assert_eq!(binding.len(), 2);
            assert!(binding.contains_key("component"));
            assert!(binding.contains_key("product"));
        }
    }
}

#[test]
fn parses_egrabber_configuration_with_current_schema() {
    let document = parse_and_validate(
        include_str!("../../../../config/egrabber-video-source.yaml"),
        limits(),
    )
    .unwrap();
    assert_eq!(document.schema_version(), OPERATOR_VIEW_SCHEMA_VERSION);
    assert_eq!(document.views().len(), 1);
    assert!(document.overlays().is_empty());
}

#[test]
fn rejects_standalone_shack_hartmann_view_kind() {
    let source = format!(
        "schema_version: 11\n{}",
        overlay_declaration("wfs").replace("overlay", "view")
    );
    assert!(matches!(
        parse_and_validate(&source, limits()),
        Err(ConfigError::Decode(_))
    ));
}

#[test]
fn rejects_older_schema_versions_with_overlay_declarations_or_references() {
    for version in [5, 6, 7, 8, 9, 10] {
        for source in [
            overlay_document("overlay: []\n", None),
            overlay_document(&overlay_declaration("wfs"), None),
            overlay_document("", Some("wfs")),
            overlay_document("", Some("wfs")).replace("video_source", "ndarray"),
        ] {
            assert_eq!(
                parse_and_validate(
                    &source.replace("schema_version: 11", &format!("schema_version: {version}")),
                    limits()
                ),
                Err(ConfigError::UnsupportedSchemaVersion(version))
            );
        }
    }
}

#[test]
fn bounds_overlays_independently_of_views_and_groups() {
    let source = overlay_document(
        &format!("{}{}", overlay_declaration("a"), overlay_declaration("b")),
        Some("a"),
    );
    assert!(
        parse_and_validate(
            &source,
            ConfigLimits {
                max_views: NonZeroUsize::new(2).unwrap(),
                ..limits()
            }
        )
        .is_ok()
    );
    assert_eq!(
        parse_and_validate(
            &source,
            ConfigLimits {
                max_views: NonZeroUsize::new(1).unwrap(),
                ..limits()
            }
        ),
        Err(ConfigError::TooManyOverlays {
            actual: 2,
            maximum: 1
        })
    );
}

#[test]
fn rejects_duplicate_overlay_ids_and_unknown_pixel_references() {
    assert_eq!(
        parse_and_validate(
            &overlay_document(&overlay_declaration("wfs").repeat(2), None),
            limits()
        ),
        Err(ConfigError::DuplicateOverlayId("wfs".to_owned()))
    );
    for kind in ["video_source", "ndarray"] {
        assert_eq!(
            parse_and_validate(
                &overlay_document(&overlay_declaration("wfs"), Some("missing"))
                    .replace("video_source", kind),
                limits()
            ),
            Err(ConfigError::UnknownOverlayId("missing".to_owned()))
        );
    }
}

#[test]
fn validates_overlay_ids_bindings_and_references() {
    for (declaration, reference) in [
        (overlay_declaration("bad/id"), None),
        (
            overlay_declaration("wfs").replace("component: \"wfs\"", "component: \"bad/id\""),
            None,
        ),
        (
            overlay_declaration("wfs").replace("product: \"validity\"", "product: \"bad/id\""),
            None,
        ),
        (overlay_declaration("wfs"), Some("bad/id")),
    ] {
        assert_eq!(
            parse_and_validate(&overlay_document(&declaration, reference), limits()),
            Err(ConfigError::InvalidIdentifier("bad/id".to_owned()))
        );
    }
    assert_eq!(
        parse_and_validate(
            &overlay_document(&overlay_declaration("too-long"), None),
            ConfigLimits {
                max_identifier_bytes: NonZeroUsize::new(7).unwrap(),
                ..limits()
            }
        ),
        Err(ConfigError::InvalidIdentifier("too-long".to_owned()))
    );
}

#[test]
fn rejects_unknown_overlay_kinds_fields_and_panel_fields() {
    let declaration = overlay_declaration("wfs");
    for invalid in [
        declaration.replace("shack_hartmann_wavefront_sensor", "generic_widget"),
        declaration.replace("  layout:", "title: \"Detector\"\n  layout:"),
        declaration.replace("  layout:", "group: \"wfs\"\n  layout:"),
        declaration.replace("  layout:", "unexpected: true\n  layout:"),
        declaration.replace(
            "show_quiver: true",
            "show_quiver: true\nopen_on_start: true",
        ),
        declaration.replace("show_quiver: true", "show_quiver: true\nunexpected: true"),
        declaration.replace(
            "product: \"layout\"",
            "product: \"layout\"\nunexpected: true",
        ),
        declaration.replace(
            "  validity:\n    component: \"wfs\"\n    product: \"validity\"\n",
            "",
        ),
    ] {
        assert!(matches!(
            parse_and_validate(&overlay_document(&invalid, None), limits()),
            Err(ConfigError::Decode(_))
        ));
    }
    let source: serde_json::Value = serde_yaml_ng::from_str(include_str!(
        "../../../../config/operator-views.example.yaml"
    ))
    .unwrap();
    for index in [2, 3] {
        let mut invalid = source.clone();
        invalid["view"].as_array_mut().unwrap()[index]
            .as_object_mut()
            .unwrap()
            .insert(
                "overlay".to_owned(),
                serde_json::Value::String("wfs".to_owned()),
            );
        assert!(matches!(
            parse_and_validate(&serde_yaml_ng::to_string(&invalid).unwrap(), limits()),
            Err(ConfigError::Decode(_))
        ));
    }
}

#[test]
fn overlay_presentation_is_optional_and_identity_namespaces_are_separate() {
    let declaration = overlay_declaration("image").replace("  egui:\n    show_quiver: true\n", "");
    let source = overlay_document(&declaration, Some("image"));
    let document = parse_and_validate(&source, limits()).unwrap();
    assert_eq!(document.overlays()[0].id(), document.views()[0].id());
    let OverlaySpec::ShackHartmannWavefrontSensor(overlay) = &document.overlays()[0] else {
        panic!("expected Shack-Hartmann overlay");
    };
    assert!(overlay.egui.is_none());
    let empty = parse_and_validate(&overlay_document("overlay: []", None), limits()).unwrap();
    assert!(empty.overlays().is_empty());
}

#[test]
fn repeats_pixel_views_with_shared_overlay_and_independent_defaults() {
    for index in [0, 4] {
        let mut source: serde_json::Value = serde_yaml_ng::from_str(include_str!(
            "../../../../config/operator-views.example.yaml"
        ))
        .unwrap();
        let original = source["view"].as_array().unwrap()[index].clone();
        let mut repeated = original;
        repeated["id"] = serde_json::Value::String("second-detector-image".to_owned());
        repeated["title"] = serde_json::Value::String("Second detector image".to_owned());
        change_instance_defaults(&mut repeated);
        source["view"].as_array_mut().unwrap().push(repeated);
        let document =
            parse_and_validate(&serde_yaml_ng::to_string(&source).unwrap(), limits()).unwrap();
        assert_eq!(document.overlays().len(), 2);
        let (OperatorViewSpec::VideoSource(first), OperatorViewSpec::VideoSource(second)) =
            (&document.views()[index], &document.views()[6])
        else {
            panic!("expected pixel views")
        };
        assert_eq!(first.source, second.source);
        assert_eq!(first.overlay, second.overlay);
        assert_ne!(first.egui, second.egui);
        assert_ne!(first.ratatui, second.ratatui);
    }
}

fn native_dm_product_document(fields: &[&str]) -> String {
    let mut input = String::from(
        "schema_version: 11\nview:\n- id: \"dm\"\n  kind: \"deformable_mirror_actuator_map\"\n  title: \"Mirror\"\n",
    );
    for field in fields {
        let schema = match *field {
            "native_applied" => crate::schemas::APPLIED_DM_COMMAND_OPD_UM_V1,
            "native_engineering_offset" => crate::schemas::PDM_ENGINEERING_OFFSET_V1,
            "native_residual" => "synthetic.owner.residual/1",
            _ => crate::schemas::DEMANDED_PDM_COMMAND_V1,
        };
        input.push_str(&format!(
            r#"
  {field}:
    expected_schema: "{schema}"
    units: "µm OPD"
    source:
      node_name: "{field}-owner"
      media_name: "{field}-vector"
    layout:
      schema_version: 1
      name: "Declared command layout"
      command_order: "Owner command order"
      axis_labels: ["column", "row"]
      grid_shape: [5, 3]
      command_positions: [[5, 1], [1, 3], [2, 1]]
"#
        ));
    }
    input
}

#[test]
fn residual_views_accept_independent_owner_schemas_without_command_products() {
    let document = parse_and_validate(
        include_str!("../../../../config/dm-residual.example.yaml"),
        limits(),
    )
    .unwrap();
    assert_eq!(document.views().len(), 2);
    for (index, expected_title) in ["LOWFS Residual", "SCC Residual"].into_iter().enumerate() {
        let OperatorViewSpec::DeformableMirrorActuatorMap(view) = &document.views()[index] else {
            unreachable!()
        };
        assert_eq!(view.title, expected_title);
        assert!(view.native_residual.is_some());
        assert!(
            view.native_demanded.is_none()
                && view.native_applied.is_none()
                && view.native_engineering_offset.is_none()
        );
        assert!(view.native_feedback.is_none() && view.native_shape_control.is_none());
    }
}

#[test]
fn schema_11_accepts_independent_optional_native_dm_products() {
    for fields in [
        vec!["native_demanded"],
        vec!["native_applied"],
        vec!["native_engineering_offset"],
        vec!["native_residual"],
        vec![
            "native_demanded",
            "native_applied",
            "native_engineering_offset",
            "native_residual",
        ],
    ] {
        let document = parse_and_validate(&native_dm_product_document(&fields), limits()).unwrap();
        assert_eq!(document.schema_version(), 11);
        let OperatorViewSpec::DeformableMirrorActuatorMap(view) = &document.views()[0] else {
            unreachable!()
        };
        assert_eq!(
            view.native_demanded.is_some(),
            fields.contains(&"native_demanded")
        );
        assert_eq!(
            view.native_applied.is_some(),
            fields.contains(&"native_applied")
        );
        assert_eq!(
            view.native_engineering_offset.is_some(),
            fields.contains(&"native_engineering_offset")
        );
        assert_eq!(
            view.native_residual.is_some(),
            fields.contains(&"native_residual")
        );
        assert!(view.native_shape_control.is_none());
        for binding in [
            &view.native_demanded,
            &view.native_applied,
            &view.native_engineering_offset,
            &view.native_residual,
        ]
        .into_iter()
        .flatten()
        {
            assert_eq!(binding.units, "µm OPD");
            assert_eq!(
                binding.layout.command_positions(),
                &[[5, 1], [1, 3], [2, 1]]
            );
        }
    }
}

#[test]
fn native_dm_products_require_explicit_owner_declarations_and_reject_preview_mixing() {
    for field in [
        "native_demanded",
        "native_applied",
        "native_engineering_offset",
        "native_residual",
    ] {
        let input = native_dm_product_document(&[field]);
        for invalid in [
            input.replace("units: \"µm OPD\"", "units: \"\""),
            input.replace("media_name: ", "unknown_media_name: "),
            input.replace(
                "command_positions: [[5, 1], [1, 3], [2, 1]]",
                "command_positions: [[6, 1]]",
            ),
            input.replace(
                &format!("  {field}:"),
                &format!(
                    "  demanded:\n    component: \"fixture\"\n    product: \"demanded\"\n  {field}:"
                ),
            ),
        ] {
            assert!(parse_and_validate(&invalid, limits()).is_err(), "{field}");
        }
    }
}

#[test]
fn inline_native_shape_definitions_require_the_instrument_authority() {
    let input = native_dm_product_document(&["native_demanded", "native_engineering_offset"])
        + "\n  native_shape_control:\n    bases: []\n";
    assert!(parse_and_validate(&input, limits()).is_err());
}

#[test]
fn native_dm_feedback_requires_demanded_order_units_and_finite_amplitude_bounds() {
    let feedback = r#"
  native_feedback:
    frame_association: "spa_header_sequence"
    units: "µm OPD"
    correction_role:
      expected_schema: "pipewireao/pdm-correction-role-u8/1"
      source:
        node_name: "rtc-correction-role-queue-output"
        media_name: "dm-correction-role"
    constraint_feedback:
      expected_schema: "pipewireao/pdm-constraint-feedback-f32/1"
      source:
        node_name: "rtc-constraint-feedback-queue-output"
        media_name: "dm-constraint-feedback"
    limiter:
      kind: "amplitude"
      lower: [-0.25, -0.25, -0.25]
      upper: [0.25, 0.25, 0.25]
"#;
    let input = native_dm_product_document(&["native_demanded"]) + feedback;
    assert!(parse_and_validate(&input, limits()).is_ok());
    for invalid in [
        input.replace("lower: [-0.25, -0.25, -0.25]", "lower: [-0.25, -0.25]"),
        input.replace("upper: [0.25, 0.25, 0.25]", "upper: [0.25, -0.3, 0.25]"),
        input.replace("kind: \"amplitude\"", "kind: \"slew\""),
        input.replace("upper: [0.25, 0.25, 0.25]", "upper: [0.25, nan, 0.25]"),
        input.replace("  native_feedback:\n    frame_association: \"spa_header_sequence\"\n    units: \"µm OPD\"", "  native_feedback:\n    frame_association: \"spa_header_sequence\"\n    units: \"nm OPD\""),
        input.replace("node_name: \"rtc-constraint-feedback-queue-output\"", "node_name: \"rtc-correction-role-queue-output\"").replace("media_name: \"dm-constraint-feedback\"", "media_name: \"dm-correction-role\""),
        native_dm_product_document(&["native_applied"]) + feedback,
    ] {
        assert!(parse_and_validate(&invalid, limits()).is_err(), "accepted invalid feedback declaration: {invalid}");
    }
}

#[test]
fn parses_multi_corrector_pyramid_and_stage_presentation_example() {
    let document = parse_and_validate(
        include_str!("../../../../config/pyramid-stage.example.yaml"),
        limits(),
    )
    .unwrap();
    assert_eq!(document.views().len(), 5);
    assert!(document.requires_instrument());
    let OperatorViewSpec::TimeSeries(stage) = &document.views()[2] else {
        panic!()
    };
    assert_eq!(
        stage
            .channels
            .iter()
            .map(|channel| channel.index)
            .collect::<Vec<_>>(),
        [0, 1]
    );
    assert_eq!(stage.xy_axes.as_ref().unwrap().x_units, "m OPD");
    let OperatorViewSpec::TimeSeries(history) = &document.views()[3] else {
        panic!("coefficient history")
    };
    assert_eq!(history.units, stage.units);
    assert_eq!(history.expected_schema, stage.expected_schema);
    assert_eq!(history.source, stage.source);
    assert_eq!(history.channels, stage.channels);
    assert!(history.xy_axes.is_none());
    assert!(!history.egui.as_ref().unwrap().open_on_start);
}

#[test]
fn dm_colormap_defaults_and_unknown_ids_are_validated() {
    let source = "schema_version: 11\nview:\n- id: dm\n  kind: deformable_mirror_actuator_map\n  title: Mirror\n  layout: {component: mirror, product: layout}\n  demanded: {component: mirror, product: demanded}\n  applied: {component: mirror, product: applied}\n  engineering_offset: {component: mirror, product: engineering-offset}\n  egui: {open_on_start: true}\n";
    let document = parse_and_validate(source, limits()).unwrap();
    let OperatorViewSpec::DeformableMirrorActuatorMap(view) = &document.views()[0] else {
        panic!("mirror")
    };
    assert_eq!(
        view.egui.as_ref().unwrap().colormap,
        ScalarColormap::blue_white_red()
    );
    assert!(
        parse_and_validate(
            &source.replace(
                "open_on_start: true",
                "open_on_start: true, colormap: absent"
            ),
            limits()
        )
        .is_err()
    );
    assert!(
        parse_and_validate(
            &source.replace(
                "open_on_start: true",
                "open_on_start: true, colormap: viridis"
            ),
            limits()
        )
        .is_ok()
    );
}

#[test]
fn loaded_colormaps_use_the_same_candidate_contract_as_native_files() {
    let text = r#"schema_version: 11
colormap_files: [colors.yaml]
view:
- kind: ndarray
  id: sample
  title: Sample
  source: {node_name: arbitrary-output, media_name: detector}
  egui: {colormap: custom, open_on_start: true, preserve_square_elements: true}
"#;
    let palette =
        "schema_version: 1\ncolormap: [{id: custom, name: Custom, colors: [[0,0,0],[255,0,0]]}]\n"
            .to_owned();
    let candidate =
        parse_and_validate_with_colormaps(text, std::slice::from_ref(&palette), limits()).unwrap();
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(directory.path().join("colors.yaml"), &palette).unwrap();
    assert_eq!(
        candidate,
        parse_and_validate_at(text, directory.path(), limits()).unwrap()
    );
    assert!(parse_and_validate_with_colormaps(text, &[], limits()).is_err());
    assert!(
        parse_and_validate_with_colormaps(text, &[palette.clone(), palette], limits()).is_err()
    );
    assert!(parse_and_validate_with_colormaps(text, &["invalid".into()], limits()).is_err());
    assert!(
        parse_and_validate_with_colormaps(text, &["x".repeat(1024 * 1024 + 1)], limits()).is_err()
    );
}

#[test]
fn native_pyramid_flux_binding_is_optional_strict_and_separate_from_preview() {
    let source = r#"
schema_version: 11
overlay:
- id: pwfs
  kind: pyramid_wavefront_sensor
  native_layout:
    kind: pyramid
    expected_schema: raw-u16
    detector_shape: [4,4]
    pupil_shape: [2,2]
    pupil_origins: [[0,0],[0,2],[2,0],[2,2]]
  native_flux:
    source: {node_name: rtc-pyramid-pupil-flux-queue-output, media_name: pyramid-pupil-flux}
    expected_schema: pipewireao/pyramid-pupil-flux-adu-f64/1
    units: ADC counts
view:
- id: pixels
  kind: ndarray
  title: Raw image
  source: {node_name: raw, media_name: pixels}
  overlay: pwfs
"#;
    let document = parse_and_validate(source, limits()).unwrap();
    let OverlaySpec::PyramidWavefrontSensor(overlay) = &document.overlays()[0] else {
        panic!()
    };
    assert_eq!(overlay.native_flux.as_ref().unwrap().units, "ADC counts");
    assert!(
        parse_and_validate(&source.replace("ADC counts", "ADU per exposure"), limits()).is_ok()
    );
    let encoded = serde_yaml_ng::to_string(&document.overlays()[0]).unwrap();
    assert_eq!(
        serde_yaml_ng::from_str::<OverlaySpec>(&encoded).unwrap(),
        document.overlays()[0]
    );
    for invalid in [
        source.replace(
            "pipewireao/pyramid-pupil-flux-adu-f64/1",
            "pipewireao/pyramid-mean-flux/1",
        ),
        source.replace("ADC counts", "ADU"),
        source.replace("media_name: pyramid-pupil-flux", "media_name: ''"),
        source.replace("units: ADC counts", "units: ADC counts\n    channels: 4"),
    ] {
        assert!(parse_and_validate(&invalid, limits()).is_err());
    }
    let mut value: serde_json::Value = serde_yaml_ng::from_str(source).unwrap();
    value["overlay"][0]
        .as_object_mut()
        .unwrap()
        .remove("native_flux");
    let optional =
        parse_and_validate(&serde_yaml_ng::to_string(&value).unwrap(), limits()).unwrap();
    let OverlaySpec::PyramidWavefrontSensor(overlay) = &optional.overlays()[0] else {
        panic!()
    };
    assert!(overlay.native_flux.is_none());
    value["overlay"][0]["native_flux"] = serde_json::json!({"source":{"node_name":"flux","media_name":"flux"},"expected_schema":crate::schemas::PYRAMID_PUPIL_FLUX_ADU_F64_V1,"units":"ADC counts"});
    value["overlay"][0]
        .as_object_mut()
        .unwrap()
        .remove("native_layout");
    value["overlay"][0]["regions"] = serde_json::json!({"component":"pwfs","product":"regions"});
    value["overlay"][0]["flux"] = serde_json::json!({"component":"pwfs","product":"flux"});
    assert!(parse_and_validate(&serde_yaml_ng::to_string(&value).unwrap(), limits()).is_err());
}

#[test]
fn named_ndarray_plane_requires_schema_and_excludes_overlays() {
    let source = r#"
schema_version: 11
view:
- kind: ndarray
  id: pupil
  title: Pupil
  source: {node_name: pupil-source, media_name: pupil}
  expected_schema: owner/pupil/1
  plane_name: opd_m
"#;
    let document = parse_and_validate(source, limits()).unwrap();
    let OperatorViewSpec::NdArray(view) = &document.views()[0] else {
        panic!()
    };
    assert_eq!(view.plane_name.as_deref(), Some("opd_m"));
    assert_eq!(view.expected_schema.as_deref(), Some("owner/pupil/1"));
    for invalid in [
        source.replace("  plane_name: opd_m\n", ""),
        source.replace("  expected_schema: owner/pupil/1\n", ""),
        source.replace("opd_m", ""),
        source.replace("opd_m", "OPD"),
        source.replace("opd_m", "opd-m"),
        source.replace("owner/pupil/1", "''"),
        source.replace(
            "  plane_name: opd_m",
            "  plane_name: opd_m\n  overlay: detector",
        ),
    ] {
        assert!(parse_and_validate(&invalid, limits()).is_err(), "{invalid}");
    }
    let generic = source
        .replace("  expected_schema: owner/pupil/1\n", "")
        .replace("  plane_name: opd_m\n", "");
    assert!(parse_and_validate(&generic, limits()).is_ok());
}

#[test]
fn image_presentation_defaults_accept_partial_settings_and_reject_unknown_fields() {
    for (kind, square) in [
        ("ndarray", "preserve_square_elements"),
        ("video_source", "preserve_square_pixels"),
    ] {
        for settings in ["{}", "{open_on_start: true}", "{colormap: grayscale}"] {
            let source = format!(
                "schema_version: 11\nview:\n- kind: {kind}\n  id: image\n  title: Image\n  source: {{node_name: camera, media_name: image}}\n  egui: {settings}\n"
            );
            let explicit = source.replace(
                settings,
                &format!("{{open_on_start: true, colormap: grayscale, {square}: true}}"),
            );
            assert_eq!(
                parse_and_validate(&source, limits()).unwrap(),
                parse_and_validate(&explicit, limits()).unwrap(),
            );
            let override_source = source.replace(
                settings,
                &format!("{{open_on_start: false, colormap: viridis, {square}: false}}"),
            );
            assert_ne!(
                parse_and_validate(&source, limits()).unwrap(),
                parse_and_validate(&override_source, limits()).unwrap(),
            );
            let unknown = source.replace(settings, "{preserve_squares: true}");
            assert!(parse_and_validate(&unknown, limits()).is_err());
        }
    }
}

#[test]
fn ndarray_trigger_selector_is_optional_closed_and_not_an_overlay_input() {
    let source = "schema_version: 11\nview:\n- kind: ndarray\n  id: image\n  title: Image\n  source: {node_name: camera, media_name: pixels}\n";
    for state in ["low", "high"] {
        let configured = source.replace(
            "media_name: pixels",
            &format!("media_name: pixels, trigger_state: {state}"),
        );
        assert!(parse_and_validate(&configured, limits()).is_ok());
        assert!(
            parse_and_validate(
                &configured.replace("kind: ndarray", "kind: video_source"),
                limits()
            )
            .is_err()
        );
    }
    for state in ["mixed", "absent", "fringed", "true", "2"] {
        assert!(
            parse_and_validate(
                &source.replace(
                    "media_name: pixels",
                    &format!("media_name: pixels, trigger_state: {state}")
                ),
                limits()
            )
            .is_err()
        );
    }
    assert!(parse_and_validate(source, limits()).is_ok());
}

#[test]
fn optical_classification_selects_clean_standalone_views_with_optional_trigger_mapping() {
    let source = "schema_version: 11\nview:\n- kind: ndarray\n  id: image\n  title: Image\n  source: {node_name: camera, media_name: pixels}\n";
    for optical in ["fringed", "unfringed"] {
        for electrical in ["", ", trigger_state: low", ", trigger_state: high"] {
            let configured = source.replace(
                "media_name: pixels",
                &format!("media_name: pixels, optical_classification: {optical}{electrical}"),
            );
            assert!(parse_and_validate(&configured, limits()).is_ok());
            assert!(
                parse_and_validate(
                    &configured.replace("kind: ndarray", "kind: video_source"),
                    limits()
                )
                .is_err()
            );
        }
    }
    for optical in ["absent", "mixed", "low", "high", "true", "2"] {
        assert!(
            parse_and_validate(
                &source.replace(
                    "media_name: pixels",
                    &format!("media_name: pixels, optical_classification: {optical}")
                ),
                limits()
            )
            .is_err()
        );
    }
}

#[test]
fn pixel_outline_accepts_filtered_exposures_and_rejects_out_of_bounds_vertices() {
    let source = r#"
schema_version: 11
view:
- kind: ndarray
  id: scc
  title: Fringed
  source: { node_name: detector, media_name: scc, optical_classification: fringed }
  egui:
    pixel_outline:
      label: Dark hole
      dimensions: [221, 221]
      vertices: [[0, 0], [3, 0], [0, 221]]
"#;
    let doc = parse_and_validate(source, limits()).unwrap();
    let OperatorViewSpec::NdArray(view) = &doc.views()[0] else {
        panic!("ndarray");
    };
    let outline = view.egui.as_ref().unwrap().pixel_outline.as_ref().unwrap();
    assert_eq!(outline.dimensions, [221, 221]);
    assert!(parse_and_validate(&source.replace("[3, 0]", "[0, 0]"), limits()).is_err());
    assert!(parse_and_validate(&source.replace("[0, 221]", "[0, 222]"), limits()).is_err());
}
