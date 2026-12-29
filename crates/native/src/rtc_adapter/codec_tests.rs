use super::*;

fn request(command: RtcCommand) -> RtcRequest {
    RtcRequest {
        id: "id".into(),
        generation: 1,
        session_id: Some("s".into()),
        command,
    }
}

#[test]
fn owner_identity_and_unknown_outcome_are_strict() {
    let request = request(RtcCommand::Status);
    let good = br#"{"version":1,"id":"id","session_id":"s","state":"Ready","result":{"outcome":"observed","lifecycle_state":"Ready","running":false,"owned_nodes":1,"owned_links":0,"discarded_buffers":0},"ok":true,"error":null}"#;
    assert!(decode(&request, good).is_ok());
    let wrong = std::str::from_utf8(good)
        .unwrap()
        .replace("\"id\":\"id\"", "\"id\":\"xx\"");
    assert!(decode(&request, wrong.as_bytes()).is_err());
    let unknown = br#"{"version":1,"id":"id","session_id":"s","state":null,"result":null,"ok":false,"error":{"field":"control.outcome","message":"deadline"}}"#;
    assert!(decode(&request, unknown).is_err());
}

#[test]
fn reset_uses_owner_titlecase_completion_state() {
    let request = request(RtcCommand::Reset);
    let reply = br#"{"version":1,"id":"id","session_id":"s","state":"Ready","result":{"session_state":"Ready","outcome":"completed"},"ok":true,"error":null}"#;
    assert!(matches!(
        decode(&request, reply).unwrap().response,
        Ok((
            RtcOutcome::Completed,
            RtcResult::Session {
                state: RtcState::Ready
            }
        ))
    ));
}

#[test]
fn supervisor_source_rejection_with_native_result_is_unknown_and_actionable() {
    let request = request(RtcCommand::SessionStart);
    let reply = br#"{"version":1,"id":"id","session_id":"s","state":"Running","result":{"native":{"session_state":"RUNNING"},"source":{"state":"paused"}},"ok":false,"error":{"field":"source.state","message":"source rejected resume"}}"#;
    let error = decode(&request, reply).unwrap_err();
    assert!(error.contains("source.state"));
    assert!(error.contains("source rejected resume"));
    assert!(error.contains("unknown"));
}

#[test]
fn empty_string_scalar_is_a_valid_owner_value() {
    let request = request(RtcCommand::PropertiesSet {
        guard: None,
        graph: "g".into(),
        values: BTreeMap::from([("n:p".into(), RtcScalar::String(String::new()))]),
    });
    let encoded = encode(&request).unwrap();
    let value: Value = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(value["argv"][4], "");
}

fn owner(command: RtcCommand, argv: &[&str], result: Value, state: &str) -> RtcResult {
    let request = request(command);
    let encoded: Value = serde_json::from_slice(&encode(&request).unwrap()).unwrap();
    assert_eq!(encoded["argv"], json!(argv));
    let reply = json!({"version":1,"id":"id","session_id":"s","state":state,"result":result,"ok":true,"error":null});
    decode(&request, &serde_json::to_vec(&reply).unwrap())
        .unwrap()
        .response
        .unwrap()
        .1
}

#[test]
fn owner_shaped_queries_decode_typed_observations() {
    assert!(matches!(
        owner(
            RtcCommand::Status,
            &["status"],
            json!({"outcome":"observed","lifecycle_state":"Ready","running":false,"owned_nodes":2,"owned_links":3,"discarded_buffers":4}),
            "Ready"
        ),
        RtcResult::Status {
            owned_nodes: 2,
            owned_links: 3,
            discarded_buffers: 4,
            ..
        }
    ));
    assert!(
        matches!(owner(RtcCommand::Groups, &["groups"], json!({"outcome":"observed","groups":{"a":"running","b":"stopped"}}), "Ready"), RtcResult::Groups(groups) if groups["a"] == RtcGroupState::Running && groups["b"] == RtcGroupState::Stopped)
    );
    assert!(
        matches!(owner(RtcCommand::Properties { graph: "g".into() }, &["properties","g"], json!({"outcome":"observed","graph":"g","properties":{"n:gain":{"type":"float","bits":1065353216},"n:enabled":{"type":"bool","value":true}}}), "Ready"), RtcResult::Properties { values, .. } if values["n:gain"] == RtcScalar::Float(1.0) && values["n:enabled"] == RtcScalar::Bool(true))
    );
    for (command, argv, property) in [
        (
            RtcCommand::PropertyGeneration {
                graph: "g".into(),
                node: "n".into(),
            },
            vec!["property-generation", "g", "n"],
            true,
        ),
        (
            RtcCommand::ParameterGeneration {
                graph: "g".into(),
                node: "n".into(),
            },
            vec!["parameter-generation", "g", "n"],
            false,
        ),
    ] {
        let result = owner(
            command,
            &argv,
            json!({"outcome":"observed","graph":"g","node":"n","requested":3,"active":2}),
            "Running",
        );
        match result {
            RtcResult::PropertyGeneration { generation, .. } if property => assert_eq!(
                generation,
                RtcGeneration {
                    requested: 3,
                    active: Some(2)
                }
            ),
            RtcResult::ParameterGeneration { generation, .. } if !property => assert_eq!(
                generation,
                RtcGeneration {
                    requested: 3,
                    active: Some(2)
                }
            ),
            _ => panic!("wrong generation kind"),
        }
    }
}

#[test]
fn owner_shaped_lifecycle_and_submission_results() {
    for (command, argv, state, expected) in [
        (
            RtcCommand::SessionStart,
            vec!["session-start"],
            "Running",
            RtcState::Running,
        ),
        (
            RtcCommand::SessionStop,
            vec!["session-stop"],
            "Ready",
            RtcState::Ready,
        ),
    ] {
        let result = owner(
            command,
            &argv,
            json!({"outcome":"completed","session_state":if expected == RtcState::Running { "RUNNING" } else { "READY" }}),
            state,
        );
        assert_eq!(result, RtcResult::Session { state: expected });
    }
    assert_eq!(
        owner(
            RtcCommand::Reset,
            &["reset"],
            json!({"outcome":"completed","session_state":"Ready"}),
            "Ready"
        ),
        RtcResult::Session {
            state: RtcState::Ready
        }
    );
    for (command, argv, requested) in [
        (
            RtcCommand::StartGroup { group: "g".into() },
            vec!["start", "g"],
            RtcGroupState::Running,
        ),
        (
            RtcCommand::StopGroup { group: "g".into() },
            vec!["stop", "g"],
            RtcGroupState::Stopped,
        ),
    ] {
        let name = if requested == RtcGroupState::Running {
            "running"
        } else {
            "stopped"
        };
        assert!(
            matches!(owner(command, &argv, json!({"outcome":"requested","group":"g","requested":name,"observed":name}), "Running"), RtcResult::Group { requested: r, observed: Some(o), .. } if r == requested && o == requested)
        );
    }
    let values = BTreeMap::from([("n:gain".into(), RtcScalar::Float(0.5))]);
    for (outcome, observed) in [("active", true), ("submitted", false)] {
        let result = owner(
            RtcCommand::PropertiesSet {
                guard: None,
                graph: "g".into(),
                values: values.clone(),
            },
            &["properties-set", "g", "n:gain", "float", "0.5"],
            json!({"outcome":outcome,"graph":"g","property_generations":[{"node":"n","requested":3,"active":if observed { Some(3) } else { Some(2) }}],"active_adoption_observed":observed}),
            "Running",
        );
        assert!(
            matches!(result, RtcResult::PropertiesSet { generations, active_adoption_observed: active, .. } if active == observed && generations["n"] == Some(RtcGeneration { requested:3, active:Some(if observed {3} else {2}) }))
        );
    }
    let parameter = RtcCommand::Parameter {
        graph: "g".into(),
        parameter: "n:p".into(),
        element_type: "F32_LE".into(),
        dimensions: vec![2, 3],
        schema: "s".into(),
        path: "/tmp/p".into(),
    };
    let result = owner(
        parameter,
        &["parameter", "g", "n:p", "F32_LE", "2x3", "s", "/tmp/p"],
        json!({"outcome":"submitted","graph":"g","parameter":"n:p","active_adoption_observed":false,"parameter_generations":{"requested":4,"active":null}}),
        "Running",
    );
    assert!(matches!(
        result,
        RtcResult::Parameter {
            generation: Some(RtcGeneration {
                requested: 4,
                active: None
            }),
            active_adoption_observed: false,
            ..
        }
    ));
}

#[test]
fn parameter_and_transaction_bounds() {
    let oversized_parameter = request(RtcCommand::Parameter {
        graph: "g".into(),
        parameter: "n:p".into(),
        element_type: "F32_LE".into(),
        dimensions: vec![u32::MAX, u32::MAX],
        schema: "s".into(),
        path: "/tmp/p".into(),
    });
    assert!(encode(&oversized_parameter).is_err());
    let values = (0..50)
        .map(|n| (format!("n:p{n}"), RtcScalar::Int(n)))
        .collect();
    assert!(
        encode(&request(RtcCommand::PropertiesSet {
            guard: None,
            graph: "g".into(),
            values
        }))
        .is_err()
    );
}
