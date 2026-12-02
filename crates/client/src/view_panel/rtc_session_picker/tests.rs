use super::*;
use crate::test_ui::HeadlessContext as _;

fn input() -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(900.0, 600.0),
        )),
        ..Default::default()
    }
}

fn record(session_id: &str) -> RtcSessionRecord {
    RtcSessionRecord {
        label: "Bench".into(),
        session_id: session_id.into(),
        owner_pid: 42,
        incarnation: 9,
        remote: "/run/user/1000/pipewireao-rtc/core".into(),
        node_name: "pipewireao.rtc.session.bench".into(),
    }
}

fn unverified(record: RtcSessionRecord) -> RtcSessionEntry {
    RtcSessionEntry {
        record: Some(record),
        verification: RtcSessionVerification::Unverified,
        detail: String::new(),
    }
}

fn view(entries: &[RtcSessionEntry]) -> RtcSessionPickerView<'_> {
    RtcSessionPickerView {
        entries,
        refreshing: false,
        selecting_session: None,
        selected: None,
        fresh_status: false,
        fresh_state: None,
        error: None,
    }
}

fn rendered_text(output: &egui::FullOutput) -> Vec<String> {
    output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.text().to_string()),
            _ => None,
        })
        .collect()
}

#[test]
fn listing_marks_hints_unverified_and_disambiguates_duplicate_labels_by_uuid() {
    let entries = [
        unverified(record("00000000-0000-4000-8000-000000000001")),
        unverified(record("00000000-0000-4000-8000-000000000002")),
    ];
    let context = egui::Context::default();
    let mut picker = RtcSessionPicker;
    let output = context.run_test_ui(input(), |ui| {
        let action = picker.show(ui, view(&entries));
        assert_eq!(action, None);
    });
    let text = rendered_text(&output).join("\n");
    assert!(text.contains("Unverified"));
    assert!(text.contains("Bench · 00000000-0000-4000-8000-000000000001"));
    assert!(text.contains("Bench · 00000000-0000-4000-8000-000000000002"));
    assert!(!text.contains("Fresh session status:"));
}

#[test]
fn explicit_selection_emits_only_the_selected_record() {
    let selected = record("00000000-0000-4000-8000-000000000001");
    let entries = [unverified(selected.clone())];
    let context = egui::Context::default();
    let mut picker = RtcSessionPicker;
    let output = context.run_test_ui(input(), |ui| {
        picker.show(ui, view(&entries));
    });
    let button = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == "Connect" => {
                Some(text.pos + text.galley.rect.center().to_vec2())
            }
            _ => None,
        })
        .expect("selection button is visible");
    let click = egui::RawInput {
        events: vec![
            egui::Event::PointerMoved(button),
            egui::Event::PointerButton {
                pos: button,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos: button,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ],
        ..input()
    };
    let mut selected_action = None;
    let _ = context.run_test_ui(click, |ui| {
        selected_action = picker.show(ui, view(&entries));
    });
    assert_eq!(
        selected_action,
        Some(RtcSessionPickerAction::VerifyAndSelect(selected))
    );
}

#[test]
fn failed_verification_is_explicit_and_never_shows_cached_lifecycle() {
    let entries = [
        RtcSessionEntry {
            record: Some(record("00000000-0000-4000-8000-000000000001")),
            verification: RtcSessionVerification::Replaced,
            detail: "session incarnation changed".into(),
        },
        RtcSessionEntry {
            record: Some(record("00000000-0000-4000-8000-000000000002")),
            verification: RtcSessionVerification::Inaccessible,
            detail: "endpoint did not respond".into(),
        },
    ];
    let context = egui::Context::default();
    let mut picker = RtcSessionPicker;
    let output = context.run_test_ui(input(), |ui| {
        picker.show(ui, view(&entries));
    });
    let text = rendered_text(&output).join("\n");
    assert!(text.contains("Replaced"));
    assert!(text.contains("Inaccessible"));
    assert!(text.contains("session incarnation changed"));
    assert!(text.contains("endpoint did not respond"));
    assert!(!text.contains("Fresh session status:"));
}

#[test]
fn verified_selection_shows_only_its_fresh_status() {
    let selected = RtcSelectedSession {
        record: record("00000000-0000-4000-8000-000000000001"),
        global_id: 57,
        object_serial: 91,
        query_token: 12,
        lifecycle: RtcSessionLifecycle::SessionReady,
    };
    let context = egui::Context::default();
    let mut picker = RtcSessionPicker;
    let output = context.run_test_ui(input(), |ui| {
        picker.show(
            ui,
            RtcSessionPickerView {
                selected: Some(&selected),
                fresh_status: true,
                fresh_state: Some(RtcState::Ready),
                ..view(&[])
            },
        );
    });
    let text = rendered_text(&output).join("\n");
    assert!(text.contains("Selected · Bench"));
    assert_eq!(text.lines().filter(|line| *line == "ready").count(), 2);
    assert!(!text.contains("Status unavailable"));
}

#[test]
fn stale_model_snapshot_hides_selected_lifecycle() {
    let selected = RtcSelectedSession {
        record: record("00000000-0000-4000-8000-000000000001"),
        global_id: 57,
        object_serial: 91,
        query_token: 12,
        lifecycle: RtcSessionLifecycle::SessionReady,
    };
    let context = egui::Context::default();
    let mut picker = RtcSessionPicker;
    let output = context.run_test_ui(input(), |ui| {
        picker.show(
            ui,
            RtcSessionPickerView {
                selected: Some(&selected),
                ..view(&[])
            },
        );
    });
    let text = rendered_text(&output).join("\n");
    assert!(text.contains("Status unavailable"));
    assert!(!text.lines().any(|line| matches!(line, "ready" | "running")));
}
