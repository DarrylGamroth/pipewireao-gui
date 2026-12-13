use super::*;
use crate::view_panel::ViewPanel;
use serde_json::json;
use std::num::NonZeroUsize;

#[path = "../../../../../tests/fixtures/operator_view_limits.rs"]
mod limit_fixture;

#[test]
fn instrument_resolution_enforces_operator_view_limits() {
    let definition = parse_metadata(&metadata()).unwrap();
    limit_fixture::assert_operator_view_limits(|text| {
        let document: OperatorViewDocument = serde_yaml_ng::from_str(&text).unwrap();
        document.resolve_instrument(&definition, ConfigLimits::DEFAULT)
    });
}

fn limits() -> ConfigLimits {
    ConfigLimits {
        max_views: NonZeroUsize::new(64).unwrap(),
        max_identifier_bytes: NonZeroUsize::new(96).unwrap(),
        max_title_bytes: NonZeroUsize::new(160).unwrap(),
    }
}
fn input() -> String {
    let mut text = String::from(
        r#"
schema_version: 11
session:
  label: "Synthetic session"
  instrument: "test-instrument"
  graphs: ["dm"]
overlay:
- kind: "shack_hartmann_wavefront_sensor"
  id: "wfs-overlay"
  instrument: "shwfs"
view:
- kind: "ndarray"
  id: "wfs"
  title: "Pixels"
  overlay: "wfs-overlay"
  source:
    node_name: "wfs"
    media_name: "pixels"
- kind: "deformable_mirror_actuator_map"
  id: "dm"
  title: "Mirror"
  instrument: "test-mirror"
"#,
    );
    for (product, schema) in [
        ("native_demanded", "demanded"),
        ("native_applied", "applied"),
        (
            "native_engineering_offset",
            crate::schemas::PDM_ENGINEERING_OFFSET_V1,
        ),
        ("native_residual", "residual"),
    ] {
        text.push_str(&format!(
            r#"
  {product}:
    expected_schema: "{schema}"
    units: "µm OPD"
    source:
      node_name: "dm"
      media_name: "{product}"
"#
        ));
    }
    text.push_str(
        r#"
  native_shape_control:
    parameter:
      title: "Offset"
      graph: "dm"
      parameter: "offset"
      shape: [3]
      layout: "column-major"
      schema: "pipewireao/dm-offset-opd-um-f32/1"
      units: "µm OPD"
  native_feedback:
    frame_association: "spa_header_sequence"
    units: "µm OPD"
    correction_role:
      expected_schema: "roles"
      source:
        node_name: "dm"
        media_name: "role"
    constraint_feedback:
      expected_schema: "feedback"
      source:
        node_name: "dm"
        media_name: "feedback"
"#,
    );
    text
}
fn metadata() -> serde_json::Value {
    json!({"schema_version":2,"id":"test-instrument","calibration_identity":format!("sha256:{}", "a".repeat(64)),
        "scientific_identity":format!("sha256:{}", "b".repeat(64)),
        "deformable_mirrors":{"test-mirror":{
            "layout":{"schema_version":1,"name":"Source grid","command_order":"Explicit owner order","axis_labels":["column","row"],"grid_shape":[5,3],"command_positions":[[5,1],[1,3],[2,1]]},
            "units":"µm OPD","command_scale_m":1e-6,"limiter":{"kind":"amplitude","lower":[-1.0,-2.0,-3.0],"upper":[1.0,2.0,3.0]},
            "pupil_coordinates":[[7.0,1.0],[9.0,2.0],[3.0,4.0]],
            "shape_control":{"bases":[
                {"id":"zernike","name":"Zernike","units":"µm OPD","coefficient_limit":0.05,"normalization":"sampled_peak","definition":{"kind":"zernike","positions":[[0.5,0.0],[-0.5,0.0],[0.0,0.5]],"modes":[{"name":"Piston","n":0,"m":0}]}},
                {"id":"fourier","name":"Fourier","units":"µm OPD","coefficient_limit":0.05,"normalization":"sampled_rms","definition":{"kind":"fourier","axis_units":"cycles/source-grid","positions":[[0.25,0.0],[-0.25,0.0],[0.0,0.25]],"frequencies":[[1,0]]}}
            ]}
        }},
        "wavefront_sensors":{"shwfs":{"layout":{"expected_schema":"pixels","detector_shape":[16,16],"subaperture_shape":[4,4],"subaperture_origins":[[8,4],[0,0]]}}}})
}
fn parse_metadata(value: &serde_json::Value) -> Result<InstrumentDefinition, String> {
    let text = value.to_string();
    InstrumentDefinition::parse(&text, &format!("{:x}", Sha256::digest(text.as_bytes())))
}

#[test]
#[ignore = "Requires cold RTC exports named by RTC_GUI_PUPIL_EXPORTS; no live session"]
fn rtc_exported_pupil_metadata_resolves_configured_products() {
    use std::io::Read;
    let paths = std::env::var_os("RTC_GUI_PUPIL_EXPORTS")
        .expect("RTC_GUI_PUPIL_EXPORTS must name the exported instrument.json files");
    let paths = std::env::split_paths(&paths).collect::<Vec<_>>();
    assert!(!paths.is_empty());
    for path in paths {
        let mut json = String::new();
        std::fs::File::open(&path)
            .unwrap()
            .take(MAX_INSTRUMENT_BYTES as u64 + 1)
            .read_to_string(&mut json)
            .unwrap();
        let definition =
            InstrumentDefinition::parse(&json, &format!("{:x}", Sha256::digest(json.as_bytes())))
                .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        let views = load_and_validate(
            &path.parent().unwrap().join("gui/operator-views.yaml"),
            limits(),
        )
        .unwrap()
        .resolve_instrument(&definition, limits())
        .unwrap();
        let mut products = 0;
        for view in views.views() {
            if let OperatorViewSpec::DeformableMirrorActuatorMap(dm) = view {
                let component =
                    &definition.document.deformable_mirrors[dm.instrument.as_ref().unwrap()];
                for product in [
                    &dm.native_demanded,
                    &dm.native_applied,
                    &dm.native_engineering_offset,
                    &dm.native_residual,
                ]
                .into_iter()
                .flatten()
                {
                    assert_eq!(product.pupil, component.pupil);
                    assert_eq!(product.clear_aperture, component.clear_aperture);
                    assert_eq!(product.pupil_coordinates, component.pupil_coordinates);
                    assert_eq!(product.layout, component.layout);
                    products += 1;
                }
            }
        }
        assert!(products > 0, "export must resolve native DM products");
    }
}
fn dm(document: &OperatorViewDocument) -> &DeformableMirrorActuatorMapView {
    let OperatorViewSpec::DeformableMirrorActuatorMap(dm) = &document.views()[1] else {
        panic!()
    };
    dm
}

#[test]
fn owner_controlled_actuators_reach_shape_binding_without_geometric_inference() {
    let mut meta = metadata();
    meta["deformable_mirrors"]["test-mirror"]["shape_control"]["controlled_actuators"] =
        json!([true, false, true]);
    let document = parse_and_validate(&input(), limits()).unwrap();
    let resolved = document
        .resolve_instrument(&parse_metadata(&meta).unwrap(), limits())
        .unwrap();
    assert_eq!(
        dm(&resolved)
            .native_shape_control
            .as_ref()
            .unwrap()
            .controlled_actuators,
        Some(vec![true, false, true])
    );
    for bad in [
        json!([true]),
        json!([1, 0, 1]),
        json!([false, false, false]),
    ] {
        meta["deformable_mirrors"]["test-mirror"]["shape_control"]["controlled_actuators"] = bad;
        assert!(parse_metadata(&meta).is_err());
    }
}
#[test]
fn parse_unresolved_then_resolve_shared_native_products_without_preview_or_persistence() {
    let document = parse_and_validate(&input(), limits()).unwrap();
    assert!(document.requires_instrument());
    assert!(dm(&document).native_demanded.is_none());
    let mut unresolved = ViewPanel::from_document(&document);
    unresolved[1].set_panel_preview(true);
    assert!(unresolved[1].dm_shape_control_binding().is_none());
    assert!(!unresolved[1].has_native_dm_products());
    assert!(
        unresolved[1]
            .take_dm_control_action(&crate::rtc::RtcSnapshot::default(), true, 0.0)
            .is_none()
    );
    use crate::test_ui::HeadlessContext;
    let output = egui::Context::default().run_test_ui(egui::RawInput::default(), |ui| {
        unresolved[1].show_dm_values(ui, crate::view_panel::DeformableMirrorValues::Demanded);
        unresolved[1].show_dm_control_content(ui, crate::view_panel::PanelContent::Combined);
    });
    let labels: String = output
        .shapes
        .iter()
        .filter_map(|shape| {
            if let egui::epaint::Shape::Text(text) = &shape.shape {
                Some(text.galley.job.text.as_str())
            } else {
                None
            }
        })
        .collect();
    assert!(
        labels.contains("Instrument definition unavailable"),
        "{labels}"
    );
    assert!(unresolved[1].has_dm_residual_panel());
    let resolved = document
        .resolve_instrument(&parse_metadata(&metadata()).unwrap(), limits())
        .unwrap();
    let owner_dm = dm(&resolved);
    let demanded = owner_dm.native_demanded.as_ref().unwrap();
    assert_eq!(
        demanded.layout.command_positions(),
        &[[5, 1], [1, 3], [2, 1]]
    );
    for product in [
        &owner_dm.native_applied,
        &owner_dm.native_engineering_offset,
        &owner_dm.native_residual,
    ]
    .into_iter()
    .flatten()
    {
        assert_eq!(product.layout, demanded.layout);
        assert_eq!(product.units, demanded.units);
    }
    let bases = &owner_dm.native_shape_control.as_ref().unwrap().bases;
    let crate::dm_control::BasisDefinition::Zernike(zernike) = &bases[0].definition else {
        panic!("Zernike definition")
    };
    assert_eq!(zernike.positions[0], [0.5, 0.0]);
    let crate::dm_control::BasisDefinition::Fourier(fourier) = &bases[1].definition else {
        panic!("Fourier definition")
    };
    assert_eq!(fourier.positions[0], [0.25, 0.0]);
    let resolved_panels = ViewPanel::from_document(&resolved);
    for (old, new) in unresolved.iter_mut().zip(resolved_panels.iter()) {
        let presentation = new.presentation().unwrap();
        let saved = serde_json::to_string(&presentation).unwrap();
        for science in [
            "command_positions",
            "subaperture_origins",
            "coefficient_limit",
            "positions",
            "lower",
            "calibration_identity",
            "pupil_coordinates",
        ] {
            assert!(!saved.contains(science), "Persisted {science}: {saved}");
        }
        assert!(old.restore_presentation(&presentation));
    }
    assert!(dm(&document).native_demanded.is_none());
}
#[test]
fn missing_components_and_instrument_or_units_or_parameter_mismatches_fail_closed() {
    let document = parse_and_validate(&input(), limits()).unwrap();
    for (pointer, value) in [
        ("/id", json!("other")),
        ("/deformable_mirrors/test-mirror/units", json!("nm OPD")),
    ] {
        let mut meta = metadata();
        *meta.pointer_mut(pointer).unwrap() = value;
        if pointer.ends_with("/units") {
            for basis in meta["deformable_mirrors"]["test-mirror"]["shape_control"]["bases"]
                .as_array_mut()
                .unwrap()
            {
                basis["units"] = json!("nm OPD");
            }
        }
        assert!(
            document
                .resolve_instrument(&parse_metadata(&meta).unwrap(), limits())
                .is_err()
        );
    }
    let mut meta = metadata();
    meta["deformable_mirrors"].as_object_mut().unwrap().clear();
    assert!(
        document
            .resolve_instrument(&parse_metadata(&meta).unwrap(), limits())
            .is_err()
    );
    let mut meta = metadata();
    meta["wavefront_sensors"].as_object_mut().unwrap().clear();
    assert!(
        document
            .resolve_instrument(&parse_metadata(&meta).unwrap(), limits())
            .is_err()
    );
    let wrong = input().replace("shape: [3]", "shape: [4]");
    assert!(
        parse_and_validate(&wrong, limits())
            .unwrap()
            .resolve_instrument(&parse_metadata(&metadata()).unwrap(), limits())
            .is_err()
    );
}
#[test]
fn inline_science_preview_and_unknown_keys_cannot_mix_with_component_references() {
    for suffix in [
        r#"
    layout:
      name: "forbidden"
"#,
        r#"
    zernike:
      positions: []
"#,
        r#"
    limiter:
      kind: "amplitude"
      lower: []
      upper: []
"#,
    ] {
        assert!(parse_and_validate(&(input() + suffix), limits()).is_err());
    }
    for change in [
        input().replace(
            "instrument: \"test-mirror\"",
            "instrument: \"test-mirror\"\nlayout: { component: \"fake\", product: \"fake\" }",
        ),
        input().replace(
            "instrument: \"shwfs\"",
            "instrument: \"shwfs\"\nnative_layout: { expected_schema: \"x\" }",
        ),
    ] {
        assert!(parse_and_validate(&change, limits()).is_err());
    }
}
#[test]
fn malformed_unbounded_and_inconsistent_owner_definitions_are_rejected() {
    assert!(InstrumentDefinition::parse("{}", &"0".repeat(64)).is_err());
    assert!(
        InstrumentDefinition::parse(&" ".repeat(MAX_INSTRUMENT_BYTES + 1), &"0".repeat(64))
            .is_err()
    );
    for (pointer, value) in [
        ("/schema_version", json!(1)),
        ("/calibration_identity", json!("unknown")),
        ("/scientific_identity", json!("unknown")),
        ("/deformable_mirrors/test-mirror/command_scale_m", json!(0)),
        (
            "/deformable_mirrors/test-mirror/limiter/lower",
            json!([-1.0]),
        ),
        (
            "/deformable_mirrors/test-mirror/pupil_coordinates",
            json!([[1.0, 2.0]]),
        ),
        (
            "/wavefront_sensors/shwfs/layout/subaperture_origins",
            json!([[16, 16]]),
        ),
        (
            "/deformable_mirrors/test-mirror/shape_control/bases/0/definition/positions",
            json!([[2.0, 0.0], [0.0, 0.0], [1.0, 0.0]]),
        ),
    ] {
        let mut meta = metadata();
        *meta.pointer_mut(pointer).unwrap() = value;
        assert!(
            parse_metadata(&meta).is_err(),
            "Accepted malformed {pointer}"
        );
    }
}

#[test]
fn shape_control_resolves_in_native_command_units() {
    let units = "native command";
    let configuration = input().replace("µm OPD", units).replace(
        crate::schemas::PDM_ENGINEERING_OFFSET_V1,
        crate::schemas::REQUESTED_PDM_COMMAND_V1,
    );
    let instrument =
        serde_json::from_str(&metadata().to_string().replace("µm OPD", units)).unwrap();
    let resolved = parse_and_validate(&configuration, limits())
        .unwrap()
        .resolve_instrument(&parse_metadata(&instrument).unwrap(), limits())
        .unwrap();
    let control = dm(&resolved).native_shape_control.as_ref().unwrap();
    assert_eq!(control.parameter.units.as_deref(), Some(units));
    assert_eq!(
        control.parameter.schema,
        crate::schemas::REQUESTED_PDM_COMMAND_V1
    );
}

#[test]
fn modal_controls_select_order_and_present_owner_bases_only_after_resolution() {
    let configured = input().replace("  native_shape_control:\n", "  native_shape_control:\n    modal_controls:\n      bases:\n      - {id: fourier, label: Spatial waves, collapsed: true}\n      - {id: zernike}\n");
    let document = parse_and_validate(&configured, limits()).unwrap();
    let resolved = document
        .resolve_instrument(&parse_metadata(&metadata()).unwrap(), limits())
        .unwrap();
    let bases = &dm(&resolved).native_shape_control.as_ref().unwrap().bases;
    assert_eq!(
        bases.iter().map(|b| b.id.as_str()).collect::<Vec<_>>(),
        ["fourier", "zernike"]
    );
    assert_eq!(bases[0].name, "Fourier");
    let presentation = dm(&resolved)
        .instrument_bindings
        .as_ref()
        .unwrap()
        .native_shape_control
        .as_ref()
        .unwrap()
        .modal_controls
        .as_ref()
        .unwrap();
    assert_eq!(
        presentation.bases[0].label.as_deref(),
        Some("Spatial waves")
    );
    assert!(presentation.bases[0].collapsed);
    for replacement in ["- {id: unknown}", "- {id: fourier}"] {
        let invalid = configured.replace("- {id: zernike}", replacement);
        let parsed = parse_and_validate(&invalid, limits()).unwrap();
        assert!(
            parsed
                .resolve_instrument(&parse_metadata(&metadata()).unwrap(), limits())
                .is_err()
        );
    }
    for scientific in [
        "units: nm",
        "normalization: supplied",
        "values: [1.0]",
        "definition: {}",
    ] {
        assert!(
            parse_and_validate(
                &configured.replace("label: Spatial waves", scientific),
                limits()
            )
            .is_err()
        );
    }
    let without = parse_and_validate(&input(), limits())
        .unwrap()
        .resolve_instrument(&parse_metadata(&metadata()).unwrap(), limits())
        .unwrap();
    assert_eq!(
        dm(&without)
            .native_shape_control
            .as_ref()
            .unwrap()
            .bases
            .iter()
            .map(|b| b.name.as_str())
            .collect::<Vec<_>>(),
        ["Zernike", "Fourier"]
    );
}

#[test]
fn pyramid_owner_layout_resolves_without_persisting_geometry_or_preview() {
    let source = input().replace(
        "shack_hartmann_wavefront_sensor",
        "pyramid_wavefront_sensor",
    );
    let mut meta = metadata();
    meta["wavefront_sensors"]["shwfs"]["layout"] = json!({
        "kind":"pyramid", "expected_schema":"pixels", "detector_shape":[12,16],
        "pupil_shape":[4,5], "pupil_origins":[[1,2],[1,9],[7,2],[7,9]]
    });
    let document = parse_and_validate(&source, limits()).unwrap();
    let mut unresolved = ViewPanel::from_document(&document);
    assert!(unresolved[0].requires_instrument());
    unresolved[0].set_panel_preview(true);
    let resolved = document
        .resolve_instrument(&parse_metadata(&meta).unwrap(), limits())
        .unwrap();
    let OverlaySpec::PyramidWavefrontSensor(overlay) = &resolved.overlays()[0] else {
        panic!()
    };
    let layout = overlay.native_layout.as_ref().unwrap();
    assert_eq!(layout.detector_shape, [12, 16]);
    assert_eq!(layout.pupil_origins, [[1, 2], [1, 9], [7, 2], [7, 9]]);
    let saved =
        serde_json::to_string(&ViewPanel::from_document(&resolved)[0].presentation()).unwrap();
    assert!(!saved.contains("pupil_origins"));
    assert!(!saved.contains("pupil_shape"));
    assert!(
        document
            .resolve_instrument(&parse_metadata(&metadata()).unwrap(), limits())
            .is_err()
    );
    assert!(
        parse_and_validate(&input(), limits())
            .unwrap()
            .resolve_instrument(&parse_metadata(&meta).unwrap(), limits())
            .is_err()
    );
    for field in ["pupil_origins", "pupil_shape", "detector_shape", "kind"] {
        let mut invalid = meta.clone();
        invalid["wavefront_sensors"]["shwfs"]["layout"]
            .as_object_mut()
            .unwrap()
            .remove(field);
        assert!(parse_metadata(&invalid).is_err(), "missing {field}");
    }
    for origins in [
        json!([[1, 2], [1, 3], [7, 2], [7, 9]]),
        json!([[1, 2], [1, 9], [7, 2], [11, 9]]),
        json!([[1, 2], [1, 9], [7, 2], [4294967295u32, 9]]),
    ] {
        let mut invalid = meta.clone();
        invalid["wavefront_sensors"]["shwfs"]["layout"]["pupil_origins"] = origins;
        assert!(parse_metadata(&invalid).is_err());
    }
    for extra in [
        "  native_layout: {}\n",
        "  regions: {component: preview, product: regions}\n",
    ] {
        let invalid = source.replace(
            "  instrument: \"shwfs\"\n",
            &format!("  instrument: \"shwfs\"\n{extra}"),
        );
        assert!(parse_and_validate(&invalid, limits()).is_err());
    }
}

#[test]
fn clear_aperture_from_the_owner_is_accepted() {
    let mut meta = metadata();
    meta["deformable_mirrors"]["test-mirror"]["clear_aperture"] = json!({"radius": 24.5 / 24.0});
    let definition = parse_metadata(&meta).unwrap();
    let document = parse_and_validate(&input(), limits())
        .unwrap()
        .resolve_instrument(&definition, limits())
        .unwrap();
    let mirror = dm(&document);
    for product in [
        &mirror.native_demanded,
        &mirror.native_applied,
        &mirror.native_engineering_offset,
        &mirror.native_residual,
    ]
    .into_iter()
    .flatten()
    {
        assert_eq!(
            product.clear_aperture,
            Some(NativeDeformableMirrorClearAperture {
                radius: 24.5 / 24.0
            })
        );
        assert!(
            !serde_json::to_string(product)
                .unwrap()
                .contains("clear_aperture")
        );
    }
}

#[test]
fn clear_aperture_requires_renderable_positive_radius_and_registration() {
    for aperture in [
        json!({"radius":0}),
        json!({"radius":-1.0}),
        json!({"radius":true}),
        json!({"radius":1e-100}),
        json!({"radius":1e100}),
        json!({"radius":1.0,"inferred":true}),
        json!({}),
    ] {
        let mut meta = metadata();
        meta["deformable_mirrors"]["test-mirror"]["clear_aperture"] = aperture;
        assert!(parse_metadata(&meta).is_err());
    }
    let mut meta = metadata();
    meta["deformable_mirrors"]["test-mirror"]["clear_aperture"] = json!({"radius":1.0});
    meta["deformable_mirrors"]["test-mirror"]
        .as_object_mut()
        .unwrap()
        .remove("pupil_coordinates");
    assert!(parse_metadata(&meta).is_err());
}

#[test]
fn optical_pupil_registration_resolves_all_products_without_becoming_view_configuration() {
    let mut meta = metadata();
    meta["deformable_mirrors"]["test-mirror"]["pupil"] =
        json!({"outer_radius":1.0,"inner_radius":0.3});
    let document = parse_and_validate(&input(), limits())
        .unwrap()
        .resolve_instrument(&parse_metadata(&meta).unwrap(), limits())
        .unwrap();
    let mirror = dm(&document);
    for product in [
        &mirror.native_demanded,
        &mirror.native_applied,
        &mirror.native_engineering_offset,
        &mirror.native_residual,
    ]
    .into_iter()
    .flatten()
    {
        assert_eq!(
            product.pupil_coordinates.as_deref(),
            Some(&[[7.0, 1.0], [9.0, 2.0], [3.0, 4.0]][..])
        );
        assert_eq!(
            product.pupil,
            Some(NativeDeformableMirrorPupil {
                outer_radius: 1.0,
                inner_radius: 0.3
            })
        );
        let saved = serde_json::to_string(product).unwrap();
        assert!(!saved.contains("pupil"));
    }
}

#[test]
fn optical_pupil_metadata_rejects_unrenderable_or_unregistered_apertures() {
    for pupil in [
        json!({"outer_radius":0.0,"inner_radius":0.0}),
        json!({"outer_radius":1.0,"inner_radius":-0.1}),
        json!({"outer_radius":1.0,"inner_radius":1.0}),
        json!({"outer_radius":1.0,"inner_radius":2.0}),
        json!({"outer_radius":1e100,"inner_radius":0.0}),
        json!({"outer_radius":1.0 + f64::EPSILON,"inner_radius":1.0}),
        json!({"outer_radius":1.0}),
        json!({"outer_radius":1.0,"inner_radius":0.0,"inferred":true}),
    ] {
        let mut meta = metadata();
        meta["deformable_mirrors"]["test-mirror"]["pupil"] = pupil;
        assert!(parse_metadata(&meta).is_err());
    }
    let mut meta = metadata();
    meta["deformable_mirrors"]["test-mirror"]["pupil"] =
        json!({"outer_radius":1.0,"inner_radius":0.0});
    meta["deformable_mirrors"]["test-mirror"]
        .as_object_mut()
        .unwrap()
        .remove("pupil_coordinates");
    assert!(parse_metadata(&meta).is_err());
    meta["deformable_mirrors"]["test-mirror"]
        .as_object_mut()
        .unwrap()
        .remove("pupil");
    assert!(parse_metadata(&meta).is_ok());
    meta["deformable_mirrors"]["test-mirror"]["pupil_coordinates"] =
        json!([[1e100, 0.0], [0.0, 0.0], [0.0, 0.0]]);
    assert!(parse_metadata(&meta).is_err());
}

#[test]
fn pupil_registration_is_strict_owner_metadata_and_not_authored_view_state() {
    let registration = json!({"actuator_pitch_pupil_radius":0.5,"rotation_deg":31.2,
        "flip_y":true,"offset_actuators":[0.73,0.37]});
    let mut meta = metadata();
    meta["deformable_mirrors"]["test-mirror"]["pupil_registration"] = registration.clone();
    let definition = parse_metadata(&meta).unwrap();
    let resolved = parse_and_validate(&input(), limits())
        .unwrap()
        .resolve_instrument(&definition, limits())
        .unwrap();
    let mirror = dm(&resolved);
    for product in [
        &mirror.native_demanded,
        &mirror.native_applied,
        &mirror.native_engineering_offset,
        &mirror.native_residual,
    ] {
        let product = product.as_ref().unwrap();
        assert_eq!(product.pupil_registration.unwrap().rotation_deg, 31.2);
        assert_eq!(product.pupil_coordinates.as_ref().unwrap()[0], [7.0, 1.0]);
        assert!(
            !serde_json::to_value(product)
                .unwrap()
                .as_object()
                .unwrap()
                .contains_key("pupil_registration")
        );
        let mut authored = serde_json::to_value(product).unwrap();
        authored["pupil_registration"] = registration.clone();
        assert!(serde_json::from_value::<NativeDeformableMirrorDemand>(authored).is_err());
    }
    for (field, value) in [
        ("actuator_pitch_pupil_radius", json!(0.0)),
        ("actuator_pitch_pupil_radius", json!(-1.0)),
        ("actuator_pitch_pupil_radius", json!(1e100)),
        ("actuator_pitch_pupil_radius", json!(1e-100)),
        ("actuator_pitch_pupil_radius", json!("0.5")),
        ("rotation_deg", json!(null)),
        ("rotation_deg", json!(true)),
        ("flip_y", json!(1)),
        ("offset_actuators", json!([0.0])),
        ("offset_actuators", json!([0.0, 1.0, 2.0])),
        ("offset_actuators", json!([1e100, 0.0])),
        ("offset_actuators", json!(["0", 0.0])),
        ("unknown", json!(true)),
    ] {
        let mut invalid = meta.clone();
        invalid["deformable_mirrors"]["test-mirror"]["pupil_registration"][field] = value;
        assert!(
            parse_metadata(&invalid).is_err(),
            "accepted invalid {field}"
        );
    }
    for field in [
        "actuator_pitch_pupil_radius",
        "rotation_deg",
        "flip_y",
        "offset_actuators",
    ] {
        let mut invalid = meta.clone();
        invalid["deformable_mirrors"]["test-mirror"]["pupil_registration"]
            .as_object_mut()
            .unwrap()
            .remove(field);
        assert!(parse_metadata(&invalid).is_err());
    }
    let mut invalid = meta.clone();
    invalid["deformable_mirrors"]["test-mirror"]["pupil_registration"] = json!(null);
    assert!(parse_metadata(&invalid).is_err());
    invalid = meta.clone();
    invalid["deformable_mirrors"]["test-mirror"]
        .as_object_mut()
        .unwrap()
        .remove("pupil_coordinates");
    assert!(parse_metadata(&invalid).is_err());
    let legacy = parse_and_validate(&input(), limits())
        .unwrap()
        .resolve_instrument(&parse_metadata(&metadata()).unwrap(), limits())
        .unwrap();
    assert!(
        dm(&legacy)
            .native_demanded
            .as_ref()
            .unwrap()
            .pupil_registration
            .is_none()
    );
}

#[test]
fn independently_unit_declared_applied_product_preserves_command_controls() {
    let configured = input().replace(
        "expected_schema: \"applied\"\n    units: \"µm OPD\"",
        "expected_schema: \"synthetic-applied-nm\"\n    units: \"nm OPD\"",
    );
    let document = parse_and_validate(&configured, limits())
        .unwrap()
        .resolve_instrument(&parse_metadata(&metadata()).unwrap(), limits())
        .unwrap();
    let mirror = dm(&document);
    let demanded = mirror.native_demanded.as_ref().unwrap();
    let applied = mirror.native_applied.as_ref().unwrap();
    assert_eq!(applied.units, "nm OPD");
    assert!(
        applied.limiter.is_none(),
        "command bounds cannot label a differently unit-declared product"
    );
    assert!(demanded.limiter.is_some());
    assert_eq!(applied.expected_schema, "synthetic-applied-nm");
    assert_eq!(applied.layout, demanded.layout);
    assert_eq!(applied.pupil_coordinates, demanded.pupil_coordinates);
    assert_eq!(demanded.units, "µm OPD");
    assert_eq!(
        mirror.native_feedback.as_ref().unwrap().units,
        demanded.units
    );
    assert_eq!(
        mirror.native_engineering_offset.as_ref().unwrap().units,
        demanded.units
    );
    assert!(mirror.native_shape_control.is_some());
}

#[test]
fn large_scientific_definition_and_exact_one_mib_boundary_are_admitted() {
    let mut value = metadata();
    let count = 4096;
    let positions: Vec<_> = (0..count)
        .map(|index| {
            [
                (index % 64) as f64 / 63.0 - 0.5,
                (index / 64) as f64 / 63.0 - 0.5,
            ]
        })
        .collect();
    let commands: Vec<_> = (0..count)
        .map(|index| [index % 64 + 1, index / 64 + 1])
        .collect();
    let dm = &mut value["deformable_mirrors"]["test-mirror"];
    dm["layout"]["grid_shape"] = json!([64, 64]);
    dm["layout"]["command_positions"] = json!(commands);
    dm["pupil_coordinates"] = json!(positions);
    dm["limiter"]["lower"] = json!(vec![-1.0; count]);
    dm["limiter"]["upper"] = json!(vec![1.0; count]);
    for basis in dm["shape_control"]["bases"].as_array_mut().unwrap() {
        basis["definition"]["positions"] = json!(positions);
    }
    let json = value.to_string();
    assert!(json.len() > 256 * 1024 && json.len() < MAX_INSTRUMENT_BYTES);
    for length in [json.len(), MAX_INSTRUMENT_BYTES] {
        let text = format!("{json}{}", " ".repeat(length - json.len()));
        let digest = format!("{:x}", Sha256::digest(text.as_bytes()));
        assert!(InstrumentDefinition::parse(&text, &digest).is_ok());
    }
    let oversized = format!(
        "{json}{}",
        " ".repeat(MAX_INSTRUMENT_BYTES + 1 - json.len())
    );
    let digest = format!("{:x}", Sha256::digest(oversized.as_bytes()));
    assert!(
        InstrumentDefinition::parse(&oversized, &digest)
            .err()
            .unwrap()
            .contains("exceeds its bound")
    );
}

#[test]
fn checked_definition_preserves_exact_owner_publication_and_digest() {
    use sha2::{Digest, Sha256};
    let json = format!(
        " \n{}\n",
        serde_json::to_string_pretty(&metadata()).unwrap()
    );
    let digest = format!("{:x}", Sha256::digest(json.as_bytes()));
    let definition = InstrumentDefinition::parse(&json, &digest).unwrap();
    assert_eq!(definition.exact_json(), json);
    assert_eq!(definition.sha256(), digest);
    assert!(InstrumentDefinition::parse(json.trim(), &digest).is_err());
}

#[test]
fn verified_owner_bounds_reach_each_same_unit_dm_product_as_display_metadata() {
    let definition = parse_metadata(&metadata()).unwrap();
    let document = parse_and_validate(&input(), limits())
        .unwrap()
        .resolve_instrument(&definition, limits())
        .unwrap();
    let mirror = dm(&document);
    let expected = &definition.document.deformable_mirrors["test-mirror"].limiter;
    for binding in [
        &mirror.native_demanded,
        &mirror.native_applied,
        &mirror.native_engineering_offset,
        &mirror.native_residual,
    ]
    .into_iter()
    .flatten()
    {
        assert_eq!(binding.limiter.as_ref(), Some(expected));
        assert!(
            serde_json::to_value(binding)
                .unwrap()
                .get("limiter")
                .is_none(),
            "verified display metadata must not become operator YAML authority"
        );
    }
}

#[test]
fn imaging_sensor_metadata_preserves_dm_resolution_and_overlay_kind_checks() {
    for kind in ["scc", "llowfs"] {
        let mut meta = metadata();
        meta["wavefront_sensors"]["imaging"] = json!({"layout": {
            "kind": kind, "detector": {"name": "Detector", "rows": 256, "columns": 320, "pixel_sampling_m": [3e-5, 3e-5]},
            "acquisition": {"exposure_duration_s": 0.01, "roi_origin": [0, 0]}
        }});
        let definition = parse_metadata(&meta).unwrap();
        let document = parse_and_validate(&input(), limits()).unwrap();
        let resolved = document.resolve_instrument(&definition, limits()).unwrap();
        assert_eq!(
            dm(&resolved)
                .native_demanded
                .as_ref()
                .unwrap()
                .layout
                .command_positions()
                .len(),
            3
        );
        for overlay in [
            "shack_hartmann_wavefront_sensor",
            "pyramid_wavefront_sensor",
        ] {
            let source = input()
                .replace("shack_hartmann_wavefront_sensor", overlay)
                .replace("instrument: \"shwfs\"", "instrument: \"imaging\"");
            assert!(
                parse_and_validate(&source, limits())
                    .unwrap()
                    .resolve_instrument(&definition, limits())
                    .is_err()
            );
        }
        for (field, value) in [
            ("kind", json!("unknown")),
            ("detector", json!({"name": "Detector", "rows": 256})),
            (
                "detector",
                json!({"name": "Detector", "rows": 0, "columns": 320, "pixel_sampling_m": [3e-5, 3e-5]}),
            ),
            (
                "detector",
                json!({"name": "Detector", "rows": 16385, "columns": 320, "pixel_sampling_m": [3e-5, 3e-5]}),
            ),
            (
                "detector",
                json!({"name": "Detector", "rows": 256, "columns": 320, "pixel_sampling_m": [0, 3e-5]}),
            ),
            ("acquisition", json!({"exposure_duration_s": 0})),
            ("acquisition", json!({"exposure_duration_s": 1e-10})),
            ("acquisition", json!({"exposure_duration_s": 1e30})),
            (
                "acquisition",
                json!({"exposure_duration_s": 0.01, "roi_origin": [-1, 0]}),
            ),
            ("extra", json!(true)),
        ] {
            let mut invalid = meta.clone();
            invalid["wavefront_sensors"]["imaging"]["layout"][field] = value;
            assert!(parse_metadata(&invalid).is_err(), "accepted {kind} {field}");
        }
        meta["wavefront_sensors"]["imaging"]["layout"] =
            json!({"kind": kind, "detector": {"name": "Detector"}});
        assert!(parse_metadata(&meta).is_ok());
    }
}
