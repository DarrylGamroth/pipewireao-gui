use super::*;
use crate::test_ui::HeadlessContext as _;

fn rtc(generation: u64, session: &str) -> RtcSnapshot {
    RtcSnapshot {
        generation,
        session_id: Some(session.into()),
        connected: true,
        fresh_status: true,
        ..Default::default()
    }
}
fn descriptor(instrument: &str) -> Value {
    let (settings, schema) = match instrument {
        "one" => (
            json!({"atmosphere":{"strength":0.2,"heights":[0,1000],"speeds":[5.0,10.0]},"pupil":{"pixels":64},"profile":"standard"}),
            json!({"type":"object","properties":{
                "atmosphere":{"type":"object","title":"Air layers","properties":{
                    "strength":{"type":"number","title":"Strength","units":"m"},
                    "heights":{"type":"array","title":"Altitude","items":{"type":"integer"},"units":"m"},
                    "speeds":{"type":"array","title":"Wind","items":{"type":"number"},"units":"m/s"}}},
                "pupil":{"type":"object","readOnly":true,"properties":{"pixels":{"type":"integer"}}},
                "profile":{"type":"string","readOnly":true}}}),
        ),
        _ => (
            json!({"enabled":true,"mode":"fast","label":"another instrument","count":8}),
            json!({"type":"object","properties":{
                "enabled":{"type":"boolean","title":"Enabled"},"mode":{"type":"string","enum":["fast","slow"]},
                "label":{"type":"string"},"count":{"type":"integer"}}}),
        ),
    };
    json!({"session_id":"s","configuration_sha256":"a".repeat(64),"package":{"name":instrument},"settings":settings,"schema":schema})
}
fn loaded() -> SimulatorSettings {
    let mut model = SimulatorSettings::default();
    model.update(&rtc(1, "s"), true);
    show_settings(&mut model);
    assert!(matches!(
        model.next_request(0.0),
        Some(Request::Describe(_))
    ));
    model.receive(Ok(descriptor("one")));
    assert!(model.description.is_some());
    model
}
fn start(model: &mut SimulatorSettings) {
    model.draft["atmosphere"]["strength"] = 0.3.into();
    model.apply();
    let request = model.next_request(0.0).unwrap();
    assert_eq!(request.operation(), "start_rebuild");
    assert_eq!(request.arguments()["session_id"], "s");
    assert_eq!(
        request.arguments()["settings"]["atmosphere"]["strength"],
        0.3
    );
    assert_eq!(request.arguments()["resume_running"], true);
}
#[test]
fn two_instruments_use_the_same_generic_form_without_submission_on_render() {
    for instrument in ["one", "two"] {
        let mut model = SimulatorSettings::default();
        model.update(&rtc(1, "s"), true);
        show_settings(&mut model);
        model.next_request(0.0).unwrap();
        model.receive(Ok(descriptor(instrument)));
        let before = model.draft.clone();
        let context = egui::Context::default();
        for width in [340.0, 1200.0] {
            let output = context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 900.0),
                    )),
                    ..Default::default()
                },
                |ui| model.show(ui),
            );
            if width > 1000.0 {
                let labels: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|paint| match &paint.shape {
                        egui::Shape::Text(text) => Some(text.galley.text()),
                        _ => None,
                    })
                    .collect();
                for expected in if instrument == "one" {
                    vec!["Air layers", "Strength", "Altitude", "Wind"]
                } else {
                    vec!["Enabled", "mode", "count"]
                } {
                    assert!(
                        labels.contains(&expected),
                        "missing generic form label {expected}"
                    );
                }
            }
        }
        assert_eq!(model.draft, before);
        assert!(model.next_request(0.0).is_none());
        assert!(model.description.is_some());
    }
}
#[test]
fn description_and_drafts_are_fenced_by_exact_fresh_session_and_generation() {
    let mut model = loaded();
    model.draft["atmosphere"]["strength"] = 0.9.into();
    model.update(&rtc(2, "s"), true);
    show_settings(&mut model);
    assert!(model.description.is_none());
    assert!(model.draft.is_null());
    model.next_request(0.0).unwrap();
    model.update(&rtc(3, "different"), true);
    show_settings(&mut model);
    model.receive(Ok(descriptor("one")));
    assert!(
        model.description.is_none(),
        "late previous generation response is ignored"
    );
    model.next_request(0.0).unwrap();
    model.receive(Ok(descriptor("one")));
    assert!(
        model.description.is_none(),
        "response session must match the exact fence"
    );
    model.update(&rtc(3, "different"), false);
    assert!(model.fence.is_none());
    assert!(model.next_request(1.0).is_none());
}
#[test]
fn description_error_is_cleared_when_the_selected_session_changes() {
    let mut model = SimulatorSettings::default();
    model.update(&rtc(1, "old-session"), true);
    show_settings(&mut model);
    model.next_request(0.0).unwrap();
    model.receive(Err(ResponseError::Rejected(
        "old description unavailable".into(),
    )));
    assert_eq!(model.status, "old description unavailable");

    model.update(&rtc(2, "new-session"), true);
    show_settings(&mut model);
    assert!(model.status.is_empty());
    assert!(model.description.is_none());
    assert!(model.draft.is_null());
    assert!(
        matches!(model.next_request(1.0), Some(Request::Describe(fence))
        if fence.generation == 2 && fence.session_id == "new-session")
    );
}

#[test]
fn job_receipt_status_survives_disconnect_and_a_different_session() {
    for state in ["queued", "unknown", "failed", "complete"] {
        let mut model = loaded();
        start(&mut model);
        model.receive(Ok(json!({"id":"job-a","state":"queued"})));
        if state != "queued" {
            model.next_request(0.0).unwrap();
            model.receive(Ok(
                json!({"id":"job-a","state":state,"error":"owner explanation"}),
            ));
        }
        let status = model.status.clone();
        for (snapshot, verified) in [
            (
                RtcSnapshot {
                    generation: 1,
                    ..Default::default()
                },
                false,
            ),
            (rtc(2, "different-session"), true),
        ] {
            model.update(&snapshot, verified);
            assert_eq!(model.status, status);
            assert_eq!(model.job.as_ref().unwrap().id, "job-a");
            assert_eq!(model.job_fence.as_ref().unwrap().session_id, "s");
        }
    }
}

#[test]
fn uncertain_start_status_survives_disconnect_and_a_different_session() {
    let mut model = loaded();
    start(&mut model);
    model.receive(Err(ResponseError::Unavailable("lost start reply".into())));
    let status = model.status.clone();
    for (snapshot, verified) in [
        (
            RtcSnapshot {
                generation: 1,
                ..Default::default()
            },
            false,
        ),
        (rtc(2, "different-session"), true),
    ] {
        model.update(&snapshot, verified);
        assert_eq!(model.status, status);
        assert!(model.uncertain_start);
        assert_eq!(model.start_error.as_deref(), Some("lost start reply"));
        assert!(model.next_request(60.0).is_none());
    }
}

#[test]
fn explicit_apply_uses_complete_draft_and_polls_durable_job_at_most_once_a_second() {
    let mut model = loaded();
    model.draft["atmosphere"]["strength"] = 0.3.into();
    assert!(
        model.next_request(0.0).is_none(),
        "editing never sends a request"
    );
    start(&mut model);
    assert!(model.next_request(0.0).is_none(), "one request in flight");
    assert_eq!(model.job_poll_delay(0.0), None);
    model.receive(Ok(json!({"id":"job-a","state":"queued"})));
    let disconnected = RtcSnapshot {
        generation: 1,
        ..Default::default()
    };
    model.update(&disconnected, false);
    assert!(matches!(model.next_request(1.0),Some(Request::Job(id)) if id == "job-a"));
    model.receive(Ok(json!({"id":"job-a","state":"preparing"})));
    assert_eq!(
        model.job_poll_delay(1.5),
        Some(std::time::Duration::from_millis(500))
    );
    assert!(model.next_request(1.999).is_none());
    assert!(model.next_request(2.0).is_some());
    model.receive(Ok(json!({"id":"job-a","state":"complete","locator":"/tmp/new.pod","session_id":"replacement"})));
    assert_eq!(model.job_poll_delay(2.0), None);
    assert!(
        model.reconnect_allowed,
        "endpoint loss must not strand explicit reconnect"
    );
    assert!(
        model.next_request(3.0).is_none(),
        "completion does not automatically reconnect or send RTC commands"
    );
    model.update(&rtc(2, "replacement"), true);
    show_settings(&mut model);
    assert!(
        !model.reconnect_allowed,
        "a different attachment cannot be replaced by an old job"
    );
}
#[test]
fn unknown_start_is_retained_and_never_retried() {
    let mut model = loaded();
    start(&mut model);
    model.receive(Err(ResponseError::Unavailable("lost response".into())));
    assert!(model.uncertain_start);
    model.apply();
    assert!(model.next_request(60.0).is_none());
    assert!(model.status.contains("Unknown rebuild outcome"));
    model.reload();
    model.next_request(61.0).unwrap();
    model.receive(Ok(descriptor("one")));
    assert_eq!(model.start_error.as_deref(), Some("lost response"));
    assert!(
        model.uncertain_start,
        "reloading observations cannot resolve an unknown start"
    );
}
#[test]
fn terminal_receipts_survive_refresh_failure_and_unsent_refresh() {
    for (terminal, expected) in [
        ("complete", JobState::Complete),
        ("failed", JobState::Failed),
    ] {
        let mut model = loaded();
        start(&mut model);
        model.receive(Ok(json!({"id": "job-a", "state": "queued"})));
        assert!(matches!(model.next_request(1.0), Some(Request::Job(_))));
        model.receive(Ok(json!({"id": "job-a", "state": terminal})));
        model.refresh_receipt();
        assert!(matches!(model.next_request(2.0), Some(Request::Job(_))));
        model.receive(Err(ResponseError::Unavailable("refresh timed out".into())));
        assert_eq!(model.status, "refresh timed out");
        assert_eq!(model.job.as_ref().unwrap().state, expected);

        model.refresh_receipt();
        model.reject_unsent_request("connection closed");
        assert_eq!(model.status, "connection closed");
        assert_eq!(model.job.as_ref().unwrap().state, expected);
        assert!(model.next_request(3.0).is_none());
    }
}

#[test]
fn failed_unknown_and_changed_job_identity_are_retained() {
    for state in ["failed", "unknown"] {
        let mut model = loaded();
        start(&mut model);
        model.receive(Ok(json!({"id":"job-a","state":"queued"})));
        model.next_request(0.0).unwrap();
        model.receive(Ok(
            json!({"id":"job-a","state":state,"error":"owner explanation"}),
        ));
        assert_eq!(
            model.job.as_ref().unwrap().error.as_deref(),
            Some("owner explanation")
        );
        assert!(model.next_request(10.0).is_none());
    }
    let mut model = loaded();
    start(&mut model);
    model.receive(Ok(json!({"id":"job-a","state":"queued"})));
    model.next_request(0.0).unwrap();
    model.receive(Ok(json!({"id":"other-job","state":"complete"})));
    assert_eq!(model.job.as_ref().unwrap().state, JobState::Unknown);
    assert_eq!(model.job.as_ref().unwrap().id, "job-a");
}
#[test]
fn owner_rejection_is_distinct_from_an_unknown_mutation() {
    let mut model = loaded();
    start(&mut model);
    model.receive(Err(ResponseError::Rejected("invalid atmosphere".into())));
    assert!(!model.uncertain_start);
    assert!(model.next_request(30.0).is_none());
    assert_eq!(model.status, "invalid atmosphere");
}
#[test]
fn explicit_reload_discards_draft_and_preserves_terminal_receipt() {
    let mut model = loaded();
    model.draft["atmosphere"]["strength"] = 0.9.into();
    model.job = Some(
        serde_json::from_value(json!({"id":"job-a","state":"failed","error":"preparation failed"}))
            .unwrap(),
    );
    model.reload();
    assert!(model.description.is_none());
    assert!(model.draft.is_null());
    assert!(matches!(
        model.next_request(0.0),
        Some(Request::Describe(_))
    ));
    model.receive(Ok(descriptor("one")));
    assert_eq!(model.draft["atmosphere"]["strength"], 0.2);
    assert_eq!(model.job.as_ref().unwrap().state, JobState::Failed);
}

#[test]
fn simulator_form_requires_explicit_view_opt_in() {
    use crate::operator_view::{NodePropertiesView, OperatorViewSpec};
    let mut declaration = json!({"id":"status","title":"Simulator status","source":{"node_name":"source","media_name":"status"},"properties":[{"name":"sequence","title":"Sequence"}]});
    let view: NodePropertiesView = serde_json::from_value(declaration.clone()).unwrap();
    assert!(!view.simulator_settings);
    let mut panel = crate::view_panel::ViewPanel::new(OperatorViewSpec::NodeProperties(view));
    assert!(panel.simulator_settings_mut().is_none());
    declaration["simulator_settings"] = true.into();
    let view = serde_json::from_value(declaration).unwrap();
    let mut panel = crate::view_panel::ViewPanel::new(OperatorViewSpec::NodeProperties(view));
    assert!(panel.simulator_settings_mut().is_some());
}

#[test]
#[ignore = "requires a scientific-owner-generated JSON description in PIPEWIREAO_SIMULATOR_DESCRIPTOR_FIXTURE"]
fn owner_description_renders_without_mutation() {
    let path = std::env::var("PIPEWIREAO_SIMULATOR_DESCRIPTOR_FIXTURE").unwrap();
    let value: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let description: Description = serde_json::from_value(value.clone()).unwrap();
    let mut model = SimulatorSettings::default();
    model.update(&rtc(1, &description.session_id), true);
    show_settings(&mut model);
    model.next_request(0.0).unwrap();
    model.receive(Ok(value));
    assert!(model.description.is_some(), "{}", model.status);
    let context = egui::Context::default();
    let output = context.run_test_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 1200.0),
            )),
            ..Default::default()
        },
        |ui| model.show(ui),
    );
    let labels: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|paint| match &paint.shape {
            egui::Shape::Text(text) => Some(text.galley.text()),
            _ => None,
        })
        .collect();
    assert!(labels.contains(&"Reference wavelength (nm)"));
    assert!(
        labels.contains(&"500"),
        "owner-scaled wavelength must display in nm"
    );
    assert_eq!(model.draft, description.settings);
    assert!(model.next_request(1.0).is_none());
}

#[test]
fn explicit_receipt_refresh_reconciles_known_jobs_without_retrying_rebuilds() {
    for state in ["unknown", "failed", "complete"] {
        let mut model = loaded();
        start(&mut model);
        model.receive(Ok(json!({"id":"job-a","state":"queued","launch_acknowledged":false,"error":"launch acknowledgement lost"})));
        assert_eq!(
            model.job.as_ref().unwrap().error.as_deref(),
            Some("launch acknowledgement lost")
        );
        model.refresh_receipt();
        assert!(
            model.queued.is_none(),
            "active jobs already poll automatically"
        );
        model.next_request(0.0).unwrap();
        model.receive(Ok(
            json!({"id":"job-a","state":state,"error":"earlier receipt"}),
        ));
        model.update(
            &RtcSnapshot {
                generation: 1,
                ..Default::default()
            },
            false,
        );
        assert!(
            model.next_request(0.5).is_none(),
            "retained receipts do not poll automatically"
        );
        model.refresh_receipt();
        assert!(
            model.next_request(0.5).is_none(),
            "manual reads share the one-Hz bound"
        );
        let request = model.next_request(1.0).unwrap();
        assert!(matches!(request,Request::Job(ref id) if id == "job-a"));
        assert_eq!(request.operation(), "job");
        assert_eq!(request.arguments(), json!({"id":"job-a"}));
        model.refresh_receipt();
        assert!(
            model.queued.is_none(),
            "a receipt read remains bounded to one request"
        );
        model.receive(Ok(json!({"id":"job-a","state":"complete","locator":"/tmp/replacement.pod","session_id":"replacement"})));
        assert_eq!(model.job.as_ref().unwrap().state, JobState::Complete);
        assert_eq!(model.job.as_ref().unwrap().error, None);
        assert_eq!(model.job_fence.as_ref().unwrap().session_id, "s");
        assert!(
            model.take_reconnect().is_none(),
            "receipt refresh never reconnects automatically"
        );
        assert!(
            model.next_request(5.0).is_none(),
            "refresh never retries the mutation"
        );
    }
    let mut model = loaded();
    start(&mut model);
    model.receive(Err(ResponseError::Unavailable("lost start reply".into())));
    model.refresh_receipt();
    assert!(
        model.next_request(5.0).is_none(),
        "unknown starts without an ID cannot be refreshed or retried"
    );
    assert!(model.uncertain_start);
}

#[test]
fn replacement_session_loads_settings_while_retaining_terminal_receipt() {
    for state in ["complete", "failed", "unknown"] {
        let mut model = loaded();
        start(&mut model);
        model.receive(Ok(json!({"id":"job-a","state":"queued"})));
        model.next_request(0.0).unwrap();
        model.receive(Ok(json!({"id":"job-a","state":state})));
        assert!(model.next_request(1.0).is_none());
        model.update(&rtc(2, "replacement"), true);
        show_settings(&mut model);
        if state == "unknown" {
            assert!(
                model.next_request(2.0).is_none(),
                "unknown jobs never advance automatically"
            );
        } else {
            assert!(
                matches!(model.next_request(2.0), Some(Request::Describe(fence))
                if fence.generation == 2 && fence.session_id == "replacement")
            );
            assert!(
                model.next_request(3.0).is_none(),
                "one description request in flight"
            );
            let mut description = descriptor("one");
            description["session_id"] = "replacement".into();
            model.receive(Ok(description));
            assert_eq!(
                model.description.as_ref().unwrap().session_id,
                "replacement"
            );
            assert!(model.next_request(4.0).is_none());
        }
        assert_eq!(model.job.as_ref().unwrap().id, "job-a");
        assert_eq!(model.job_fence.as_ref().unwrap().session_id, "s");
    }
}

#[test]
fn spectral_controls_edit_independently_and_apply_the_complete_owner_settings() {
    fn click(position: egui::Pos2) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(position),
            egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }
    fn frame(
        context: &egui::Context,
        model: &mut SimulatorSettings,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 1400.0),
                )),
                events,
                ..Default::default()
            },
            |ui| model.show(ui),
        )
    }
    fn position(output: &egui::FullOutput, label: &str, index: usize) -> egui::Pos2 {
        output
            .shapes
            .iter()
            .filter_map(|paint| match &paint.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.pos + text.galley.size() * 0.5)
                }
                _ => None,
            })
            .nth(index)
            .unwrap_or_else(|| panic!("missing {label} #{index}"))
    }
    let branch = json!({"type":"object","properties":{
        "wavelength_um":{"type":"number","title":"Wavelength","units":"µm"},
        "fractional_bandwidth":{"type":"number","title":"Fractional bandwidth","minimum":0,"exclusiveMaximum":2},
        "samples":{"type":"integer","title":"Spectral samples","minimum":1,"maximum":64},
        "filter":{"type":"string","title":"Filter","enum":["none","H-band","K-band"]}
    }});
    let settings = json!({
        "spectra":{
            "scc":{"wavelength_um":1.55,"fractional_bandwidth":0.05,"samples":3,"filter":"none"},
            "llowfs":{"wavelength_um":1.65,"fractional_bandwidth":0.15,"samples":5,"filter":"none"}
        },
        "geometry":{"pupil_pixels":64}
    });
    let mut model = SimulatorSettings::default();
    model.update(&rtc(1, "s"), true);
    show_settings(&mut model);
    model.next_request(0.0).unwrap();
    model.receive(Ok(json!({"session_id":"s","configuration_sha256":"a".repeat(64),
        "package":{"name":"declared-optics"},"settings":settings,
        "schema":{"type":"object","properties":{
            "spectra":{"type":"object","properties":{"scc":branch,"llowfs":branch}},
            "geometry":{"type":"object","readOnly":true,"properties":{"pupil_pixels":{"type":"integer"}}}
        }}})));
    assert!(model.description.is_some(), "{}", model.status);
    let context = egui::Context::default();
    for _ in 0..3 {
        frame(&context, &mut model, vec![]);
    }
    let mut expected = settings.clone();
    for (old, new, path) in [
        ("1.55", "1.6", "/spectra/scc/wavelength_um"),
        ("1.65", "1.7", "/spectra/llowfs/wavelength_um"),
        ("0.05", "0.1", "/spectra/scc/fractional_bandwidth"),
        ("0.15", "0.2", "/spectra/llowfs/fractional_bandwidth"),
        ("3", "7", "/spectra/scc/samples"),
        ("5", "9", "/spectra/llowfs/samples"),
        ("64", "128", "/geometry/pupil_pixels"),
    ] {
        let output = frame(&context, &mut model, vec![]);
        frame(&context, &mut model, click(position(&output, old, 0)));
        frame(&context, &mut model, vec![]);
        frame(
            &context,
            &mut model,
            vec![
                egui::Event::Text(new.into()),
                egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        if !path.starts_with("/geometry") {
            *expected.pointer_mut(path).unwrap() = serde_json::from_str(new).unwrap();
        }
        assert_eq!(model.draft, expected, "editing {path}");
        assert!(model.next_request(0.0).is_none());
    }
    for (choice, path) in [
        ("K-band", "/spectra/llowfs/filter"),
        ("H-band", "/spectra/scc/filter"),
    ] {
        let output = frame(&context, &mut model, vec![]);
        frame(&context, &mut model, click(position(&output, "none", 0)));
        let output = frame(&context, &mut model, vec![]);
        frame(&context, &mut model, click(position(&output, choice, 0)));
        frame(&context, &mut model, vec![]);
        *expected.pointer_mut(path).unwrap() = choice.into();
        assert_eq!(model.draft, expected);
        assert!(model.next_request(0.0).is_none());
    }
    let output = frame(&context, &mut model, vec![]);
    frame(
        &context,
        &mut model,
        click(position(&output, "Apply and restart", 0)),
    );
    let request = model
        .next_request(0.0)
        .expect("explicit Apply queues rebuild");
    assert!(matches!(request, Request::Rebuild { .. }));
    assert_eq!(request.arguments()["settings"], expected);
    assert_eq!(request.arguments()["session_id"], "s");
    assert_eq!(request.arguments()["configuration_sha256"], "a".repeat(64));
    assert_eq!(request.arguments()["resume_running"], true);
}

fn show_settings(model: &mut SimulatorSettings) {
    let context = egui::Context::default();
    let _ = context.run_test_ui(egui::RawInput::default(), |ui| model.show(ui));
}

#[test]
fn initial_description_waits_for_settings_ui_and_is_not_retried_on_render() {
    let mut model = SimulatorSettings::default();
    model.update(&rtc(1, "s"), true);
    assert!(model.next_request(0.0).is_none());
    show_settings(&mut model);
    assert!(matches!(
        model.next_request(1.0),
        Some(Request::Describe(_))
    ));
    model.receive(Err(ResponseError::Unavailable(
        "description unavailable".into(),
    )));
    show_settings(&mut model);
    assert!(model.next_request(2.0).is_none());
    model.reload();
    assert!(matches!(
        model.next_request(3.0),
        Some(Request::Describe(_))
    ));
    model.receive(Ok(descriptor("one")));
    assert!(model.next_request(4.0).is_none());
}

#[test]
fn settings_interest_does_not_carry_into_a_hidden_new_session() {
    let mut model = SimulatorSettings::default();
    model.update(&rtc(1, "s"), true);
    show_settings(&mut model);
    model.update(&rtc(2, "replacement"), true);
    assert!(model.next_request(0.0).is_none());
    show_settings(&mut model);
    assert!(
        matches!(model.next_request(1.0), Some(Request::Describe(fence)) if fence.generation == 2 && fence.session_id == "replacement")
    );
}

#[test]
fn explicit_reload_can_load_hidden_settings_without_a_second_automatic_read() {
    let mut model = SimulatorSettings::default();
    model.update(&rtc(1, "s"), true);
    model.reload();
    assert!(matches!(
        model.next_request(0.0),
        Some(Request::Describe(_))
    ));
    model.receive(Ok(descriptor("one")));
    show_settings(&mut model);
    assert!(model.next_request(1.0).is_none());
}

#[test]
fn node_settings_wait_for_the_startup_section_to_expand() {
    use crate::view_panel::{PanelContent, ViewPanel, ViewPanelOptions};
    let spec = serde_json::from_value(json!({"kind":"node_properties","id":"settings","title":"Settings","source":{"node_name":"source","media_name":"status"},"properties":[],"simulator_settings":true})).unwrap();
    let mut view = ViewPanel::new(spec);
    view.simulator_settings_mut()
        .unwrap()
        .update(&rtc(1, "s"), true);
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    let render = |view: &mut ViewPanel, events| {
        context.run_test_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                view.show_content(
                    ui,
                    &crate::client::ClientSnapshot::default(),
                    ViewPanelOptions {
                        show_tooltips: false,
                        direct_engineering_access: false,
                        content: PanelContent::Settings,
                    },
                    &mut Vec::new(),
                );
            },
        )
    };
    let collapsed = render(&mut view, vec![]);
    assert!(
        view.simulator_settings_mut()
            .unwrap()
            .next_request(0.0)
            .is_none()
    );
    let position = collapsed
        .shapes
        .iter()
        .find_map(|paint| match &paint.shape {
            egui::Shape::Text(text) if text.galley.text() == "Startup settings" => {
                Some(text.pos + text.galley.size() * 0.5)
            }
            _ => None,
        })
        .expect("Startup settings section");
    render(
        &mut view,
        vec![
            egui::Event::PointerMoved(position),
            egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    assert!(matches!(
        view.simulator_settings_mut().unwrap().next_request(1.0),
        Some(Request::Describe(_))
    ));
}

#[test]
fn unsupported_startup_settings_disable_reload_until_session_changes() {
    let mut model = SimulatorSettings::default();
    model.update(&rtc(1, "current"), true);
    show_settings(&mut model);
    assert!(matches!(
        model.next_request(0.0),
        Some(Request::Describe(_))
    ));
    model.receive(Err(ResponseError::Rejected(
        "Management owner: ArgumentError: unsupported management request domain".into(),
    )));
    assert_eq!(
        model.status,
        "Edit startup settings in the HIL configuration."
    );
    model.reload();
    show_settings(&mut model);
    assert!(model.next_request(1.0).is_none());
    model.update(&rtc(2, "other"), true);
    show_settings(&mut model);
    assert!(matches!(
        model.next_request(2.0),
        Some(Request::Describe(_))
    ));
}
