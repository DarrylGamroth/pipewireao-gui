use super::*;

#[test]
fn source_names_allow_bounded_text() {
    for kind in ["video_source", "ndarray"] {
        let source = format!(
            "schema_version: 11\nview:\n- id: \"image\"\n  kind: {kind:?}\n  title: \"Image\"\n  source:\n    node_name: \"camera:HO / 1\"\n    media_name: \"Détecteur HO image\"\n"
        );
        let document = parse_and_validate(&source, limits()).unwrap();
        let binding = match &document.views()[0] {
            OperatorViewSpec::VideoSource(view) => &view.source,
            OperatorViewSpec::NdArray(view) => &view.source,
            _ => unreachable!(),
        };
        assert_eq!(binding.node_name, "camera:HO / 1");
        assert_eq!(binding.media_name, "Détecteur HO image");
        for field in ["node_name", "media_name"] {
            for invalid in [
                "".to_owned(),
                " ".to_owned(),
                "a\nb".to_owned(),
                "\0".to_owned(),
                "é".repeat(49),
            ] {
                let mut candidate: serde_json::Value = serde_yaml_ng::from_str(&source).unwrap();
                candidate["view"][0]["source"][field] = serde_json::Value::String(invalid.clone());
                assert_eq!(
                    parse_and_validate(&serde_yaml_ng::to_string(&candidate).unwrap(), limits()),
                    Err(ConfigError::InvalidSourceName(invalid))
                );
            }
        }
    }
}

#[test]
fn rejects_retired_or_cross_boundary_fields() {
    let mut source: serde_json::Value = serde_yaml_ng::from_str(include_str!(
        "../../../../../config/operator-views.example.yaml"
    ))
    .unwrap();
    for fields in [("agent", "sample"), ("component", "product")] {
        let mut candidate = source.clone();
        candidate["view"][0]["source"] =
            serde_json::json!({"node_name": "source", "media_name": "image"});
        let table = candidate["view"][0]["source"].as_object_mut().unwrap();
        let node = table.remove("node_name").unwrap();
        let media = table.remove("media_name").unwrap();
        table.insert(fields.0.into(), node);
        table.insert(fields.1.into(), media);
        assert!(matches!(
            parse_and_validate(&serde_yaml_ng::to_string(&candidate).unwrap(), limits()),
            Err(ConfigError::Decode(_))
        ));
    }
    for fields in [("agent", "sample"), ("node_name", "media_name")] {
        let mut candidate = source.clone();
        let table = candidate["overlay"][0]["layout"].as_object_mut().unwrap();
        let component = table.remove("component").unwrap();
        let product = table.remove("product").unwrap();
        table.insert(fields.0.into(), component);
        table.insert(fields.1.into(), product);
        assert!(matches!(
            parse_and_validate(&serde_yaml_ng::to_string(&candidate).unwrap(), limits()),
            Err(ConfigError::Decode(_))
        ));
    }
    source["view"][3]["kind"] = serde_json::Value::String("agent_status".into());
    assert!(matches!(
        parse_and_validate(&serde_yaml_ng::to_string(&source).unwrap(), limits()),
        Err(ConfigError::Decode(_))
    ));
}

#[test]
fn correction_loops_are_optional_explicit_bounded_presentation_references() {
    let source =
        "schema_version: 11\nsession:\n  label: instrument\n  graphs: [processing]\nview: []\n";
    assert!(
        parse_and_validate(source, limits())
            .unwrap()
            .session()
            .unwrap()
            .correction_loops
            .is_empty()
    );
    let mut candidate: serde_json::Value = serde_yaml_ng::from_str(source).unwrap();
    let binding = serde_json::json!({"id":"correction", "title":"Correction", "graph":"processing", "property":"closed-loop-correction:closed"});
    candidate["session"]["correction_loops"] = serde_json::json!([binding.clone()]);
    let parse = |candidate: &serde_json::Value| {
        parse_and_validate(&serde_yaml_ng::to_string(candidate).unwrap(), limits())
    };
    let document = parse(&candidate).unwrap();
    assert_eq!(
        document.session().unwrap().correction_loops[0].property,
        "closed-loop-correction:closed"
    );
    for (field, value) in [
        ("id", ""),
        ("title", " "),
        ("graph", "undeclared"),
        ("property", "closed"),
        ("property", ":closed"),
        ("property", "controller:"),
        ("property", "a:b:c"),
        ("property", "a:\nclosed"),
    ] {
        let mut invalid = candidate.clone();
        invalid["session"]["correction_loops"][0][field] = value.into();
        assert!(parse(&invalid).is_err(), "accepted {field}: {value:?}");
    }
    for field in ["id", "property"] {
        let mut duplicate = binding.clone();
        duplicate[field] = "different".into();
        // A different property still shares an ID; a different ID still shares a target.
        if field == "property" {
            duplicate[field] = "other:closed".into();
        }
        let mut invalid = candidate.clone();
        invalid["session"]["correction_loops"] = serde_json::json!([binding, duplicate]);
        assert!(parse(&invalid).is_err());
    }
    let mut invalid = candidate.clone();
    invalid["session"]["correction_loops"] =
        serde_json::json!(vec![binding.clone(); limits().max_views.get() + 1]);
    assert!(parse(&invalid).is_err());
    let mut invalid = candidate;
    invalid["session"]["correction_loops"][0]["closed"] = true.into();
    assert!(
        matches!(parse(&invalid), Err(ConfigError::Decode(_))),
        "binding must never contain saved loop state"
    );
}

#[test]
fn session_graph_targets_are_optional_exact_and_bounded() {
    let source = "schema_version: 11\nsession: {label: optical}\nview: []\n";
    let document = parse_and_validate(source, limits()).unwrap();
    assert!(document.session().unwrap().graphs.is_empty());
    let empty = source.replace("label: optical", "label: optical, graphs: []");
    assert_eq!(parse_and_validate(&empty, limits()).unwrap(), document);
    for count in [1, MAX_SESSION_GRAPHS] {
        let graphs: Vec<_> = (0..count).map(|i| format!("graph-{i}")).collect();
        let candidate = source.replace(
            "label: optical",
            &format!("label: optical, graphs: {graphs:?}"),
        );
        assert_eq!(
            parse_and_validate(&candidate, limits())
                .unwrap()
                .session()
                .unwrap()
                .graphs,
            graphs
        );
    }
    let graphs: Vec<_> = (0..=MAX_SESSION_GRAPHS)
        .map(|i| format!("graph-{i}"))
        .collect();
    let too_many = source.replace(
        "label: optical",
        &format!("label: optical, graphs: {graphs:?}"),
    );
    assert!(matches!(
        parse_and_validate(&too_many, limits()),
        Err(ConfigError::InvalidSessionGraphCount { .. })
    ));
    let duplicate = source.replace(
        "label: optical",
        "label: optical, graphs: [processing, processing]",
    );
    assert!(matches!(
        parse_and_validate(&duplicate, limits()),
        Err(ConfigError::DuplicateSessionGraph(_))
    ));
    let unknown = source.replace("label: optical", "label: optical, all_graphs: true");
    assert!(matches!(
        parse_and_validate(&unknown, limits()),
        Err(ConfigError::Decode(_))
    ));
    for candidate in [source.to_owned(), empty] {
        let mut value: serde_json::Value = serde_yaml_ng::from_str(&candidate).unwrap();
        value["session"]["correction_loops"] = serde_json::json!([{
            "id": "correction", "title": "Correction", "graph": "processing", "property": "controller:closed"
        }]);
        assert!(matches!(
            parse_and_validate(&serde_yaml_ng::to_string(&value).unwrap(), limits()),
            Err(ConfigError::InvalidCorrectionLoop(_))
        ));
    }
}
