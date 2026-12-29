use super::*;
use pipewireao_gui::{
    client::{
        AdapterEvent, ConnectionGeneration, ConnectionStatus, GraphSnapshot, IntegerConstraint,
        IntegerStorage, NodeIdentity, NodeSnapshot, PropInfoSnapshot, PropertyRole, PropertyShape,
        SourceControlObservation,
    },
    rtc::{RtcEvent, RtcOutcome, RtcReply, RtcSessionLifecycle, RtcSessionRecord, RtcState},
};
use pipewireao_gui_native::rtc_adapter::TestRtcPeer;
use ratatui::{Terminal, backend::TestBackend};

const GRAPH: &str = "fixture-graph";
const PROPERTY: &str = "filter:count";
const SECOND_PROPERTY: &str = "filter:other";
const BOOLEAN_PROPERTY: &str = "filter:closed";

fn app() -> (App, TestRtcPeer) {
    let mut app = App::new(
        Some(SessionBinding {
            label: "fixture".into(),
            graphs: vec![GRAPH.into()],
            instrument: None,
            correction_loops: Vec::new(),
        }),
        Some(Target {
            graph: GRAPH.into(),
            property: PROPERTY.into(),
        }),
    );
    app.selected = Some(RtcSelectedSession {
        record: RtcSessionRecord {
            label: "fixture".into(),
            session_id: "fixture-id".into(),
            owner_pid: 5,
            incarnation: 7,
            remote: "fixture-remote".into(),
            node_name: "fixture-session".into(),
        },
        global_id: 10,
        object_serial: 42,
        query_token: 12,
        lifecycle: RtcSessionLifecycle::Running,
    });
    let (adapter, peer) = RtcAdapter::test_peer(app.rtc.connect());
    app.session.active = Some(adapter);
    app.observed_remote = Some("fixture-remote".into());
    update_graph(&mut app, 1);
    app.submit(RtcCommand::Status).unwrap();
    let request = peer.take_request().unwrap();
    reply(
        &peer,
        request,
        RtcResult::Status {
            lifecycle_state: RtcState::Running,
            running: true,
            owned_nodes: 1,
            owned_links: 0,
            discarded_buffers: 0,
        },
    );
    assert!(app.poll());
    assert_properties(&peer, 2);
    assert!(app.poll());
    (app, peer)
}

fn update_graph(app: &mut App, revision: u64) {
    update_graph_properties(app, revision, []);
}

fn update_graph_properties(
    app: &mut App,
    revision: u64,
    extra: impl IntoIterator<Item = PropInfoSnapshot>,
) {
    let generation = ConnectionGeneration(1);
    let source = NodeIdentity::with_object_serial(generation, 12, Some(23));
    let property = |name: &str| PropInfoSnapshot {
        key: PropertyKey::Name(name.into()),
        name: name.into(),
        display_name: None,
        description: None,
        group: None,
        visibility: None,
        shape: PropertyShape::Integer {
            storage: IntegerStorage::Int,
            constraint: IntegerConstraint {
                default: 2,
                minimum: Some(0),
                maximum: Some(8),
                step: Some(2),
            },
        },
        writable: true,
        role: PropertyRole::Value,
    };
    app.graph.reduce_event(AdapterEvent::Graph {
        generation,
        revision,
        snapshot: GraphSnapshot {
            connection_status: ConnectionStatus::Connected,
            nodes: vec![NodeSnapshot {
                identity: Some(source),
                has_controls: true,
                name: GRAPH.into(),
                ..Default::default()
            }],
            controls: vec![SourceControlObservation {
                source,
                prop_info_revision: revision,
                properties: [
                    property(PROPERTY),
                    property(SECOND_PROPERTY),
                    PropInfoSnapshot {
                        shape: PropertyShape::Boolean { default: false },
                        ..property(BOOLEAN_PROPERTY)
                    },
                ]
                .into_iter()
                .chain(extra)
                .collect(),
                props: None,
                diagnostic: None,
            }],
            ..Default::default()
        },
    });
}

fn reply(peer: &TestRtcPeer, request: RtcRequest, result: RtcResult) {
    let state = match result {
        RtcResult::Status {
            lifecycle_state, ..
        } => lifecycle_state,
        RtcResult::Session { state } => state,
        _ => RtcState::Running,
    };
    peer.send(RtcEvent::Reply {
        generation: request.generation,
        reply: RtcReply {
            accepted: Some(true),
            id: request.id,
            session_id: Some("fixture-id".into()),
            state: Some(state),
            response: Ok((
                if request.command.is_mutation() {
                    RtcOutcome::Submitted
                } else {
                    RtcOutcome::Observed
                },
                result,
            )),
        },
    });
}

fn assert_properties(peer: &TestRtcPeer, value: i32) {
    let request = peer.take_request().expect("a Properties query");
    assert_eq!(
        request.command,
        RtcCommand::Properties {
            graph: GRAPH.into()
        }
    );
    reply(
        peer,
        request,
        RtcResult::Properties {
            graph: GRAPH.into(),
            values: [(PROPERTY.into(), RtcScalar::Int(value))].into(),
        },
    );
}

fn stage(app: &mut App, peer: &TestRtcPeer) {
    app.key(KeyCode::Char('e'));
    app.key(KeyCode::Char('4'));
    app.key(KeyCode::Enter);
    assert!(matches!(app.edit, Some(Edit::Confirm(_))), "{}", app.status);
    assert!(peer.take_request().is_none());
}

fn request_write(app: &mut App, peer: &TestRtcPeer) -> RtcRequest {
    stage(app, peer);
    app.key(KeyCode::Char('y'));
    assert_properties(peer, 2);
    app.poll();
    let write = peer
        .take_request()
        .expect("write after the current value was checked");
    assert_eq!(
        write.command,
        RtcCommand::PropertiesSet {
            guard: None,
            graph: GRAPH.into(),
            values: [(PROPERTY.into(), RtcScalar::Int(4))].into(),
        }
    );
    write
}

fn status_reply(peer: &TestRtcPeer, state: RtcState) {
    let request = peer.take_request().expect("a Status request");
    assert_eq!(request.command, RtcCommand::Status);
    reply(
        peer,
        request,
        RtcResult::Status {
            lifecycle_state: state,
            running: state == RtcState::Running,
            owned_nodes: 1,
            owned_links: 0,
            discarded_buffers: 0,
        },
    );
}

#[test]
fn keyboard_help_lists_available_rtc_commands_and_captures_keystrokes() {
    for (state, key, command, label) in [
        (RtcState::Ready, 'S', RtcCommand::SessionStart, "Start"),
        (RtcState::Running, 'T', RtcCommand::SessionStop, "Stop"),
        (RtcState::Ready, 'R', RtcCommand::Reset, "Reset"),
        (RtcState::Running, 'f', RtcCommand::Status, "Refresh"),
    ] {
        let (mut app, peer) = app();
        app.target = None;
        app.submit(RtcCommand::Status).unwrap();
        status_reply(&peer, state);
        app.poll();

        let modifiers = if key.is_ascii_uppercase() {
            KeyModifiers::SHIFT
        } else {
            KeyModifiers::NONE
        };
        app.key(KeyCode::F(1));
        let mut terminal = Terminal::new(TestBackend::new(76, 28)).unwrap();
        let output: String = terminal
            .draw(|frame| {
                crate::view::draw(frame, &mut app);
            })
            .unwrap()
            .buffer
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(output.contains("Keyboard shortcuts"));
        assert!(output.contains(&format!("[{key}]  {label}")));
        app.key_event(KeyEvent::new(KeyCode::Char(key), modifiers));
        assert!(peer.take_request().is_none());
        app.key(KeyCode::Esc);
        app.key_event(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        assert!(app.selected.is_some());
        app.key_event(KeyEvent::new(
            KeyCode::Char(key),
            modifiers | KeyModifiers::ALT,
        ));
        assert!(peer.take_request().is_none());
        app.key_event(KeyEvent::new(KeyCode::Char(key), modifiers));
        assert_eq!(peer.take_request().unwrap().command, command);
    }
}

#[test]
fn compact_session_tiles_keep_the_session_and_loop_state_visible() {
    use crate::mouse::Button;

    let (mut app, peer) = app();
    app.target = None;
    app.entries = vec![RtcSessionEntry::verified(app.selected.as_ref().unwrap())];
    app.binding
        .as_mut()
        .unwrap()
        .correction_loops
        .push(CorrectionLoopBinding {
            id: "correction".into(),
            title: "Correction".into(),
            graph: GRAPH.into(),
            property: BOOLEAN_PROPERTY.into(),
        });
    app.submit(RtcCommand::Properties {
        graph: GRAPH.into(),
    })
    .unwrap();
    reply(
        &peer,
        peer.take_request().unwrap(),
        RtcResult::Properties {
            graph: GRAPH.into(),
            values: [(BOOLEAN_PROPERTY.into(), RtcScalar::Bool(true))].into(),
        },
    );
    app.poll();
    assert_eq!(app.loop_closed(0), Some(true));

    for (width, height) in [(40, 14), (140, 32)] {
        if width > 40 {
            app.workspace.resize(width);
            app.workspace.toggle();
            crate::workspace::apply(
                &mut app,
                pipewireao_gui::workspace_navigation::Action::SetVisibility(Panel::Graph, true),
            );
            app.show_page(Page::Sessions);
            app.toggle_settings();
        }
        let mut targets = crate::mouse::MouseTargets::default();
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let buffer = terminal
            .draw(|frame| targets = crate::view::draw(frame, &mut app))
            .unwrap()
            .buffer;
        let tile = targets
            .tiles
            .iter()
            .find_map(|&(panel, rect)| (panel == Panel::Session).then_some(rect))
            .unwrap();
        if width > 40 {
            assert!((42..64).contains(&tile.width));
            assert!(
                targets
                    .tiles
                    .iter()
                    .any(|(panel, _)| *panel == Panel::Graph)
            );
            assert!(app.settings_open());
        }
        let row = |y| {
            (tile.x..tile.right())
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        };
        assert!((tile.y..tile.bottom()).any(|y| row(y).contains("fixture-id")));
        let state = (tile.y..tile.bottom())
            .find(|&y| row(y).contains("Correction · Closed"))
            .expect("separated loop name and state");
        let action = targets
            .buttons
            .iter()
            .find_map(|(rect, button)| {
                matches!(button, Button::Loop(0, LoopIntent::Set(false))).then_some(*rect)
            })
            .expect("visible Open action");
        assert_eq!(action.y, state + 1);
        assert!(row(action.y).contains("[Open]"));
    }
}

#[test]
fn graph_properties_show_differences_and_hide_diagnostics_by_default() {
    use pipewireao_gui::filter_graph::{StageProperty, StageSettings};
    let settings = || {
        let mut values = StageSettings::default();
        values.properties.insert(
            "closed".into(),
            StageProperty {
                current: "true".into(),
                startup: Some("false".into()),
            },
        );
        values.configuration.insert("size".into(), "2".into());
        values
            .diagnostics
            .insert("active-generation".into(), "1".into());
        values
    };
    let mut rows = Vec::new();
    super::append_graph_settings(&mut rows, settings(), false);
    let text = rows.join("\n");
    assert!(text.contains("closed  true  (startup false)") && text.contains("size  2"));
    assert!(!text.contains("active-generation"));
    super::append_graph_settings(&mut rows, settings(), true);
    assert!(rows.join("\n").contains("active-generation"));
}

#[test]
fn graph_keyboard_expansion_shows_filter_stages_and_boundary() {
    let (mut app, _peer) = app();
    let generation = ConnectionGeneration(1);
    let mut nodes = app.graph.snapshot().nodes.clone();
    let owner=NodeSnapshot{
        identity: Some(NodeIdentity::with_object_serial(generation,10,Some(42))),
        name:"fixture-session".into(),
        info_properties:std::sync::Arc::new(std::collections::BTreeMap::from([
            ("pipewireao.rtc-control.profile".into(),"pipewireao.rtc.session/1".into()),
            ("pipewireao.rtc.session.session-uuid".into(),"fixture-id".into()),
            ("pipewireao.rtc.session.graphs".into(),r#"{"schema_version":1,"graphs":[{"name":"fixture-graph","backend":"FGN","nodes":[{"name":"mixer","label":"Gain"}],"links":[],"inputs":[{"name":"raw","endpoint":"mixer:x"}],"outputs":[]}]}"#.into()),
            ("pipewireao.rtc.session.graphs.sha256".into(),"186dce7cd2fbf9754f21d657a767252af1f5e54e30a587501b57ac26d3e98085".into()),
        ])),..Default::default()
    };
    use pipewireao_gui::client::{ObservedPropertyValue, PropertyValue};
    nodes[0].props_params = Some(std::sync::Arc::new(std::collections::BTreeMap::from([
        (
            "mixer:level".into(),
            ObservedPropertyValue::Value(PropertyValue::Integer(42)),
        ),
        (
            "mixer:active-generation".into(),
            ObservedPropertyValue::Value(PropertyValue::Integer(1)),
        ),
    ])));
    nodes.push(owner);
    app.graph.reduce_event(AdapterEvent::Graph {
        generation,
        revision: 2,
        snapshot: GraphSnapshot {
            connection_status: ConnectionStatus::Connected,
            nodes,
            ..Default::default()
        },
    });
    app.show_page(Page::Graph);
    app.poll();
    let mut terminal = Terminal::new(TestBackend::new(130, 35)).unwrap();
    let mut screen = |app: &mut App| {
        terminal
            .draw(|frame| {
                crate::view::draw(frame, app);
            })
            .unwrap();
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>()
    };
    assert!(screen(&mut app).contains("[+] fixture-graph"));
    app.key(KeyCode::Enter);
    let text = screen(&mut app);
    assert!(text.contains("mixer · Gain"), "{text}");
    assert!(text.contains("raw → mixer:x"));
    app.key(KeyCode::Char('p'));
    let properties = screen(&mut app);
    assert!(properties.contains("level  42"), "{properties}");
    assert!(!properties.contains("active-generation"));
    app.key(KeyCode::Char('D'));
    assert!(screen(&mut app).contains("active-generation  1"));
    app.key(KeyCode::Char('p'));
    assert!(screen(&mut app).contains("raw → mixer:x"));
    app.key(KeyCode::PageDown);
    app.key(KeyCode::PageUp);
    app.key(KeyCode::Enter);
    assert!(!screen(&mut app).contains("mixer · Gain"));
}

#[test]
fn lifecycle_controls_use_fresh_owner_state_and_refresh_after_acceptance() {
    use crate::mouse::Button;
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

    let (mut app, peer) = app();
    app.target = None;
    let mut terminal = Terminal::new(TestBackend::new(110, 24)).unwrap();
    let mut mouse = None;
    terminal
        .draw(|frame| mouse = Some(crate::view::draw(frame, &mut app)))
        .unwrap();
    let mouse = mouse.unwrap();
    let click = |control, app: &mut App| {
        let area = mouse
            .buttons
            .iter()
            .find_map(|(area, button)| {
                matches!(button, Button::Session(candidate) if *candidate == control)
                    .then_some(area)
            })
            .expect("enabled session button");
        mouse.handle(
            app,
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: area.x,
                row: area.y,
                modifiers: KeyModifiers::empty(),
            },
        )
    };
    assert!(!app.session_control_available(SessionControl::Start));
    assert!(!app.session_control_available(SessionControl::Reset));
    app.key(KeyCode::Char('S'));
    assert!(peer.take_request().is_none());
    assert!(click(SessionControl::Stop, &mut app));
    let request = peer.take_request().unwrap();
    assert_eq!(request.command, RtcCommand::SessionStop);
    assert!(!app.session_control_available(SessionControl::Refresh));
    reply(
        &peer,
        request,
        RtcResult::Session {
            state: RtcState::Ready,
        },
    );
    app.poll();
    assert!(!app.session_control_available(SessionControl::Start));
    status_reply(&peer, RtcState::Ready);
    app.poll();
    assert!(!app.session_control_available(SessionControl::Stop));
    assert!(app.session_control_available(SessionControl::Reset));
    app.key(KeyCode::Char('R'));
    let request = peer.take_request().unwrap();
    assert_eq!(request.command, RtcCommand::Reset);
    reply(
        &peer,
        request,
        RtcResult::Session {
            state: RtcState::Ready,
        },
    );
    app.poll();
    assert!(!app.session_control_available(SessionControl::Start));
    assert!(click(SessionControl::Refresh, &mut app));
    status_reply(&peer, RtcState::Ready);
    app.poll();
    app.key(KeyCode::Char('S'));
    let request = peer.take_request().unwrap();
    assert_eq!(request.command, RtcCommand::SessionStart);
    peer.send(RtcEvent::ConnectionLost {
        generation: request.generation,
        detail: "fixture disconnected".into(),
    });
    app.poll();
    assert!(!app.session_control_available(SessionControl::Refresh));
    assert!(matches!(
        app.rtc.snapshot_ref().request_outcome(&request),
        Some(RtcLastOutcome::Unknown { .. })
    ));
    assert!(peer.take_request().is_none());
}

fn open_scalar_proposal(app: &mut App) {
    app.key(KeyCode::Char('t'));
    assert!(matches!(&app.edit, Some(Edit::TransactionTarget(_))));
    app.key(KeyCode::Enter);
    app.key(KeyCode::Enter);
    assert!(matches!(&app.edit, Some(Edit::Property(_))));
}

fn fill_history_with_rejections(app: &mut App, count: usize) {
    for _ in 0..count {
        let request = app.rtc.request(RtcCommand::Groups).unwrap();
        app.rtc.apply(RtcEvent::Reply {
            generation: request.generation,
            reply: RtcReply {
                accepted: Some(false),
                id: request.id,
                session_id: request.session_id,
                state: None,
                response: Err(pipewireao_gui::rtc::RtcRejection {
                    field: "fixture".into(),
                    message: "fixture rejection".into(),
                }),
            },
        });
    }
}

#[test]
fn full_history_preserves_transaction_preflight() {
    let (mut app, peer) = app();
    app.target = None;
    app.show_page(Page::Transaction);
    app.poll();
    assert_properties(&peer, 2);
    app.poll();
    fill_history_with_rejections(&mut app, 8);
    let history = app.rtc.snapshot().history;
    assert_eq!(history.len(), 8);
    assert!(
        history
            .iter()
            .all(|outcome| matches!(outcome, RtcLastOutcome::Rejected { .. }))
    );

    open_scalar_proposal(&mut app);
    app.key(KeyCode::Char('4'));
    app.key(KeyCode::Enter);
    app.key(KeyCode::Char('a'));
    app.key(KeyCode::Char('u'));
    assert_properties(&peer, 2);
    app.poll();
    assert_eq!(app.rtc.snapshot_ref().history, history);
    assert_eq!(
        peer.take_request().expect("preflight completed").command,
        RtcCommand::PropertiesSet {
            guard: None,
            graph: GRAPH.into(),
            values: [(PROPERTY.into(), RtcScalar::Int(4))].into(),
        }
    );
}

#[test]
fn full_history_preserves_acknowledged_write_readback() {
    let (mut app, peer) = app();
    fill_history_with_rejections(&mut app, 7);
    let write = request_write(&mut app, &peer);
    reply(
        &peer,
        write,
        RtcResult::PropertiesSet {
            graph: GRAPH.into(),
            generations: Default::default(),
            active_adoption_observed: false,
        },
    );
    app.poll();
    let history = app.rtc.snapshot().history;
    assert_eq!(history.len(), 8);
    assert_properties(&peer, 4);
    app.poll();
    assert_eq!(app.rtc.snapshot_ref().history, history);
    assert_eq!(app.status, "filter:count set to 4");
    assert!(peer.take_request().is_none());
}

#[test]
fn transaction_add_requires_the_same_observed_value_as_proposal_editing() {
    let (mut app, peer) = app();
    app.show_page(Page::Transaction);
    app.poll();
    assert_properties(&peer, 2);
    app.poll();
    open_scalar_proposal(&mut app);
    app.key(KeyCode::Char('4'));
    app.key(KeyCode::Enter);
    assert!(app.can_add_transaction_proposal());

    app.submit(RtcCommand::Properties {
        graph: GRAPH.into(),
    })
    .unwrap();
    assert_properties(&peer, 3);
    app.poll();
    assert!(!app.can_add_transaction_proposal());
    assert_eq!(
        app.transaction_proposal_conflict().as_deref(),
        Some("The observed value changed. Select the target again.")
    );
    app.key(KeyCode::Char('a'));
    assert!(!app.transaction_has_drafts());
    assert!(peer.take_request().is_none());

    open_scalar_proposal(&mut app);
    app.key(KeyCode::Char('4'));
    app.key(KeyCode::Enter);
    app.key(KeyCode::Char('a'));
    assert!(app.transaction_has_drafts());
    assert!(peer.take_request().is_none());
}

#[test]
fn transaction_toggles_a_configured_loop_boolean() {
    let (mut app, peer) = app();
    app.binding.as_mut().unwrap().correction_loops = vec![CorrectionLoopBinding {
        id: "loop".into(),
        title: "Correction".into(),
        graph: GRAPH.into(),
        property: BOOLEAN_PROPERTY.into(),
    }];
    app.show_page(Page::Transaction);
    app.poll();
    let request = peer.take_request().unwrap();
    reply(
        &peer,
        request,
        RtcResult::Properties {
            graph: GRAPH.into(),
            values: [(BOOLEAN_PROPERTY.into(), RtcScalar::Bool(false))].into(),
        },
    );
    app.poll();
    app.key(KeyCode::Char('t'));
    app.key(KeyCode::Enter);
    assert_eq!(app.transaction_proposal().unwrap()[1..], ["[ ]", "[ ]"]);
    app.key(KeyCode::Enter);
    assert!(app.edit.is_none());
    assert_eq!(app.transaction_proposal().unwrap()[1..], ["[ ]", "[x]"]);
    app.key(KeyCode::Char('a'));
    let mut terminal = Terminal::new(TestBackend::new(110, 24)).unwrap();
    let frame = terminal
        .draw(|frame| {
            crate::view::draw(frame, &mut app);
        })
        .unwrap();
    let screen: String = frame
        .buffer
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(screen.contains("[x]"));
    app.key(KeyCode::Up);
    app.key(KeyCode::Enter);
    assert!(app.edit.is_none());
    let rows = app.transaction_rows();
    let TransactionRow::Scalar(row) = &rows[0] else {
        panic!("expected a staged scalar");
    };
    assert_eq!(row.proposed_text(), "[ ]");
    assert!(peer.take_request().is_none());
    app.key(KeyCode::Enter);
    app.key(KeyCode::Char('u'));
    let request = peer.take_request().unwrap();
    assert_eq!(
        request.command,
        RtcCommand::Properties {
            graph: GRAPH.into()
        }
    );
    reply(
        &peer,
        request,
        RtcResult::Properties {
            graph: GRAPH.into(),
            values: [(BOOLEAN_PROPERTY.into(), RtcScalar::Bool(false))].into(),
        },
    );
    app.poll();
    let write = peer.take_request().unwrap();
    assert!(matches!(
        write.command,
        RtcCommand::PropertiesSet { values, .. }
            if values.get(BOOLEAN_PROPERTY) == Some(&RtcScalar::Bool(true))
    ));
}

#[test]
fn transaction_edits_proposed_values_in_their_table_cells() {
    use crate::mouse::Button;
    use ratatui::layout::Position;

    let (mut app, peer) = app();
    app.target = None;
    app.show_page(Page::Transaction);
    app.poll();
    assert_properties(&peer, 2);
    app.poll();
    app.key(KeyCode::Char('t'));
    app.key(KeyCode::Enter);

    let mut terminal = Terminal::new(TestBackend::new(110, 24)).unwrap();
    for staged in [false, true] {
        let mut mouse = crate::mouse::MouseTargets::default();
        terminal
            .draw(|frame| mouse = crate::view::draw(frame, &mut app))
            .unwrap();
        let &(cell, _) = mouse
            .buttons
            .iter()
            .find(|(_, button)| matches!(button, Button::EditTransactionRow(0)))
            .unwrap();
        app.key(KeyCode::Enter);
        app.key(KeyCode::Char('4'));
        let frame = terminal
            .draw(|frame| {
                crate::view::draw(frame, &mut app);
            })
            .unwrap();
        assert_eq!(frame.buffer[(cell.x, cell.y)].symbol(), "4");
        let screen: String = frame
            .buffer
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(!screen.contains("Proposed value"));
        assert_eq!(
            terminal.get_cursor_position().unwrap(),
            Position::new(cell.x + 1, cell.y)
        );

        if staged {
            for _ in 0..cell.width {
                app.key(KeyCode::Char('7'));
            }
            let frame = terminal
                .draw(|frame| {
                    crate::view::draw(frame, &mut app);
                })
                .unwrap();
            assert_eq!(frame.buffer[(cell.right() - 2, cell.y)].symbol(), "7");
            assert_eq!(
                terminal.get_cursor_position().unwrap(),
                Position::new(cell.right() - 1, cell.y),
            );
            app.key(KeyCode::Esc);
            assert_eq!(app.transaction_rows().len(), 1);
        } else {
            app.key(KeyCode::Enter);
            assert!(app.transaction_rows().is_empty());
            app.key(KeyCode::Char('a'));
            app.key(KeyCode::Up);
        }
    }
    assert!(peer.take_request().is_none());
}

#[test]
fn transaction_reload_and_graph_navigation_keep_drafts_on_their_original_graph() {
    let (mut app, peer) = app();
    app.target = None;
    app.binding.as_mut().unwrap().graphs.push("other".into());
    app.show_page(Page::Transaction);
    app.poll();
    assert_properties(&peer, 2);
    app.poll();
    click_screen_text(&mut app, "Reload values");
    app.poll();
    assert_properties(&peer, 4);
    app.poll();
    open_scalar_proposal(&mut app);
    assert!(matches!(&app.edit,Some(Edit::Property(input)) if input.text.text()=="4"));
    app.key(KeyCode::Char('6'));
    app.key(KeyCode::Enter);
    app.key(KeyCode::Char('a'));
    app.key(KeyCode::Right);
    assert_eq!(app.transaction_graph(), Some(GRAPH));
    assert!(app.transaction_has_drafts());
    click_screen_text(&mut app, "Discard transaction");
    assert!(!app.transaction_has_drafts());
    app.key(KeyCode::Right);
    app.key(KeyCode::Down);
    assert_eq!(app.transaction_graph(), Some(GRAPH));
    app.key(KeyCode::Esc);
    click_screen_text(&mut app, "Graph ▾");
    click_screen_text(&mut app, "other");
    assert_eq!(app.transaction_graph(), Some("other"));
    app.poll();
    let read = peer.take_request().unwrap();
    assert_eq!(
        read.command,
        RtcCommand::Properties {
            graph: "other".into()
        }
    );
    reply(
        &peer,
        read,
        RtcResult::Properties {
            graph: "other".into(),
            values: Default::default(),
        },
    );
    app.poll();
    app.key(KeyCode::Left);
    app.key(KeyCode::Home);
    app.key(KeyCode::Enter);
    assert_eq!(app.transaction_graph(), Some(GRAPH));
    assert!(!app.transaction_has_drafts());
    assert!(peer.take_request().is_none());
}

#[test]
fn transaction_stages_prefilled_values_then_verifies_the_original_owner() {
    use crate::mouse::Button;
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

    let (mut app, peer) = app();
    app.target = None;
    crate::workspace::apply(
        &mut app,
        pipewireao_gui::workspace_navigation::Action::Reveal(Panel::Transaction),
    );
    assert!(app.page == Page::Transaction);
    app.poll();
    assert_properties(&peer, 2);
    app.poll();
    let mut terminal = Terminal::new(TestBackend::new(110, 24)).unwrap();
    let mut mouse = crate::mouse::MouseTargets::default();
    let click = |area: ratatui::layout::Rect| MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: area.x,
        row: area.y,
        modifiers: KeyModifiers::NONE,
    };
    terminal
        .draw(|frame| mouse = crate::view::draw(frame, &mut app))
        .unwrap();
    let (target, _) = mouse
        .buttons
        .iter()
        .find(|(_, button)| matches!(button, Button::ChooseTransactionTarget))
        .unwrap();
    assert!(mouse.handle(&mut app, click(*target)));
    assert!(matches!(app.edit, Some(Edit::TransactionTarget(0))));
    click_screen_text(&mut app, "Scalar");
    app.key(KeyCode::Enter);
    assert!(matches!(&app.edit, Some(Edit::Property(input)) if input.text.text() == "2"));
    app.key(KeyCode::Enter);
    assert!(!app.transaction_has_drafts());
    assert!(app.transaction_rows().is_empty());
    assert_eq!(app.transaction_proposal().unwrap()[2], "2");
    assert!(peer.take_request().is_none());
    app.key(KeyCode::Char('u'));
    assert!(app.edit.is_none());
    terminal
        .draw(|frame| mouse = crate::view::draw(frame, &mut app))
        .unwrap();
    let (add, _) = mouse
        .buttons
        .iter()
        .find(|(_, button)| matches!(button, Button::AddTransactionProposal))
        .unwrap();
    assert!(mouse.handle(&mut app, click(*add)));
    assert!(app.transaction_has_drafts());
    app.key(KeyCode::Delete);
    assert!(!app.transaction_has_drafts());
    open_scalar_proposal(&mut app);
    app.key(KeyCode::Char('4'));
    app.key(KeyCode::Enter);
    app.key(KeyCode::Char('a'));
    let frame = terminal
        .draw(|frame| {
            crate::view::draw(frame, &mut app);
        })
        .unwrap();
    let screen: String = frame
        .buffer
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    for text in [
        "RTC transaction",
        "Observed",
        "Proposed",
        PROPERTY,
        "[Submit transaction]",
        "Select target",
        "[- Remove]",
        "[+ Add]",
    ] {
        assert!(screen.contains(text), "{text}");
    }
    app.key(KeyCode::Char('u'));
    assert!(matches!(app.edit, Some(Edit::Checking { .. })));
    app.key(KeyCode::Esc);
    assert!(app.transaction_has_drafts());
    assert_properties(&peer, 2);
    app.poll();
    assert!(peer.take_request().is_none());
    app.key(KeyCode::Char('u'));
    assert_properties(&peer, 4);
    app.poll();
    assert!(app.status.contains("changed at the RTC"));
    assert!(peer.take_request().is_none());
    assert!(app.transaction_conflicts());
    app.key(KeyCode::Char('u'));
    assert!(app.edit.is_none());
    expect_screen_text(&mut app, "Observed values changed");
    click_screen_text(&mut app, "Keep proposed values");
    assert!(!app.transaction_conflicts());
    app.key(KeyCode::Up);
    app.key(KeyCode::Enter);
    app.key(KeyCode::Char('6'));
    app.key(KeyCode::Enter);
    assert_eq!(app.transaction_rows().len(), 1);
    terminal
        .draw(|frame| mouse = crate::view::draw(frame, &mut app))
        .unwrap();
    let (submit, _) = mouse
        .buttons
        .iter()
        .find(|(_, button)| matches!(button, Button::SubmitTransaction))
        .unwrap();
    assert!(mouse.handle(&mut app, click(*submit)));
    assert!(matches!(app.edit, Some(Edit::Checking { .. })));
    assert_properties(&peer, 4);
    app.poll();
    let write = peer.take_request().unwrap();
    assert_eq!(
        write.command,
        RtcCommand::PropertiesSet {
            guard: None,
            graph: GRAPH.into(),
            values: [(PROPERTY.into(), RtcScalar::Int(6))].into(),
        }
    );
    reply(
        &peer,
        write,
        RtcResult::PropertiesSet {
            graph: GRAPH.into(),
            generations: Default::default(),
            active_adoption_observed: false,
        },
    );
    app.poll();
    assert_properties(&peer, 6);
    app.poll();
    assert_eq!(app.status, "filter:count set to 6");
    assert!(!app.transaction_has_drafts());
    assert!(peer.take_request().is_none());
}

#[test]
fn transaction_submits_and_reads_back_multiple_scalar_values_together() {
    let (mut app, peer) = app();
    app.target = None;
    app.show_page(Page::Transaction);
    app.poll();
    let answer = |first, second| {
        let request = peer.take_request().unwrap();
        assert_eq!(
            request.command,
            RtcCommand::Properties {
                graph: GRAPH.into()
            }
        );
        reply(
            &peer,
            request,
            RtcResult::Properties {
                graph: GRAPH.into(),
                values: [
                    (PROPERTY.into(), RtcScalar::Int(first)),
                    (SECOND_PROPERTY.into(), RtcScalar::Int(second)),
                ]
                .into(),
            },
        );
    };
    answer(2, 4);
    app.poll();
    for value in ['4', '6'] {
        open_scalar_proposal(&mut app);
        app.key(KeyCode::Char(value));
        app.key(KeyCode::Enter);
        app.key(KeyCode::Char('a'));
    }
    app.key(KeyCode::Up);
    app.key(KeyCode::Char('x'));
    assert_eq!(app.transaction_rows().len(), 1);
    open_scalar_proposal(&mut app);
    app.key(KeyCode::Char('6'));
    app.key(KeyCode::Enter);
    app.key(KeyCode::Char('a'));
    assert_eq!(app.transaction_rows().len(), 2);
    app.key(KeyCode::Char('u'));
    answer(2, 4);
    app.poll();
    let write = peer.take_request().unwrap();
    assert_eq!(
        write.command,
        RtcCommand::PropertiesSet {
            guard: None,
            graph: GRAPH.into(),
            values: [
                (PROPERTY.into(), RtcScalar::Int(4)),
                (SECOND_PROPERTY.into(), RtcScalar::Int(6)),
            ]
            .into(),
        }
    );
    reply(
        &peer,
        write,
        RtcResult::PropertiesSet {
            graph: GRAPH.into(),
            generations: Default::default(),
            active_adoption_observed: false,
        },
    );
    app.poll();
    answer(4, 8);
    app.poll();
    assert_eq!(
        app.status,
        "Observed values differ from the submitted transaction"
    );
    assert!(!app.transaction_has_drafts());
    assert!(peer.take_request().is_none());
}

#[test]
fn scalar_write_is_confirmed_and_retains_queued_readback_on_disconnect() {
    let (mut app, peer) = app();
    let request = request_write(&mut app, &peer);
    reply(
        &peer,
        request,
        RtcResult::PropertiesSet {
            graph: GRAPH.into(),
            generations: Default::default(),
            active_adoption_observed: false,
        },
    );
    app.poll();
    assert!(app.status.contains("Reading back"));
    assert_properties(&peer, 4);
    app.key(KeyCode::Char('d'));
    assert_eq!(app.status, "filter:count set to 4");
    assert!(!app.rtc.snapshot_ref().connected);
    assert!(peer.take_request().is_none());
}

#[test]
fn failed_scalar_writes_distinguish_owner_acceptance_without_replay() {
    for (accepted, label) in [
        (Some(true), "Accepted operation failed"),
        (Some(false), "Rejected by owner"),
        (None, "Not submitted"),
    ] {
        let (mut app, peer) = app();
        let request = request_write(&mut app, &peer);
        peer.send(match accepted {
            Some(accepted) => RtcEvent::Reply {
                generation: request.generation,
                reply: RtcReply {
                    accepted: Some(accepted),
                    id: request.id,
                    session_id: request.session_id,
                    state: None,
                    response: Err(pipewireao_gui::rtc::RtcRejection {
                        field: "properties".into(),
                        message: "fixture error".into(),
                    }),
                },
            },
            None => RtcEvent::NotSent {
                generation: request.generation,
                id: request.id,
                detail: "fixture error".into(),
            },
        });
        app.poll();
        assert!(app.status.contains(label), "{}", app.status);
        assert_eq!(app.status.contains("Read back"), accepted == Some(true));
        assert!(app.status.contains("fixture error"));
        assert!(peer.take_request().is_none());
    }
}

#[test]
fn loss_after_submission_leaves_an_unknown_outcome_without_replay() {
    let (mut app, peer) = app();
    let request = request_write(&mut app, &peer);
    peer.send(RtcEvent::ConnectionLost {
        generation: request.generation,
        detail: "fixture disconnected".into(),
    });
    app.poll();
    assert!(app.status.starts_with("Write outcome unknown"));
    assert!(matches!(
        app.rtc.snapshot_ref().request_outcome(&request),
        Some(RtcLastOutcome::Unknown { .. })
    ));
    assert!(!app.poll());
    assert!(peer.take_request().is_none());
}

#[test]
fn queued_write_ack_is_preserved_when_readback_cannot_start() {
    let (mut app, peer) = app();
    let request = request_write(&mut app, &peer);
    reply(
        &peer,
        request.clone(),
        RtcResult::PropertiesSet {
            graph: GRAPH.into(),
            generations: Default::default(),
            active_adoption_observed: false,
        },
    );
    app.disconnect();
    assert_eq!(app.status, "Write acknowledged. Readback unavailable");
    assert!(matches!(
        app.rtc.snapshot_ref().request_outcome(&request),
        Some(RtcLastOutcome::Accepted { .. })
    ));
    assert!(peer.take_request().is_none());
}

#[test]
fn session_controls_stay_available_during_automatic_observations() {
    use crate::mouse::Button;
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

    let open = RtcCommand::PropertiesSet {
        guard: None,
        graph: GRAPH.into(),
        values: [(BOOLEAN_PROPERTY.into(), RtcScalar::Bool(false))].into(),
    };
    for (key, closed_after_read, expected) in [
        ('T', true, Some(RtcCommand::SessionStop)),
        ('f', true, Some(RtcCommand::Status)),
        ('o', true, Some(open)),
        ('o', false, None),
    ] {
        let (mut app, peer) = app();
        app.target = None;
        app.binding
            .as_mut()
            .unwrap()
            .correction_loops
            .push(CorrectionLoopBinding {
                id: "correction".into(),
                title: "Correction".into(),
                graph: GRAPH.into(),
                property: BOOLEAN_PROPERTY.into(),
            });
        let properties = |closed| RtcResult::Properties {
            graph: GRAPH.into(),
            values: [(BOOLEAN_PROPERTY.into(), RtcScalar::Bool(closed))].into(),
        };
        app.submit(RtcCommand::Properties {
            graph: GRAPH.into(),
        })
        .unwrap();
        app.poll();
        assert!(!app.session_control_available(SessionControl::Stop));
        assert!(!app.session_control_available(SessionControl::Refresh));
        reply(&peer, peer.take_request().unwrap(), properties(true));
        app.poll();

        app.loop_graphs = vec![GRAPH.into()];
        app.poll();
        let observation = peer.take_request().expect("automatic read");
        assert!(background_read(app.rtc.snapshot_ref()));

        let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();
        let mut targets = crate::mouse::MouseTargets::default();
        let frame = terminal
            .draw(|frame| targets = crate::view::draw(frame, &mut app))
            .unwrap();
        let footer: String = frame.buffer.content[120 * 23..]
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(footer.contains("[o] Open"), "{footer}");
        for control in [SessionControl::Stop, SessionControl::Refresh] {
            assert!(
                targets.buttons.iter().any(|(_, button)| {
                    matches!(button, Button::Session(available) if *available == control)
                }),
                "{control:?}"
            );
        }
        if key == 'o' && expected.is_some() {
            let (open, _) = targets
                .buttons
                .iter()
                .find(|(_, button)| matches!(button, Button::Loop(0, LoopIntent::Set(false))))
                .expect("Open is clickable during the read");
            assert!(targets.handle(
                &mut app,
                MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: open.x,
                    row: open.y,
                    modifiers: KeyModifiers::empty(),
                }
            ));
        } else {
            app.key(KeyCode::Char(key));
        }
        app.key(KeyCode::Char('f'));
        app.poll();
        assert!(peer.take_request().is_none());
        assert_eq!(
            app.pending_loop_change(),
            (key == 'o').then_some((GRAPH, BOOLEAN_PROPERTY, false))
        );

        reply(&peer, observation, properties(closed_after_read));
        app.poll();
        assert_eq!(peer.take_request().map(|request| request.command), expected);
        if expected.is_none() {
            assert_eq!(
                app.status,
                "Session controls changed. Select the action again."
            );
        }
        assert!(app.pending_session_action.is_none());
        app.poll();
        assert!(peer.take_request().is_none());
    }
}

#[test]
fn correction_loop_close_is_disabled_until_recovery_evidence_arrives() {
    let (mut app, peer) = app();
    app.binding
        .as_mut()
        .unwrap()
        .correction_loops
        .push(CorrectionLoopBinding {
            id: "correction".into(),
            title: "Correction".into(),
            graph: GRAPH.into(),
            property: BOOLEAN_PROPERTY.into(),
        });
    let read = app
        .submit(RtcCommand::Properties {
            graph: GRAPH.into(),
        })
        .unwrap();
    assert_eq!(read, peer.take_request().unwrap());
    reply(
        &peer,
        read,
        RtcResult::Properties {
            graph: GRAPH.into(),
            values: [
                (BOOLEAN_PROPERTY.into(), RtcScalar::Bool(false)),
                ("pipewireao-recovery:version".into(), RtcScalar::Int(1)),
            ]
            .into(),
        },
    );
    app.poll();
    assert_eq!(app.loop_closed(0), Some(false));
    let close = app.loop_actions(0).next().unwrap();
    assert_eq!(close.label, "Close");
    assert!(close.intent.is_err());

    let mut terminal = Terminal::new(TestBackend::new(110, 26)).unwrap();
    let mut mouse = crate::mouse::MouseTargets::default();
    terminal
        .draw(|frame| mouse = crate::view::draw(frame, &mut app))
        .unwrap();
    assert!(
        !mouse
            .buttons
            .iter()
            .any(|(_, button)| matches!(button, crate::mouse::Button::Loop(..)))
    );
    app.key(KeyCode::Char('l'));
    assert!(peer.take_request().is_none());
}

fn recovery_app() -> (App, TestRtcPeer) {
    let (mut app, peer) = app();
    app.target = None;
    app.binding
        .as_mut()
        .unwrap()
        .correction_loops
        .push(CorrectionLoopBinding {
            id: "correction".into(),
            title: "Correction".into(),
            graph: GRAPH.into(),
            property: "controller:closed".into(),
        });
    (app, peer)
}

fn observe_held_reference(app: &mut App, peer: &TestRtcPeer, owner: i64, sequence: i64) {
    observe_reference(app, peer, owner, sequence, false);
}
fn observe_reference(app: &mut App, peer: &TestRtcPeer, owner: i64, sequence: i64, released: bool) {
    let request = peer.take_request().expect("a recovery properties read");
    assert_eq!(
        request.command,
        RtcCommand::Properties {
            graph: GRAPH.into()
        }
    );
    let values = [
        ("pipewireao.correction-control.version", RtcScalar::Int(1)),
        (
            "pipewireao.correction-control.owner-instance",
            RtcScalar::Long(owner),
        ),
        (
            "pipewireao.correction-control.controller:closed.state",
            RtcScalar::String("Open".into()),
        ),
        (
            "pipewireao.correction-control.controller:closed.fault",
            RtcScalar::String(String::new()),
        ),
        (
            "pipewireao.correction-control.controller:closed.requested",
            RtcScalar::Bool(false),
        ),
        (
            "pipewireao.run-control.actual-state",
            RtcScalar::String("running".into()),
        ),
        ("controller:closed", RtcScalar::Bool(false)),
        ("controller:requested-generation", RtcScalar::Long(4)),
        ("controller:active-generation", RtcScalar::Long(4)),
        ("pipewireao-recovery:version", RtcScalar::Int(1)),
        (
            "pipewireao-recovery:controller",
            RtcScalar::String("controller".into()),
        ),
        (
            "pipewireao-recovery:state",
            RtcScalar::String("applied".into()),
        ),
        ("pipewireao-recovery:request-token", RtcScalar::Long(8)),
        ("pipewireao-recovery:release-token", RtcScalar::Long(0)),
        (
            "pipewireao-recovery:requested-generation",
            RtcScalar::Long(9),
        ),
        ("pipewireao-recovery:active-generation", RtcScalar::Long(9)),
        (
            "pipewireao-recovery:recovery-generation",
            RtcScalar::Long(3),
        ),
        (
            "pipewireao-recovery:closure-inhibited",
            RtcScalar::Bool(true),
        ),
        ("pipewireao-recovery:close-guarded", RtcScalar::Bool(false)),
        (
            "pipewireao-recovery:reference-reached",
            RtcScalar::Bool(true),
        ),
        (
            "pipewireao-recovery:observation-sequence",
            RtcScalar::Long(sequence),
        ),
        (
            "pipewireao-recovery:observation-monotonic-nanoseconds",
            RtcScalar::Long(recovery_clock_ns().unwrap().try_into().unwrap()),
        ),
        (
            "pipewireao-recovery:reference-timeout-ms",
            RtcScalar::Int(60_000),
        ),
    ];
    let mut values: std::collections::BTreeMap<String, _> = values
        .into_iter()
        .map(|(key, value)| (key.into(), value))
        .collect();
    if released {
        for (key, value) in [
            ("state", RtcScalar::String("released".into())),
            ("release-token", RtcScalar::Long(3)),
            ("requested-generation", RtcScalar::Long(10)),
            ("active-generation", RtcScalar::Long(10)),
            ("closure-inhibited", RtcScalar::Bool(false)),
            ("close-guarded", RtcScalar::Bool(true)),
        ] {
            values.insert(format!("pipewireao-recovery:{key}"), value);
        }
    }
    reply(
        peer,
        request,
        RtcResult::Properties {
            graph: GRAPH.into(),
            values,
        },
    );
    app.poll();
}

#[test]
fn correction_loop_reconcile_key_cannot_release_the_qualified_hold() {
    use crossterm::event::KeyModifiers;

    let (mut app, peer) = recovery_app();
    let read = RtcCommand::Properties {
        graph: GRAPH.into(),
    };
    let release_offered = |app: &App| {
        app.loop_actions(0)
            .any(|action| matches!(action.intent, Ok(LoopIntent::Release { .. })))
    };
    app.submit(read.clone()).unwrap();
    observe_held_reference(&mut app, &peer, 501, 42);
    assert!(
        app.loop_actions(0)
            .any(|action| matches!(action.intent, Ok(LoopIntent::Reconcile { .. })))
    );
    assert!(!release_offered(&app));

    let key = |code, kind| KeyEvent::new_with_kind(code, KeyModifiers::NONE, kind);
    let press = |code| key(code, KeyEventKind::Press);
    let release = KeyCode::Char('u');
    let control_u = KeyEvent::new(release, KeyModifiers::CONTROL);
    app.key_event(press(KeyCode::Char('v')));
    observe_held_reference(&mut app, &peer, 501, 42);
    app.submit(read.clone()).unwrap();
    observe_held_reference(&mut app, &peer, 501, 43);
    assert!(!release_offered(&app));
    app.key_event(press(release));
    app.submit(read.clone()).unwrap();
    observe_held_reference(&mut app, &peer, 501, 44);
    assert!(release_offered(&app));

    app.key_event(key(KeyCode::Char('v'), KeyEventKind::Repeat));
    assert!(
        peer.take_request().is_none(),
        "held Reconcile key released the hold"
    );
    app.key_event(press(KeyCode::Enter));
    app.key_event(control_u);
    app.key_event(press(KeyCode::Enter));
    assert!(
        peer.take_request().is_none(),
        "Ctrl+U must not select release"
    );
    app.key_event(key(release, KeyEventKind::Repeat));
    app.key_event(key(release, KeyEventKind::Release));
    app.key_event(press(KeyCode::Enter));
    assert!(
        peer.take_request().is_none(),
        "release requires a new press"
    );
    // Legacy terminals send repeated Press events while a key is held.
    for _ in 0..3 {
        app.key_event(press(release));
    }
    assert!(app.confirming_release());
    let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();
    let frame = terminal
        .draw(|frame| {
            crate::view::draw(frame, &mut app);
        })
        .unwrap();
    let footer: String = frame.buffer.content[120 * 23..]
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(footer.contains("[Enter] Release hold"));
    assert!(footer.contains("[Esc] Cancel"));
    assert!(
        peer.take_request().is_none(),
        "u selects release without sending it"
    );
    app.key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL));
    app.key_event(key(KeyCode::Enter, KeyEventKind::Repeat));
    assert!(
        peer.take_request().is_none(),
        "confirmation is a plain Enter press"
    );
    app.key_event(press(KeyCode::Esc));
    assert!(!app.confirming_release());
    app.key_event(press(KeyCode::Enter));
    assert!(peer.take_request().is_none(), "Esc cancels release");
    for (key, modifiers) in [
        (KeyCode::Esc, KeyModifiers::CONTROL),
        (KeyCode::Left, KeyModifiers::ALT),
        (KeyCode::F(1), KeyModifiers::NONE),
    ] {
        app.key_event(press(release));
        app.key_event(KeyEvent::new(key, modifiers));
        assert!(!app.confirming_release());
        app.key_event(press(KeyCode::Enter));
        assert!(peer.take_request().is_none(), "{key:?} cancels release");
    }
    app.key_event(press(KeyCode::Esc));
    app.key_event(press(release));
    app.key_event(press(KeyCode::Char('a')));
    app.key_event(press(KeyCode::Char('c')));
    app.key_event(press(KeyCode::Enter));
    assert!(peer.take_request().is_none(), "navigation cancels release");
    app.key_event(press(release));
    app.key_event(press(KeyCode::Enter));
    assert_eq!(
        peer.take_request().expect("deliberate release").command,
        RtcCommand::PropertiesSet {
            guard: None,
            graph: GRAPH.into(),
            values: [(
                "pipewireao-recovery:release-token".into(),
                RtcScalar::Long(3)
            )]
            .into(),
        },
    );
}

fn qualified_recovery() -> (App, TestRtcPeer) {
    let (mut app, peer) = recovery_app();
    let read = RtcCommand::Properties {
        graph: GRAPH.into(),
    };
    app.submit(read.clone()).unwrap();
    observe_held_reference(&mut app, &peer, 501, 42);
    app.key_event(KeyCode::Char('v').into());
    observe_held_reference(&mut app, &peer, 501, 42);
    for sequence in [43, 44] {
        app.submit(read.clone()).unwrap();
        observe_held_reference(&mut app, &peer, 501, sequence);
    }
    (app, peer)
}

#[test]
fn keyboard_close_keeps_the_release_proof_and_never_repeats() {
    let (mut app, peer) = qualified_recovery();
    app.key_event(KeyCode::Char('u').into());
    app.key_event(KeyCode::Enter.into());
    let release = peer.take_request().unwrap();
    reply(
        &peer,
        release,
        RtcResult::PropertiesSet {
            graph: GRAPH.into(),
            generations: [(
                "pipewireao-recovery".into(),
                Some(pipewireao_gui::rtc::RtcGeneration {
                    requested: 10,
                    active: Some(9),
                }),
            )]
            .into(),
            active_adoption_observed: false,
        },
    );
    app.poll();
    observe_reference(&mut app, &peer, 501, 45, true);
    assert!(peer.take_request().is_none());
    app.key_event(KeyCode::Char('l').into());
    let close = peer.take_request().expect("explicit guarded Close");
    let RtcCommand::PropertiesSet {
        guard: Some(proof),
        values,
        ..
    } = close.command
    else {
        panic!("missing proof")
    };
    assert_eq!(
        *proof,
        pipewireao_gui::rtc::RecoveryClose {
            owner_instance: 501,
            request_token: 8,
            recovery_generation: 3,
            release_generation: 10,
            controllers: vec![("controller".into(), 4)],
        }
    );
    assert_eq!(
        values,
        [("controller:closed".into(), RtcScalar::Bool(true))].into()
    );
    app.key_event(KeyCode::Char('l').into());
    assert!(peer.take_request().is_none());
}

#[test]
fn keyboard_release_confirmation_is_cleared_by_changed_owner_or_attachment() {
    for reconnect in [false, true] {
        let (mut app, peer) = qualified_recovery();
        app.key_event(KeyCode::Char('u').into());
        assert!(app.confirming_release());
        assert!(peer.take_request().is_none());
        if reconnect {
            let generation = app.rtc.snapshot_ref().generation;
            let mut selection = app.selected.clone().unwrap();
            let private = tempfile::tempdir().unwrap();
            selection.record.remote = private.path().join("fixture-remote").display().to_string();
            peer.send(RtcEvent::ConnectionLost {
                generation,
                detail: "fixture lost control".into(),
            });
            app.poll();
            assert!(!app.confirming_release());
            let (mut candidate, replacement) = RtcAdapter::test_peer(generation + 1);
            candidate.queue_test_selection(selection);
            app.session.stage_selection(candidate);
            app.poll();
            assert_eq!(
                replacement.take_request().unwrap().command,
                RtcCommand::Status
            );
            app.entries.clear();
            app.key_event(KeyCode::Enter.into());
            assert!(replacement.take_request().is_none());
        } else {
            app.submit(RtcCommand::Properties {
                graph: GRAPH.into(),
            })
            .unwrap();
            observe_held_reference(&mut app, &peer, 502, 45);
            assert!(!app.confirming_release());
            app.key_event(KeyCode::Enter.into());
            assert!(peer.take_request().is_none());
        }
    }
}

#[test]
fn clicking_release_hold_submits_the_offered_action_directly() {
    use crate::mouse::Button;
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

    let (mut app, peer) = qualified_recovery();
    let mut terminal = Terminal::new(TestBackend::new(120, 26)).unwrap();
    let mut targets = crate::mouse::MouseTargets::default();
    terminal
        .draw(|frame| targets = crate::view::draw(frame, &mut app))
        .unwrap();
    let (area, _) = targets
        .buttons
        .iter()
        .find(|(_, button)| matches!(button, Button::Loop(0, LoopIntent::Release { .. })))
        .expect("Release hold on the qualified loop row");
    assert!(targets.handle(
        &mut app,
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: area.x,
            row: area.y,
            modifiers: KeyModifiers::NONE,
        }
    ));
    assert!(matches!(
        peer.take_request().unwrap().command,
        RtcCommand::PropertiesSet { values, .. }
            if values.get("pipewireao-recovery:release-token") == Some(&RtcScalar::Long(3))
    ));
}

#[test]
fn correction_loop_actions_follow_owner_readback_and_never_replay() {
    use crate::mouse::Button;
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

    const CLOSED: &str = "controller:closed";
    let (mut app, peer) = app();
    app.target = None;
    app.binding
        .as_mut()
        .unwrap()
        .correction_loops
        .push(CorrectionLoopBinding {
            id: "correction".into(),
            title: "Correction".into(),
            graph: GRAPH.into(),
            property: CLOSED.into(),
        });
    let property_reply = |request, closed| {
        reply(
            &peer,
            request,
            RtcResult::Properties {
                graph: GRAPH.into(),
                values: [(CLOSED.into(), RtcScalar::Bool(closed))].into(),
            },
        );
    };
    app.poll();
    app.key(KeyCode::Char('l'));
    assert!(peer.take_request().is_none());
    let read = app
        .submit(RtcCommand::Properties {
            graph: GRAPH.into(),
        })
        .unwrap();
    assert_eq!(read, peer.take_request().unwrap());
    property_reply(read, false);
    app.poll();
    assert_eq!(app.loop_closed(0), Some(false));

    let mut terminal = Terminal::new(TestBackend::new(100, 28)).unwrap();
    let mut targets = crate::mouse::MouseTargets::default();
    terminal
        .draw(|frame| targets = crate::view::draw(frame, &mut app))
        .unwrap();
    let (close, _) = targets
        .buttons
        .iter()
        .find(|(_, button)| matches!(button, Button::Loop(0, LoopIntent::Set(true))))
        .expect("Close was shown for the observed open loop");
    assert_eq!(
        close.right(),
        98,
        "align the action with the inside of the right border"
    );
    let loop_y = close.y;
    let draw_loop_row = |terminal: &mut Terminal<TestBackend>, app: &mut App| {
        let mut mouse = crate::mouse::MouseTargets::default();
        let frame = terminal
            .draw(|frame| mouse = crate::view::draw(frame, app))
            .unwrap();
        let text: String = (0..frame.area.width)
            .map(|x| frame.buffer[(x, loop_y)].symbol())
            .collect();
        (text, mouse)
    };
    // A click on a visible Session tile should focus it and submit exactly
    // once, even if keyboard focus was on a different panel.
    crate::workspace::apply(
        &mut app,
        pipewireao_gui::workspace_navigation::Action::SetVisibility(Panel::Session, true),
    );
    app.show_page(Page::EventLog);
    let mut grid = Terminal::new(TestBackend::new(200, 36)).unwrap();
    grid.draw(|frame| targets = crate::view::draw(frame, &mut app))
        .unwrap();
    let close = targets
        .buttons
        .iter()
        .find(|(_, button)| matches!(button, Button::Loop(0, LoopIntent::Set(true))))
        .expect("Close should work on a visible, unfocused Session tile")
        .0;
    assert!(targets.handle(
        &mut app,
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: close.x,
            row: close.y,
            modifiers: KeyModifiers::empty(),
        }
    ));
    assert!(app.page == Page::Sessions);
    app.workspace.forget_panel(Panel::Session);
    app.workspace.clear_retained_tiles();
    let request = peer.take_request().unwrap();
    assert_eq!(
        request.command,
        RtcCommand::PropertiesSet {
            guard: None,
            graph: GRAPH.into(),
            values: [(CLOSED.into(), RtcScalar::Bool(true))].into(),
        }
    );
    assert_eq!(app.loop_closed(0), Some(false));
    let (row, mouse) = draw_loop_row(&mut terminal, &mut app);
    assert!(
        row.contains("Closing…") && row.ends_with("[Close]││"),
        "{row}"
    );
    assert!(!row.contains("Requires") && app.status.is_empty());
    assert!(
        !mouse
            .buttons
            .iter()
            .any(|(_, action)| matches!(action, Button::Loop(..)))
    );
    app.key(KeyCode::Char('l'));
    assert!(peer.take_request().is_none());
    reply(
        &peer,
        request,
        RtcResult::PropertiesSet {
            graph: GRAPH.into(),
            generations: Default::default(),
            active_adoption_observed: false,
        },
    );
    app.poll();
    assert_eq!(app.loop_closed(0), None);
    let (row, _) = draw_loop_row(&mut terminal, &mut app);
    assert!(
        row.contains("Closing…") && row.ends_with("[Close]││"),
        "{row}"
    );
    assert!(!row.contains("Requires") && app.status.is_empty());
    let read = peer.take_request().unwrap();
    assert_eq!(
        read.command,
        RtcCommand::Properties {
            graph: GRAPH.into()
        }
    );
    property_reply(read, true);
    app.poll();
    assert_eq!(app.loop_closed(0), Some(true));
    assert!(app.status.is_empty(), "{}", app.status);
    for width in [48, 100] {
        let mut resized = Terminal::new(TestBackend::new(width, 28)).unwrap();
        let mut mouse = crate::mouse::MouseTargets::default();
        let buffer = resized
            .draw(|frame| mouse = crate::view::draw(frame, &mut app))
            .unwrap()
            .buffer;
        let (open, _) = mouse
            .buttons
            .iter()
            .find(|(_, action)| matches!(action, Button::Loop(0, LoopIntent::Set(false))))
            .expect("Open was shown for the observed closed loop");
        assert_eq!(open.right(), width - 2);
        let row = |y| {
            (0..width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        };
        assert!(row(open.y - u16::from(width == 48)).contains("Correction · Closed"));
        assert!(row(open.y).ends_with("[Open]││"));
    }

    app.key(KeyCode::Char('o'));
    let (row, _) = draw_loop_row(&mut terminal, &mut app);
    assert!(
        row.contains("Opening…") && row.ends_with("[Open]││"),
        "{row}"
    );
    let request = peer.take_request().unwrap();
    assert_eq!(
        request.command,
        RtcCommand::PropertiesSet {
            guard: None,
            graph: GRAPH.into(),
            values: [(CLOSED.into(), RtcScalar::Bool(false))].into(),
        }
    );
    reply(
        &peer,
        request,
        RtcResult::PropertiesSet {
            graph: GRAPH.into(),
            generations: Default::default(),
            active_adoption_observed: false,
        },
    );
    app.poll();
    property_reply(peer.take_request().unwrap(), true);
    app.poll();
    assert_eq!(app.loop_closed(0), Some(true));
    assert_eq!(app.status, "Correction loop is still closed");
    assert!(peer.take_request().is_none());

    app.key(KeyCode::Char('o'));
    let request = peer.take_request().unwrap();
    peer.send(RtcEvent::ConnectionLost {
        generation: request.generation,
        detail: "fixture disconnected".into(),
    });
    app.poll();
    assert_eq!(app.loop_closed(0), None);
    assert!(app.status.starts_with("Write outcome unknown"));
    app.key(KeyCode::Char('o'));
    assert!(peer.take_request().is_none());
}

#[test]
fn changed_value_or_metadata_cancels_confirmation() {
    let (mut app, peer) = app();
    stage(&mut app, &peer);
    app.key(KeyCode::Char('y'));
    assert_properties(&peer, 6);
    app.poll();
    assert!(app.status.contains("changed"), "{}", app.status);
    assert!(peer.take_request().is_none());

    stage(&mut app, &peer);
    update_graph(&mut app, 2);
    app.key(KeyCode::Char('y'));
    assert!(app.edit.is_none());
    assert!(peer.take_request().is_none());
}

#[test]
fn disabled_edit_invalid_value_and_cancel_never_submit() {
    let (mut app, peer) = app();
    app.key(KeyCode::Char('e'));
    app.key(KeyCode::Char('3'));
    app.key(KeyCode::Enter);
    assert!(matches!(app.edit, Some(Edit::Input(_))));
    app.key(KeyCode::Backspace);
    app.key(KeyCode::Char('4'));
    app.key(KeyCode::Enter);
    app.key(KeyCode::Char('n'));
    assert!(app.edit.is_none());

    stage(&mut app, &peer);
    app.key(KeyCode::Char('y'));
    assert_properties(&peer, 2);
    app.key(KeyCode::Esc);
    app.poll();
    assert!(peer.take_request().is_none());
    app.disconnect();
    app.key(KeyCode::Char('e'));
    assert!(app.edit.is_none());
}

#[test]
fn terminal_opens_graph_and_event_log_separately_from_the_rtc_session() {
    let (mut app, peer) = app();
    app.log.error("GUI", "fixture message");
    let mut terminal = Terminal::new(TestBackend::new(113, 28)).unwrap();
    let mut render = |app: &mut App| {
        let frame = terminal
            .draw(|frame| {
                crate::view::draw(frame, app);
            })
            .unwrap();
        frame
            .buffer
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>()
    };
    let session = render(&mut app);
    assert!(session.contains("[Connection…]") && session.contains("Owned links"));
    assert!(!session.contains("[Attach]"));
    app.key(KeyCode::F(4));
    let connection = render(&mut app);
    assert!(
        connection.contains("RTC sessions")
            && connection.contains("[Attach]")
            && connection.contains("[Disconnect]")
    );
    app.key(KeyCode::Esc);
    assert_eq!(render(&mut app), session);
    assert!(!session.contains("Ports"));
    assert!(!session.contains("fixture message"));
    for shortcut in ["[Sessions]", "[Graph]", "[Mirrors]"] {
        assert!(!session.contains(shortcut), "{shortcut}");
    }
    app.key(KeyCode::Char('g'));
    app.key(KeyCode::Down);
    assert!(app.page == Page::Graph);
    assert_eq!(app.node_row, 0);
    let screen = render(&mut app);
    assert!(screen.contains("Ports"));
    assert!(!screen.contains("fixture message"));
    assert!(!screen.contains("[Attach]") && !screen.contains("[Disconnect]"));
    for text in ["RTC fixture", "Running", GRAPH, PROPERTY] {
        assert!(screen.contains(text), "{text}");
    }
    crate::workspace::apply(
        &mut app,
        pipewireao_gui::workspace_navigation::Action::Reveal(Panel::EventLog),
    );
    let log = render(&mut app);
    assert!(log.contains("Time (UTC)") && log.contains("fixture message"));
    assert!(!log.contains("Ports") && !log.contains("RTC sessions"));
    app.key(KeyCode::Char('c'));
    stage(&mut app, &peer);
    assert!(render(&mut app).contains("[y] Submit"));
    app.key(KeyCode::Char('y'));
    assert!(render(&mut app).contains("Checking the current value"));
}

#[test]
fn terminal_settings_require_an_explicit_offset_write_and_owner_readback() {
    use crate::mirrors::tests::{publish, shape_fixture};
    use pipewireao_gui::schemas::PDM_ENGINEERING_OFFSET_V1;

    let (mut app, peer) = app();
    let (mirrors, model, source) = shape_fixture();
    app.mirrors = mirrors;
    app.graph = model;
    app.target = None;
    app.show_page(Page::Mirrors);
    app.mirrors.select_panel(app.mirrors.panel_count() - 1);

    for intent in app
        .mirrors
        .observe(app.graph.snapshot(), vec![app.mirrors.selected()])
    {
        for request in app.graph.reduce_intent(intent) {
            app.graph.adapter_submission_succeeded(&request);
        }
    }
    let publish_offset = |app: &mut App, revision, values| {
        publish(
            &mut app.graph,
            source,
            PDM_ENGINEERING_OFFSET_V1,
            revision,
            values,
        );
        app.mirrors.views[0].update_sources(app.graph.snapshot());
        app.poll();
    };
    publish_offset(&mut app, 1, [0.0; 3]);

    let mut terminal = Terminal::new(TestBackend::new(142, 40)).unwrap();
    let mut render = |app: &mut App| {
        terminal
            .draw(|frame| {
                crate::view::draw(frame, app);
            })
            .unwrap()
            .buffer
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>()
    };
    let screen = render(&mut app);
    assert!(screen.contains("Test mirror · Shape control"));
    assert!(screen.contains("Settings · Test mirror"));
    assert!(screen.contains("Shape contributions"));
    app.key(KeyCode::Char('s'));
    app.key(KeyCode::Char('/'));
    for character in "piston".chars() {
        app.key(KeyCode::Char(character));
    }
    app.key(KeyCode::Enter);
    app.key(KeyCode::Enter);
    assert!(render(&mut app).contains("Piston (µm OPD)  0"));
    app.key(KeyCode::Enter);
    app.poll();
    assert!(peer.take_request().is_none());
    assert!(!render(&mut app).contains("Enter a finite number"));
    app.key(KeyCode::Enter);
    for character in "0.25".chars() {
        app.key(KeyCode::Char(character));
    }
    assert!(render(&mut app).contains("[Enter] Apply"));
    assert!(peer.take_request().is_none());
    app.key(KeyCode::Enter);
    app.poll();
    let request = peer
        .take_request()
        .expect("explicit terminal offset request");
    assert!(
        matches!(&request.command, RtcCommand::Parameter { graph, parameter, dimensions, schema, .. }
        if graph == GRAPH && parameter == "offset" && dimensions == &[3] && schema == PDM_ENGINEERING_OFFSET_V1)
    );
    assert!(render(&mut app).contains("Waiting for offset readback"));

    reply(
        &peer,
        request,
        RtcResult::Parameter {
            graph: GRAPH.into(),
            parameter: "offset".into(),
            generation: None,
            active_adoption_observed: false,
        },
    );
    app.poll();
    assert!(render(&mut app).contains("Waiting for offset readback"));
    publish_offset(&mut app, 2, [0.25; 3]);
    assert!(render(&mut app).contains("Offset confirmed"));
    assert!(peer.take_request().is_none());
    app.show_page(Page::Sessions);
    assert!(app.mirrors.settings.is_none());
}

#[test]
fn mouse_and_keyboard_share_settings_across_panel_types() {
    use crate::{
        measurements::tests::measurements, mirrors::tests::shape_fixture, mouse::Button,
        wfs::tests::views,
    };
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    use ratatui::layout::Rect;

    let (mut app, peer) = app();
    let (mirrors, _, _) = shape_fixture();
    app.mirrors = mirrors;
    app.measurements = measurements();
    app.wfs.configure(Some(&views()));
    let mut terminal = Terminal::new(TestBackend::new(150, 38)).unwrap();

    let mut render = |app: &mut App| {
        let mut targets = crate::mouse::MouseTargets::default();
        let frame = terminal
            .draw(|frame| targets = crate::view::draw(frame, app))
            .unwrap();
        let rows = frame
            .buffer
            .content
            .chunks(150)
            .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
            .collect::<Vec<_>>();
        (targets, rows)
    };
    let event = |kind, column, row| MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::empty(),
    };
    let click = |column, row| event(MouseEventKind::Down(MouseButton::Left), column, row);
    let settings_button = |targets: &crate::mouse::MouseTargets| -> Rect {
        targets
            .buttons
            .iter()
            .find(|(_, button)| matches!(button, Button::Settings))
            .unwrap()
            .0
    };

    for (page, label, result) in [
        (Page::Mirrors, "Map scale", "1×"),
        (Page::Measurements, "Time window (s)", "[Enter] Apply"),
        (Page::Wfs, "View", "Table"),
        (Page::Sessions, "Visibility", "Expert"),
    ] {
        app.show_page(page);
        if app.settings_open() {
            app.key(KeyCode::Char('s'));
        }
        let (targets, _) = render(&mut app);
        let button = settings_button(&targets);
        assert!(targets.handle(&mut app, click(button.x, button.y)));
        assert!(app.settings_open());
        if page == Page::Sessions {
            app.poll();
            assert_properties(&peer, 2);
            app.poll();
        }

        app.key(KeyCode::Char('/'));
        let (targets, rows) = render(&mut app);
        assert!(rows.iter().any(|row| row.contains("Search settings")));
        assert!(!targets.handle(&mut app, click(button.x, button.y)));
        for character in label.chars() {
            app.key(KeyCode::Char(character));
        }
        app.key(KeyCode::F(1));
        let (_, help) = render(&mut app);
        assert!(help.iter().any(|row| row.contains("[Enter]  Filter")));
        assert!(help.iter().any(|row| row.contains("Erase text")));
        app.key(KeyCode::Char('x'));
        app.key(KeyCode::Esc);
        let (_, search) = render(&mut app);
        assert!(
            search
                .iter()
                .any(|row| row.contains(&format!("Search settings  {label}")))
        );
        app.key(KeyCode::Enter);

        let (targets, rows) = render(&mut app);
        let row = rows
            .iter()
            .enumerate()
            .skip(usize::from(targets.settings.y))
            .find(|(_, row)| row.contains(label))
            .unwrap()
            .0 as u16;
        let x = targets.settings.x + 2;
        assert!(targets.handle(&mut app, event(MouseEventKind::ScrollUp, x, row)));
        let (targets, _) = render(&mut app);
        assert!(targets.handle(&mut app, click(x, row)));
        if app.settings_input() == Some(crate::settings::InputMode::Choices) {
            app.key(KeyCode::Down);
        }
        app.key(KeyCode::Enter);

        let (targets, rows) = render(&mut app);
        assert!(rows.iter().any(|row| row.contains(result)), "{label}");
        if app.editing_settings() {
            app.key(KeyCode::Esc);
        }
        let button = settings_button(&targets);
        assert!(targets.handle(&mut app, click(button.x, button.y)));
        assert!(!app.settings_open());
    }
    assert!(peer.take_request().is_none());
}

#[test]
fn template_picker_click_changes_the_preview_before_applying_the_layout() {
    let mut app = App::new(None, None);
    crate::arrange::begin(&mut app);
    app.key(KeyCode::Char('t'));
    click_screen_text(&mut app, "Three columns");
    expect_screen_text(&mut app, "Template ▾  Three columns");
    assert!(app.workspace.arrangement.current.is_none());
    app.key(KeyCode::Enter);
    assert_eq!(
        app.workspace.arrangement.current.unwrap().template,
        pipewireao_gui::workspace::arrange::Template::ThreeColumns
    );
}

#[test]
fn clicking_a_source_applies_it_and_clicking_outside_only_cancels() {
    use crate::measurements::tests::measurements;
    use crate::mirrors::tests::model_with_sources;
    let mut app = App::new(None, None);
    app.measurements = measurements();
    app.graph = model_with_sources([("rms", "measurements"), ("slopes", "raw")]).0;
    app.show_page(Page::Measurements);
    app.key(KeyCode::Char('s'));
    click_screen_text(&mut app, "Ndarray source");
    expect_screen_text(&mut app, "✓ rms (configured)");
    click_screen_text(&mut app, "[Settings]");
    assert!(app.settings_focused());
    assert!(!app.editing_settings());
    click_screen_text(&mut app, "Ndarray source");
    click_screen_text(&mut app, "slopes · raw");
    assert!(!app.editing_settings());
    click_screen_text(&mut app, "Ndarray source");
    expect_screen_text(&mut app, "✓ slopes · raw");
}

fn render_screen(app: &mut App) -> (Vec<String>, crate::mouse::MouseTargets) {
    let mut terminal = Terminal::new(TestBackend::new(148, 32)).unwrap();
    let mut mouse = crate::mouse::MouseTargets::default();
    let frame = terminal
        .draw(|frame| mouse = crate::view::draw(frame, app))
        .unwrap();
    let lines = frame
        .buffer
        .content
        .chunks(148)
        .map(|row| row.iter().map(|cell| cell.symbol()).collect())
        .collect();
    (lines, mouse)
}

fn click_screen_text(app: &mut App, label: &str) {
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    let (lines, mouse) = render_screen(app);
    let (row, column) = lines
        .iter()
        .enumerate()
        .find_map(|(row, text)| text.find(label).map(|i| (row, text[..i].chars().count())))
        .unwrap_or_else(|| panic!("Missing {label} in {lines:#?}"));
    assert!(
        mouse.handle(
            app,
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: column as u16,
                row: row as u16,
                modifiers: KeyModifiers::NONE,
            }
        ),
        "inactive {label}"
    );
}

fn expect_screen_text(app: &mut App, label: &str) {
    let (lines, _) = render_screen(app);
    assert!(
        lines.iter().any(|line| line.contains(label)),
        "Missing {label} in {lines:#?}"
    );
}

#[test]
fn imported_calibration_follows_the_scalar_receipt() {
    catalog_transaction(CatalogScenario::ImportAfterScalar);
}

#[test]
fn lost_artifact_receipt_stops_mixed_transaction_without_replay() {
    catalog_transaction(CatalogScenario::DisconnectAfterScalar);
}

#[test]
fn catalog_artifact_submits_without_a_scalar() {
    catalog_transaction(CatalogScenario::ArtifactOnly);
}

#[test]
fn rejected_scalar_does_not_send_the_staged_artifact() {
    catalog_transaction(CatalogScenario::RejectScalar);
}

#[test]
fn changing_the_binding_closes_the_artifact_picker_without_dispatch() {
    catalog_transaction(CatalogScenario::BindingChange);
}

#[test]
fn replacing_and_removing_staged_rows_never_dispatches_an_update() {
    catalog_transaction(CatalogScenario::EditAndRemove);
}

#[test]
fn acknowledged_scalar_cannot_authorize_an_artifact_after_its_declaration_changes() {
    catalog_transaction(CatalogScenario::UndeclaredAfterScalar);
}

enum CatalogScenario {
    UndeclaredAfterScalar,
    BindingChange,
    EditAndRemove,
    RejectScalar,
    ImportAfterScalar,
    DisconnectAfterScalar,
    ArtifactOnly,
}

fn catalog_transaction(scenario: CatalogScenario) {
    use pipewireao_gui::artifact::{ArrayLayout, ParameterBinding};
    use serde_json::{Value, json};
    use std::{
        fs,
        io::{BufRead, BufReader, Write},
        os::unix::{fs::PermissionsExt, net::UnixListener},
        thread,
        time::Duration,
    };

    // Each actual TUI has its own import permit and management socket.
    // Never change those process-wide settings underneath other tests.
    const CHILD: &str = "PIPEWIREAO_TUI_CATALOG_TEST";
    const SOCKET: &str = "PIPEWIREAO_MANAGEMENT_SOCKET";
    if std::env::var_os(CHILD).is_none() {
        let dir = tempfile::tempdir().unwrap();
        let thread = thread::current();
        let name = thread.name().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name])
            .current_dir(dir.path())
            .env(CHILD, "1")
            .env(SOCKET, dir.path().join("catalog.sock"))
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}\\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let parameter = ParameterBinding {
        title: "Calibration".into(),
        graph: GRAPH.into(),
        parameter: "filter:calibration".into(),
        shape: vec![1],
        layout: ArrayLayout::RowMajor,
        schema: String::new(),
        units: None,
    };

    let import = matches!(scenario, CatalogScenario::ImportAfterScalar);
    let binding_change = matches!(scenario, CatalogScenario::BindingChange);
    let replace = matches!(scenario, CatalogScenario::EditAndRemove);
    let mixed = !matches!(
        scenario,
        CatalogScenario::ArtifactOnly | CatalogScenario::BindingChange
    );
    let disconnect = matches!(scenario, CatalogScenario::DisconnectAfterScalar);
    let (mut app, peer) = app();
    app.target = None;
    app.resolved_parameters = Some(vec![parameter.clone()].into());
    app.show_page(Page::Transaction);
    app.poll();
    assert_properties(&peer, 2);
    app.poll();

    let directory = tempfile::tempdir().unwrap();
    let socket = std::path::PathBuf::from(std::env::var_os(SOCKET).unwrap());
    let payload = directory.path().join("prepared.bin");
    fs::write(&payload, 0.25_f32.to_le_bytes()).unwrap();
    fs::set_permissions(&payload, fs::Permissions::from_mode(0o400)).unwrap();
    let input = directory.path().join("calibration.fits");
    if import {
        let header = |cards: &[&str]| {
            let mut bytes = cards
                .iter()
                .map(|card| format!("{card:<80}"))
                .collect::<String>()
                .into_bytes();
            bytes.resize(2880, b' ');
            bytes
        };
        let mut fits = header(&[
            "SIMPLE  =                    T",
            "BITPIX  =                    8",
            "NAXIS   =                    0",
            "EXTEND  =                    T",
            "END",
        ]);
        fits.extend(header(&[
            "XTENSION= 'IMAGE   '",
            "BITPIX  =                  -32",
            "NAXIS   =                    1",
            "NAXIS1  =                    1",
            "PCOUNT  =                    0",
            "GCOUNT  =                    1",
            "EXTNAME = 'CALIBRATION'",
            "END",
        ]));
        fits.extend_from_slice(&0.25_f32.to_be_bytes());
        fits.resize(8640, 0);
        fs::write(&input, fits).unwrap();
        fs::write(directory.path().join("invalid.fits"), b"invalid FITS").unwrap();
    }
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).unwrap();
    let mock_payload = payload.clone();
    let owner = thread::spawn(move || {
        let artifact = json!({
            "id": "fixture-artifact", "content_oid": "fixture-content",
            "commit_oid": "fixture-commit", "object_format": "sha256", "sequence": 2,
            "manifest": {
                "label": "Stored calibration", "schema": "",
                "scope": {"session_label":"fixture","graph":GRAPH,"parameter":"filter:calibration"},
                "preparation": {"target_type": "Float32", "target_shape":[1]}
            }
        });
        let mut foreign = artifact.clone();
        foreign["manifest"]["scope"]["session_label"] = "different-owner".into();
        foreign["sequence"] = 1.into();
        let mut responses = vec![
            (
                "list",
                Some(0),
                json!({"items":[foreign], "next_after_sequence": 1}),
            ),
            ("list", Some(1), json!({"items":[artifact.clone()]})),
            ("register", None, artifact.clone()),
            (
                "get",
                None,
                json!({
                    "target_type":"Float32","shape":[1],"schema":"",
                    "storage_order":"row-major","prepared_path":mock_payload,
                    "id": artifact["id"], "content_oid":artifact["content_oid"],
                    "commit_oid":artifact["commit_oid"], "object_format":artifact["object_format"],
                    "sequence":artifact["sequence"], "manifest":artifact["manifest"]
                }),
            ),
        ];
        if replace {
            responses.push(("list", Some(0), json!({"items":[artifact]})));
            responses.push(responses[3].clone());
        }
        for (op, cursor, result) in responses {
            if (op == "register" && !import) || (op == "get" && binding_change) {
                continue;
            }
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "timed out awaiting {op}");
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("catalog accept failed: {error}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(request["request"]["op"], op);
            if let Some(cursor) = cursor {
                assert_eq!(
                    request["request"]["arguments"],
                    json!({
                        "limit": 50, "after_sequence": cursor
                    })
                );
            }
            if op == "register" {
                assert_eq!(request["request"]["arguments"]["hdu"], 2);
                assert_eq!(
                    request["request"]["arguments"]["scope"]["session_label"],
                    "fixture"
                );
                assert!(request["request"]["arguments"].get("path").is_none());
            }
            writeln!(
                stream,
                "{}",
                json!({
                    "id": request["id"], "protocol": "pipewireao.management/1",
                    "ok": true, "result": result
                })
            )
            .unwrap();
        }
    });

    if mixed {
        open_scalar_proposal(&mut app);
        app.key(KeyCode::Char('4'));
        app.key(KeyCode::Enter);
        app.key(KeyCode::Char('a'));
    }
    app.key(KeyCode::Char('t'));
    expect_screen_text(&mut app, "Calibration");
    click_screen_text(&mut app, "Artifact");
    expect_screen_text(&mut app, "Select artifact");
    assert!(!app.can_add_transaction_proposal());
    app.key(KeyCode::Enter);
    expect_screen_text(&mut app, "Loading artifacts");
    fn poll_until(app: &mut App, ready: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !ready(app) {
            app.poll();
            assert!(Instant::now() < deadline, "{}", app.status);
            thread::sleep(Duration::from_millis(5));
        }
    }
    poll_until(&mut app, |app| {
        matches!(&app.edit, Some(Edit::Artifact(picker))
                if picker.message() == "No compatible artifacts on this page.")
    });
    expect_screen_text(&mut app, "No compatible artifacts on this page.");
    app.key(KeyCode::PageDown);
    poll_until(&mut app, |app| {
        matches!(&app.edit, Some(Edit::Artifact(picker)) if {
            picker.items().len() == 1 && picker.items()[0].id == "fixture-artifact"
        })
    });
    if binding_change {
        owner.join().unwrap();
        app.resolved_parameters = Some(vec![].into());
        app.poll();
        assert!(app.edit.is_none());
        assert!(app.status.contains("RTC binding changed"), "{}", app.status);
        assert!(app.transaction.artifacts.is_empty() && peer.take_request().is_none());
        return;
    }
    if import {
        click_screen_text(&mut app, "Import FITS");
        click_screen_text(&mut app, "Catalog");
        assert!(matches!(&app.edit, Some(Edit::Artifact(picker)) if picker.items().len() == 1));
        app.key(KeyCode::Char('i'));
        click_screen_text(&mut app, "Enter path");
        expect_screen_text(&mut app, "FITS file or directory");
        click_screen_text(&mut app, "Back");
        app.key(KeyCode::Char('p'));
        for ch in "missing.fits".chars() {
            app.key(KeyCode::Char(ch));
        }
        app.key(KeyCode::Enter);
        poll_until(&mut app, |app| {
            !app.status.is_empty()
                && matches!(&app.edit, Some(Edit::Artifact(picker))
                    if matches!(picker.import_view(), Some(ArtifactImportView::Files(_))))
        });
        assert!(peer.take_request().is_none());
        // Returning to the parent must retain the picker, not cancel the proposal.
        let nested = directory.path().join("nested");
        fs::create_dir(&nested).unwrap();
        app.key(KeyCode::Char('p'));
        for ch in nested.to_str().unwrap().chars() {
            app.key(KeyCode::Char(ch));
        }
        app.key(KeyCode::Enter);
        app.key(KeyCode::Backspace);
        expect_screen_text(&mut app, "calibration.fits");
        app.key(KeyCode::End);
        app.key(KeyCode::Enter);
        poll_until(&mut app, |app| {
            !app.status.is_empty()
                && matches!(&app.edit, Some(Edit::Artifact(picker))
                    if matches!(picker.import_view(), Some(ArtifactImportView::Files(_))))
        });
        app.key(KeyCode::Home);
        app.key(KeyCode::Down);
        app.key(KeyCode::Enter);
        poll_until(&mut app, |app| {
            matches!(&app.edit, Some(Edit::Artifact(picker))
                    if matches!(picker.import_view(), Some(ArtifactImportView::Hdu(_, datasets))
                        if datasets.len() == 1 && datasets[0].index == 1))
        });
        expect_screen_text(&mut app, "HDU 2");
        app.key(KeyCode::Enter);
        expect_screen_text(&mut app, "Registering FITS artifact");
    } else {
        click_screen_text(&mut app, "fixture-artifact");
        expect_screen_text(&mut app, "Preparing artifact");
    }
    poll_until(&mut app, |app| app.edit.is_none());
    assert!(app.transaction.artifacts.is_empty());
    assert!(app.transaction_proposal().is_some(), "{}", app.status);
    assert!(peer.take_request().is_none());
    app.key(KeyCode::Char('a'));
    assert_eq!(app.transaction.artifacts.len(), 1);
    if replace {
        let original = std::sync::Arc::downgrade(&app.transaction.artifacts[0].prepared.file);
        app.key(KeyCode::Up);
        app.key(KeyCode::Enter);
        poll_until(
            &mut app,
            |app| matches!(&app.edit,Some(Edit::Artifact(picker)) if picker.items().len()==1),
        );
        app.key(KeyCode::Enter);
        poll_until(&mut app, |app| app.edit.is_none());
        owner.join().unwrap();
        assert!(original.upgrade().is_none());
        assert_eq!(app.transaction.artifacts.len(), 1);
        assert_eq!(app.transaction_rows().len(), 2);
        app.key(KeyCode::Char('x'));
        assert!(app.transaction.artifacts.is_empty());
        assert_eq!(app.transaction_rows().len(), 1);
        app.key(KeyCode::Home);
        app.key(KeyCode::Char('x'));
        assert!(!app.transaction_has_drafts());
        app.key(KeyCode::Char('u'));
        assert!(peer.take_request().is_none());
        return;
    }
    owner.join().unwrap();
    assert!(peer.take_request().is_none());

    app.key(KeyCode::Char('u'));
    if mixed {
        assert_eq!(app.transaction_rows().len(), 2);
        assert_properties(&peer, 2);
        app.poll();
        let scalar = peer.take_request().expect("scalar comes before artifact");
        assert!(matches!(scalar.command, RtcCommand::PropertiesSet { .. }));
        app.poll();
        assert!(peer.take_request().is_none());
        if matches!(scenario, CatalogScenario::RejectScalar) {
            peer.send(RtcEvent::Reply {
                generation: scalar.generation,
                reply: RtcReply {
                    accepted: Some(false),
                    id: scalar.id,
                    session_id: scalar.session_id,
                    state: None,
                    response: Err(pipewireao_gui::rtc::RtcRejection {
                        field: PROPERTY.into(),
                        message: "rejected calibration gain".into(),
                    }),
                },
            });
            app.poll();
            assert!(app.status.contains("0 of 2"), "{}", app.status);
            app.poll();
            assert!(peer.take_request().is_none());
            return;
        }
        reply(
            &peer,
            scalar,
            RtcResult::PropertiesSet {
                graph: GRAPH.into(),
                generations: Default::default(),
                active_adoption_observed: false,
            },
        );
        if matches!(scenario, CatalogScenario::UndeclaredAfterScalar) {
            app.resolved_parameters = Some(vec![].into());
            app.poll();
            assert!(
                app.status.contains("1 of 2") && app.status.contains("declaration changed"),
                "{}",
                app.status
            );
            app.poll();
            assert!(peer.take_request().is_none());
            return;
        }
        app.poll();
    }
    let artifact = peer
        .take_request()
        .expect("artifact follows the scalar receipt");
    assert_eq!(
        artifact.command,
        RtcCommand::Parameter {
            graph: GRAPH.into(),
            parameter: parameter.parameter.clone(),
            element_type: "F32_LE".into(),
            dimensions: vec![1],
            schema: String::new(),
            path: payload.to_str().unwrap().to_owned(),
        }
    );
    if disconnect {
        peer.send(RtcEvent::ConnectionLost {
            generation: artifact.generation,
            detail: "Fixture dropped the connection".into(),
        });
        app.poll();
        assert!(app.status.contains("unknown outcome") && app.status.contains("1 of 2"));
    } else {
        reply(
            &peer,
            artifact,
            RtcResult::Parameter {
                graph: GRAPH.into(),
                parameter: parameter.parameter.clone(),
                generation: None,
                active_adoption_observed: false,
            },
        );
        app.poll();
        if mixed {
            assert_properties(&peer, 4);
            app.poll();
            assert!(
                app.status.contains("All 2 operations acknowledged")
                    && app.status.contains("set to 4")
            );
        } else {
            assert_eq!(app.status, "Artifact acknowledged.");
        }
    }
    assert!(peer.take_request().is_none());
}

#[test]
fn connection_picker_consumes_keys_and_requires_an_explicit_attach() {
    let (mut app, peer) = app();
    let active = app.selected.clone().unwrap();
    app.entries = vec![RtcSessionEntry::verified(&active)];
    app.last_session = Some(active.record.clone());
    app.key(KeyCode::F(4));
    app.key(KeyCode::Char('T'));
    app.key(KeyCode::Char('S'));
    app.key(KeyCode::Char('R'));
    assert!(app.connection_open && peer.take_request().is_none());
    assert_eq!(app.selected.as_ref(), Some(&active));
    // A second attach must not supersede a selection being verified.
    let (candidate, _peer) = RtcAdapter::test_peer(2);
    app.session.stage_selection(candidate);
    app.key(KeyCode::Enter);
    assert!(!app.connection_open);
    assert_eq!(app.selected.as_ref(), Some(&active));
    app.key(KeyCode::F(4));
    app.key(KeyCode::Char('d'));
    assert!(app.selected.is_none() && app.connection_open);
    assert!(app.can_reconnect());
    app.key(KeyCode::F(4));
    assert!(!app.connection_open);
    app.key(KeyCode::F(4));
    app.entries.clear();
    app.key(KeyCode::Enter);
    assert!(app.connection_open);
    assert!(app.key(KeyCode::Char('q')));
}

#[test]
fn failed_verification_is_retained_without_displacing_the_active_session() {
    let (mut app, peer) = app();
    let active = app.selected.clone().unwrap();
    let mut candidate = active.record.clone();
    candidate.session_id = "other-session".into();
    candidate.label = "other".into();
    app.entries = vec![
        RtcSessionEntry::verified(&active),
        RtcSessionEntry {
            record: Some(candidate.clone()),
            verification: RtcSessionVerification::Unverified,
            detail: String::new(),
        },
    ];
    app.last_session = Some(active.record.clone());
    app.verifying_session = Some(candidate.clone());
    app.verification_failed(RtcSessionEntry {
        record: None,
        verification: RtcSessionVerification::Inaccessible,
        detail: "Endpoint disappeared".into(),
    });
    app.status.clear();
    assert_eq!(app.selected.as_ref(), Some(&active));
    assert_eq!(app.entries.len(), 2);
    assert_eq!(app.entries[1].record.as_ref(), Some(&candidate));
    assert!(app.verifying_session.is_none());
    assert!(!app.can_reconnect());
    app.key(KeyCode::F(4));

    let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
    let frame = terminal
        .draw(|frame| {
            crate::view::draw(frame, &mut app);
        })
        .unwrap();
    let output = frame
        .buffer
        .content()
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>();
    assert!(output.contains("Inaccessible · other · Endpoint disappeared"));
    app.key(KeyCode::Esc);
    assert!(peer.take_request().is_none());

    app.disconnect();
    assert!(app.can_reconnect());
    assert_eq!(app.last_session.as_ref(), Some(&active.record));
    assert_eq!(
        app.entries[0].verification,
        RtcSessionVerification::Unverified
    );
    assert_eq!(
        app.entries[1].verification,
        RtcSessionVerification::Inaccessible
    );
    assert!(!app.rtc.snapshot_ref().history.is_empty());
    app.key(KeyCode::Char('i'));
    let frame = terminal
        .draw(|frame| {
            crate::view::draw(frame, &mut app);
        })
        .unwrap();
    let output = frame
        .buffer
        .content()
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>();
    assert!(output.contains("Request history"));
    assert!(output.contains("Earlier session or connection generation"));
    assert!(output.contains("Issued session: fixture-id"));
    app.key(KeyCode::Down);
    let frame = terminal
        .draw(|frame| {
            crate::view::draw(frame, &mut app);
        })
        .unwrap();
    let output = frame
        .buffer
        .content()
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>();
    assert!(output.contains("Observed"));
    app.key(KeyCode::Esc);
    assert!(app.page == Page::Sessions);
}

#[test]
fn observing_an_attached_session_keeps_the_session_panel_open() {
    let (mut app, _peer) = app();
    let runtime = tempfile::tempdir().unwrap();
    let remote = runtime.path().join("unpublished-remote");
    app.selected.as_mut().unwrap().record.remote = remote.to_str().unwrap().into();
    app.observed_remote = None;
    app.mirrors = crate::mirrors::tests::shape_fixture().0;

    assert!(app.poll());
    assert!(app.observation.is_some());
    assert!(app.page == Page::Sessions);

    app.key(KeyCode::Char('m'));
    assert!(app.page == Page::Mirrors);
}

#[test]
fn hiding_the_session_panel_leaves_the_verified_rtc_attached() {
    let (mut app, peer) = app();
    app.target = None;
    let session = app.selected.as_ref().unwrap().record.session_id.clone();
    crate::workspace::apply(
        &mut app,
        pipewireao_gui::workspace_navigation::Action::SetVisibility(Panel::Session, false),
    );
    assert!(app.page == Page::Empty);
    assert_eq!(app.selected.as_ref().unwrap().record.session_id, session);
    assert!(app.rtc.snapshot_ref().connected);
    app.key(KeyCode::Char('T'));
    assert!(peer.take_request().is_none());
    crate::workspace::apply(
        &mut app,
        pipewireao_gui::workspace_navigation::Action::SetVisibility(Panel::Session, true),
    );
    assert!(app.page == Page::Sessions);
    assert_eq!(app.selected.as_ref().unwrap().record.session_id, session);
}

#[test]
fn session_settings_edit_observed_scalars_and_recheck_before_writing() {
    let (mut app, peer) = app();
    app.target = None;
    let mut terminal = Terminal::new(TestBackend::new(150, 32)).unwrap();
    let mut render = |app: &mut App| {
        let frame = terminal
            .draw(|frame| {
                crate::view::draw(frame, app);
            })
            .unwrap();
        frame
            .buffer
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>()
    };

    app.key(KeyCode::Char('h'));
    app.key(KeyCode::Char('s'));
    assert!(app.settings_focused());
    assert!(app.poll());
    assert_properties(&peer, 2);
    app.poll();

    let screen = render(&mut app);
    for label in [
        "Settings · RTC session",
        "Scalar properties",
        GRAPH,
        "General",
        "Artifacts",
    ] {
        assert!(screen.contains(label), "{label}");
    }
    assert!(!screen.contains("Diagnostics"));
    assert!(!screen.contains("Transaction"));

    app.key(KeyCode::Char('/'));
    for character in PROPERTY.chars() {
        app.key(KeyCode::Char(character));
    }
    app.key(KeyCode::Enter);
    let screen = render(&mut app);
    assert!(screen.contains(PROPERTY));
    assert!(!screen.contains(SECOND_PROPERTY));

    app.key(KeyCode::Enter);
    assert!(app.editing_settings());
    assert!(render(&mut app).contains(&format!("{PROPERTY}  2")));
    app.key(KeyCode::Enter);
    assert!(!app.editing_settings());
    assert!(peer.take_request().is_none());

    app.key(KeyCode::Enter);
    app.key(KeyCode::Char('3'));
    app.key(KeyCode::Enter);
    assert!(app.editing_settings());
    assert!(peer.take_request().is_none());

    app.key(KeyCode::Home);
    app.key(KeyCode::Delete);
    app.key(KeyCode::Char('4'));
    app.key(KeyCode::Enter);
    assert_properties(&peer, 6);
    app.poll();
    assert!(app.status.contains("changed at the RTC"));
    assert!(peer.take_request().is_none());

    app.key(KeyCode::Enter);
    app.key(KeyCode::Char('4'));
    app.key(KeyCode::Enter);
    assert_properties(&peer, 6);
    app.poll();
    assert_eq!(
        peer.take_request().unwrap().command,
        RtcCommand::PropertiesSet {
            guard: None,
            graph: GRAPH.into(),
            values: [(PROPERTY.into(), RtcScalar::Int(4))].into(),
        },
    );
    assert!(!app.transaction.drafts.has_drafts());
}

#[test]
fn session_settings_toggle_boolean_after_background_read() {
    let (mut app, peer) = app();
    app.target = None;
    app.key(KeyCode::Char('s'));
    app.poll();
    let observe = |peer: &TestRtcPeer| {
        let request = peer.take_request().unwrap();
        assert_eq!(
            request.command,
            RtcCommand::Properties {
                graph: GRAPH.into()
            }
        );
        reply(
            peer,
            request,
            RtcResult::Properties {
                graph: GRAPH.into(),
                values: [(BOOLEAN_PROPERTY.into(), RtcScalar::Bool(false))].into(),
            },
        );
    };
    observe(&peer);
    app.poll();
    app.key(KeyCode::Char('/'));
    for character in BOOLEAN_PROPERTY.chars() {
        app.key(KeyCode::Char(character));
    }
    app.key(KeyCode::Enter);

    app.submit_request(
        RtcCommand::Properties {
            graph: GRAPH.into(),
        },
        true,
    )
    .unwrap();
    app.key(KeyCode::Enter);
    assert_eq!(
        app.settings_input(),
        Some(crate::settings::InputMode::Choices)
    );
    app.key(KeyCode::F(1));
    let mut terminal = Terminal::new(TestBackend::new(70, 20)).unwrap();
    let help: String = terminal
        .draw(|frame| {
            crate::view::draw(frame, &mut app);
        })
        .unwrap()
        .buffer
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(help.contains("[↑↓]  Choose"));
    assert!(help.contains("Filter"));
    app.key(KeyCode::Char(' '));
    app.key(KeyCode::Esc);
    // Legacy terminals send held Enter as repeated presses. Enter alone
    // never changes a Boolean.
    app.key(KeyCode::Enter);
    app.key(KeyCode::Enter);
    assert_eq!(
        app.settings_input(),
        Some(crate::settings::InputMode::Choices)
    );
    app.key(KeyCode::Down);
    app.key(KeyCode::Enter);
    assert!(!app.editing_settings());
    assert!(app.edit.is_none());
    observe(&peer);
    app.poll();
    observe(&peer);
    app.poll();
    assert_eq!(
        peer.take_request().unwrap().command,
        RtcCommand::PropertiesSet {
            guard: None,
            graph: GRAPH.into(),
            values: [(BOOLEAN_PROPERTY.into(), RtcScalar::Bool(true))].into(),
        },
    );
}

#[test]
fn session_settings_edit_enum_labels_and_long_strings() {
    use pipewireao_gui::client::EnumerationChoice;

    let text = "long RTC string ".repeat(12);
    let choices = vec![
        EnumerationChoice {
            value: 2,
            label: "Fast".into(),
        },
        EnumerationChoice {
            value: 7,
            label: "Precise".into(),
        },
    ];
    for (shape, observed, proposed) in [
        (
            PropertyShape::Enumeration {
                default: 2,
                choices,
            },
            RtcScalar::Id(2),
            RtcScalar::Id(7),
        ),
        (
            PropertyShape::String {
                default: String::new(),
            },
            RtcScalar::String("short".into()),
            RtcScalar::String(text),
        ),
    ] {
        let (mut app, peer) = app();
        app.target = None;
        let key = "filter:setting";
        let enumeration = matches!(shape, PropertyShape::Enumeration { .. });
        update_graph_properties(
            &mut app,
            2,
            [PropInfoSnapshot {
                key: PropertyKey::Name(key.into()),
                name: key.into(),
                display_name: Some("Example setting".into()),
                description: Some("An advertised owner setting".into()),
                group: Some(vec!["Filter".into(), "Controls".into()]),
                visibility: None,
                shape,
                writable: true,
                role: PropertyRole::Value,
            }],
        );
        let observe = |peer: &TestRtcPeer| {
            let request = peer.take_request().unwrap();
            assert_eq!(
                request.command,
                RtcCommand::Properties {
                    graph: GRAPH.into()
                }
            );
            reply(
                peer,
                request,
                RtcResult::Properties {
                    graph: GRAPH.into(),
                    values: [(key.into(), observed.clone())].into(),
                },
            );
        };
        app.key(KeyCode::Char('s'));
        app.poll();
        observe(&peer);
        app.poll();
        app.key(KeyCode::Char('/'));
        for character in "advertised owner".chars() {
            app.key(KeyCode::Char(character));
        }
        app.key(KeyCode::Enter);
        app.key(KeyCode::Enter);
        assert_eq!(
            app.settings_input() == Some(crate::settings::InputMode::Choices),
            enumeration
        );
        if enumeration {
            for character in "prec".chars() {
                app.key(KeyCode::Char(character));
            }
            let mut terminal = Terminal::new(TestBackend::new(150, 32)).unwrap();
            let frame = terminal
                .draw(|frame| {
                    crate::view::draw(frame, &mut app);
                })
                .unwrap();
            let screen = frame
                .buffer
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>();
            assert!(screen.contains("Filter  prec") && screen.contains("Precise"));
        } else {
            for character in proposed.value_text().chars() {
                app.key(KeyCode::Char(character));
            }
        }
        app.key(KeyCode::Enter);
        observe(&peer);
        app.poll();
        assert_eq!(
            peer.take_request().unwrap().command,
            RtcCommand::PropertiesSet {
                guard: None,
                graph: GRAPH.into(),
                values: [(key.into(), proposed)].into(),
            }
        );
    }
}

#[test]
fn session_settings_switch_and_reload_declared_graphs() {
    let (mut app, peer) = app();
    app.target = None;
    app.binding
        .as_mut()
        .unwrap()
        .graphs
        .push("second-graph".into());
    let mut terminal = Terminal::new(TestBackend::new(150, 32)).unwrap();
    let mut render = |app: &mut App| {
        terminal
            .draw(|frame| {
                crate::view::draw(frame, app);
            })
            .unwrap()
            .buffer
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>()
    };
    let search = |app: &mut App, query: &str| {
        app.key(KeyCode::Char('/'));
        app.key(KeyCode::Home);
        for _ in 0..30 {
            app.key(KeyCode::Delete);
        }
        for character in query.chars() {
            app.key(KeyCode::Char(character));
        }
        app.key(KeyCode::Enter);
    };

    app.key(KeyCode::Char('s'));
    app.poll();
    assert_properties(&peer, 2);
    app.poll();
    search(&mut app, "Graph");
    app.key(KeyCode::Enter);
    app.key(KeyCode::Down);
    assert!(peer.take_request().is_none());
    app.key(KeyCode::Enter);
    let request = peer.take_request().unwrap();
    assert_eq!(
        request.command,
        RtcCommand::Properties {
            graph: "second-graph".into()
        }
    );
    reply(
        &peer,
        request,
        RtcResult::Properties {
            graph: "second-graph".into(),
            values: Default::default(),
        },
    );
    app.poll();
    assert!(render(&mut app).contains("second-graph"));
    app.key(KeyCode::Enter);
    app.key(KeyCode::Home);
    app.key(KeyCode::Enter);
    assert_properties(&peer, 2);
    app.poll();
    search(&mut app, "Reload values");
    app.key(KeyCode::Enter);
    assert_properties(&peer, 2);
    app.poll();
    app.key(KeyCode::Esc);
    assert!(!app.settings_open());
    assert_eq!(app.transaction_graph(), Some(GRAPH));

    app.disconnect();
    app.key(KeyCode::Char('s'));
    assert!(render(&mut app).contains("Waiting for a verified RTC session."));
    assert!(peer.take_request().is_none());
}

fn simulator_app() -> (App, TestRtcPeer) {
    use pipewireao_gui::operator_view::parse_and_validate;
    let (mut app, peer) = app();
    app.target = None;
    let document = parse_and_validate(
        r#"
schema_version: 11
view:
- id: "lab-plant"
  title: "Test plant"
  kind: "node_properties"
  source: { node_name: "fixture-graph", media_name: "fixture" }
  properties:
    - {name: "pipewireao.source-snapshot.generation", title: "Generation"}
    - {name: "pipewireao.source-snapshot.sequence", title: "Sequence"}
    - {name: "pipewireao.source-snapshot.running", title: "Running"}
  settings_properties:
    - {name: "aos.simulation.package", title: "Plant"}
    - {name: "aos.simulation.profile", title: "Profile"}
    - {name: "aos.simulation.calibration-identity", title: "Calibration"}
"#,
        crate::VIEW_LIMITS,
    )
    .unwrap();
    app.mirrors = Mirrors::new(Some(document));
    app.configure_simulators();
    (app, peer)
}

#[test]
fn only_the_bound_session_restores_its_workspace() {
    use crate::workspace::{apply, layout_panels};
    use pipewireao_gui::workspace_navigation::Action;

    let (mut app, _peer) = simulator_app();
    app.binding
        .as_mut()
        .unwrap()
        .correction_loops
        .push(CorrectionLoopBinding {
            id: "correction".into(),
            title: "Correction".into(),
            graph: GRAPH.into(),
            property: BOOLEAN_PROPERTY.into(),
        });
    app.update_loops();
    assert_eq!(app.correction_loops().len(), 1);
    let simulator = Panel::Simulator(0);
    apply(&mut app, Action::Reveal(simulator));
    let mut selected = app.selected.clone().unwrap();
    app.disconnect();
    let builtins = |app: &App| {
        assert_eq!(layout_panels(app), [Panel::Session]);
        let catalog = crate::workspace::layout_catalog(app);
        assert!(catalog.iter().any(|(_, p, _)| *p == Panel::Graph));
        assert!(!catalog.iter().any(|(_, p, _)| *p == simulator));
        assert!(app.correction_loops().is_empty());
    };
    builtins(&app);
    app.workspace.cycle_page_limit();
    selected.record.label = "another".into();
    app.selected = Some(selected);
    app.attach_views();
    builtins(&app);
    app.selected.as_mut().unwrap().record.label = "fixture".into();
    app.attach_views();
    assert_eq!(app.workspace.page_limit, Some(1));
    assert!(layout_panels(&app).contains(&simulator));
    assert_eq!(app.simulators.len(), 1);
    assert_eq!(app.correction_loops().len(), 1);
}

#[test]
fn simulator_buttons_use_their_own_graph_check_when_session_is_focused() {
    use crate::mouse::{Button, MouseTargets};
    let (mut app, _peer) = simulator_app();
    crate::workspace::apply(
        &mut app,
        pipewireao_gui::workspace_navigation::Action::SetVisibility(Panel::Simulator(0), true),
    );
    app.show_page(Page::Sessions);
    let mut terminal = Terminal::new(TestBackend::new(180, 36)).unwrap();
    for (remote, enabled) in [("different", false), ("fixture-remote", true)] {
        app.observed_remote = Some(remote.into());
        let mut targets = MouseTargets::default();
        terminal
            .draw(|frame| targets = crate::view::draw(frame, &mut app))
            .unwrap();
        let can_stop = |panel| {
            let (_, tile) = targets.tiles.iter().find(|(p, _)| *p == panel).unwrap();
            targets.buttons.iter().any(|(rect, button)| {
                tile.contains(rect.as_position())
                    && matches!(button, Button::Session(SessionControl::Stop))
            })
        };
        assert!(can_stop(Panel::Session));
        assert_eq!(can_stop(Panel::Simulator(0)), enabled);
    }
}

#[test]
fn queued_simulator_command_cannot_inherit_session_permissions_after_focus_changes() {
    let (mut app, peer) = simulator_app();
    Panel::Simulator(0).focus(&mut app);
    app.submit_request(
        RtcCommand::Properties {
            graph: GRAPH.into(),
        },
        true,
    )
    .unwrap();
    let read = peer.take_request().unwrap();
    app.key(KeyCode::Char('T'));
    assert!(app.pending_session_action.is_some());
    app.observed_remote = Some("different".into());
    Panel::Session.focus(&mut app);
    reply(
        &peer,
        read,
        RtcResult::Properties {
            graph: GRAPH.into(),
            values: Default::default(),
        },
    );
    app.poll();
    assert!(app.pending_session_action.is_none());
    assert_eq!(peer.take_request().map(|r| r.command), None);
    assert_eq!(
        app.status,
        "Session controls changed. Select the action again."
    );
}

#[test]
fn simulator_workspace_navigation_and_commands_stay_bound_to_the_verified_session() {
    let (mut app, peer) = simulator_app();
    let panel = Panel::Simulator(0);
    panel.focus(&mut app);
    assert_eq!(focused_panel(&app), Some(panel));
    assert!(
        crate::workspace::groups(&app, &[panel])
            .iter()
            .flat_map(|group| &group.panels)
            .any(|item| item.id == panel && item.visible)
    );
    assert!(app.session_control_available(SessionControl::Stop));
    assert!(!app.loop_controls_available());
    app.key(KeyCode::End);
    let mut terminal = Terminal::new(TestBackend::new(100, 17)).unwrap();
    let rendered = terminal
        .draw(|frame| {
            crate::view::draw(frame, &mut app);
        })
        .unwrap();
    let text = rendered
        .buffer
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>();
    assert!(
        text.contains("Test plant") && text.contains("Calibration"),
        "{text}"
    );
    app.key(KeyCode::Home);
    assert_eq!(app.simulator_scroll, 0);
    app.key(KeyCode::Char('f'));
    status_reply(&peer, RtcState::Running);
    app.poll();
    app.observed_remote = Some("different".into());
    app.key(KeyCode::Char('T'));
    assert!(peer.take_request().is_none());
    app.observed_remote = Some("fixture-remote".into());
    app.key(KeyCode::Char('T'));
    assert_eq!(
        peer.take_request().unwrap().command,
        RtcCommand::SessionStop
    );
}

#[test]
fn simulator_poll_handles_idle_expiry_removal_and_reconnection_without_stale_rates() {
    use pipewireao_gui::{
        client::{ObservedPropertyValue, PropertyValue},
        simulated_adapter::SimulatedAdapter,
    };
    use std::time::Duration;
    let (mut app, _) = simulator_app();
    Panel::Simulator(0).focus(&mut app);
    let mut adapter = SimulatedAdapter::default();
    let now = Instant::now();
    let graph = |generation, revision, sample: Option<(i64, i64)>| {
        let generation = ConnectionGeneration(generation);
        let nodes = sample
            .into_iter()
            .map(|(token, sequence)| {
                let mut props = BTreeMap::new();
                for (key, value) in [
                    ("instance", PropertyValue::Integer(5)),
                    ("result", PropertyValue::Integer(0)),
                    ("completed-token", PropertyValue::Integer(token)),
                    ("generation", PropertyValue::Integer(1)),
                    ("sequence", PropertyValue::Integer(sequence)),
                    ("completed", PropertyValue::Boolean(false)),
                    ("running", PropertyValue::Boolean(true)),
                ] {
                    props.insert(
                        format!("pipewireao.source-snapshot.{key}"),
                        ObservedPropertyValue::Value(value),
                    );
                }
                NodeSnapshot {
                    identity: Some(NodeIdentity::with_object_serial(generation, 12, Some(23))),
                    name: GRAPH.into(),
                    media_name: "fixture".into(),
                    props_params: Some(Arc::new(props)),
                    ..Default::default()
                }
            })
            .collect();
        AdapterEvent::Graph {
            generation,
            revision,
            snapshot: GraphSnapshot {
                connection_status: ConnectionStatus::Connected,
                nodes,
                ..Default::default()
            },
        }
    };
    let poll = |app: &mut App, adapter: &mut SimulatedAdapter, at| {
        poll_sources(
            adapter,
            &mut app.graph,
            &mut app.mirrors,
            &mut app.measurements,
            &mut app.simulators,
            &[],
            at,
        )
    };
    let no_rate = |app: &mut App| {
        assert!(
            !render_screen(app)
                .0
                .iter()
                .any(|row| row.contains("frames/s"))
        );
    };
    adapter.push_event(graph(2, 1, Some((1, 10))));
    assert!(poll(&mut app, &mut adapter, now - Duration::from_secs(2)));
    expect_screen_text(&mut app, "Acquisition running");
    no_rate(&mut app);
    adapter.push_event(graph(2, 2, Some((2, 40))));
    assert!(poll(&mut app, &mut adapter, now));
    expect_screen_text(&mut app, "15.0 frames/s");
    let later = now + Duration::from_secs(11);
    assert!(poll(&mut app, &mut adapter, later));
    no_rate(&mut app);
    assert!(!poll(&mut app, &mut adapter, later));
    // A matching final snapshot must not hide the intervening removal.
    adapter.push_event(graph(2, 3, None));
    adapter.push_event(graph(2, 4, Some((3, 41))));
    assert!(poll(&mut app, &mut adapter, later));
    expect_screen_text(&mut app, "Simulator unavailable");
    adapter.push_event(graph(3, 1, Some((4, 42))));
    assert!(poll(&mut app, &mut adapter, later));
    expect_screen_text(&mut app, "Acquisition running");
    no_rate(&mut app);
    adapter.push_event(graph(3, 2, Some((5, 62))));
    assert!(poll(&mut app, &mut adapter, later + Duration::from_secs(1)));
    expect_screen_text(&mut app, "20.0 frames/s");
    adapter.push_event(AdapterEvent::Disconnected {
        generation: ConnectionGeneration(3),
        diagnostic: None,
    });
    assert!(poll(&mut app, &mut adapter, later + Duration::from_secs(2)));
    expect_screen_text(&mut app, "Simulator unavailable");
    no_rate(&mut app);
    assert_eq!(adapter.request_count(), 0);
}

#[test]
fn satellite_spots_returns_to_workspace() {
    let (mut app, _) = app();
    assert!(!app.key(KeyCode::F(8)));
    expect_screen_text(&mut app, "Satellite spots");
    app.key(KeyCode::Char('o'));
    expect_screen_text(&mut app, "Snapshot");
    app.key(KeyCode::Esc);
    app.key(KeyCode::Char(' '));
    expect_screen_text(&mut app, "Paused");
    assert!(!app.key(KeyCode::Esc));
    assert!(app.satellite_spots.is_none());
}

#[test]
fn standalone_panel_tiles_and_respects_session_authority() {
    let (mut app, _) = app();
    assert!(app.observe_remote("unused".into()).is_err());
    assert!(!app.key(KeyCode::F(8)));
    let panels = crate::workspace::layout_panels(&app);
    assert!(panels.contains(&Panel::SatelliteSpots));
    assert!(panels.contains(&Panel::Session));
    assert!(
        crate::workspace::layout_catalog(&app)
            .iter()
            .any(|(_, p, _)| *p == Panel::SatelliteSpots)
    );
    app.key(KeyCode::Char('v'));
    app.key(KeyCode::F(8));
    assert!(!crate::workspace::layout_panels(&app).contains(&Panel::SatelliteSpots));
}

#[test]
fn standalone_observation_preserves_the_read_only_session_boundary() {
    let directory = tempfile::tempdir().unwrap();
    // A disconnected observation socket must never fall back to a session.
    let remote = directory.path().join("standalone").display().to_string();
    let mut app = App::new(None, None);
    app.wfs.configure(Some(&crate::wfs::tests::views()));
    assert!(app.observe_remote("   ".into()).is_err());
    assert!(app.observation.is_none());

    app.observe_remote(remote.clone()).unwrap();
    assert!(app.page == Page::Wfs);
    app.poll_visible(&[Panel::Wfs(0), Panel::Session]);
    assert_eq!(app.observed_remote.as_deref(), Some(remote.as_str()));
    assert!(app.observation.is_some());
    assert!(app.selected.is_none());
    assert!(app.target.is_none());
    assert!(!app.rtc.snapshot_ref().fresh_status);
    assert!(!app.selected_owner_matches());
}

#[test]
fn standalone_observation_rejects_edit_targets_and_selected_sessions() {
    let (mut app, _) = app();
    app.binding = None;
    assert!(app.observe_remote("unused".into()).is_err());
    app.target = None;
    assert!(app.observe_remote("unused".into()).is_err());
    assert_eq!(app.observed_remote.as_deref(), Some("fixture-remote"));
}
