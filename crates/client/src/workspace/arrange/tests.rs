use super::*;

fn layout(template: Template) -> Layout {
    Layout {
        template,
        panels: [
            PanelTab::RtcSession,
            PanelTab::DmApplied("mirror".into()),
            PanelTab::DmOffset("mirror".into()),
            PanelTab::EventLog,
        ]
        .into_iter()
        .map(LayoutPanel::Tab)
        .collect(),
    }
}

#[test]
fn keyboard_placement_uses_grid_rows_and_side_stack() {
    let start = layout(Template::TwoColumns);
    let mut editor = Arrange::new(start.clone());
    editor.place();
    assert_eq!(editor.picked(), Some(0));
    editor.move_slot(Direction::Right);
    editor.move_slot(Direction::Down);
    assert_eq!(editor.cursor(), 3);
    editor.place();
    assert_eq!(editor.draft().panels[3], start.panels[0]);
    assert_eq!(editor.draft().panels[0], start.panels[3]);

    editor.set_template(Template::MainAndSidebar);
    editor.move_slot(Direction::Left);
    editor.place();
    editor.move_slot(Direction::Right);
    editor.move_slot(Direction::Down);
    assert_eq!(editor.cursor(), 2);
    editor.place();
    assert_eq!(editor.draft().panels[2], start.panels[3]);
    assert_eq!(editor.draft().panels[0], start.panels[2]);
    editor.place();
    assert!(editor.cancel_placement());
    assert!(!editor.cancel_placement());
}

#[test]
fn editing_changes_panel_membership_and_keeps_cursor_in_bounds() {
    let mut editor = Arrange::new(Layout::default());
    editor.place();
    editor.remove();
    assert_eq!(editor.picked(), None);

    let panel = LayoutPanel::Tab(PanelTab::Graph);
    editor.add(panel.clone());
    editor.add(LayoutPanel::RequestHistory);
    editor.add(panel.clone());
    assert_eq!(editor.draft().panels, [panel, LayoutPanel::RequestHistory]);
    assert_eq!(editor.cursor(), 0);
    editor.select(10);
    editor.remove();
    assert_eq!(editor.cursor(), 0);
    assert_eq!(editor.draft().panels.len(), 1);
}

#[test]
fn named_layouts_round_trip_without_aliasing_or_losing_dm_products() {
    let arrange = layout(Template::ThreeColumns);
    let mut state = SavedLayouts::default();
    state.save(" Alignment ", &arrange).unwrap();
    state.current = Some(layout(Template::TwoColumns));
    let serialized = serde_json::to_string(&state).unwrap();
    let restored = SavedLayouts::decode(&serialized).unwrap();
    assert_eq!(restored, state);

    let mut selected = restored.named["Alignment"].clone();
    selected.retain_available(|panel| panel != &LayoutPanel::Tab(PanelTab::RtcSession));
    assert_eq!(selected.panels, arrange.panels[1..]);
    assert_eq!(restored.named["Alignment"].panels, arrange.panels);
    state.save("Alignment", &selected).unwrap();
    assert_eq!(state.named["Alignment"], selected);
}

#[test]
fn invalid_storage_does_not_replace_a_named_layout() {
    let mut state = SavedLayouts::default();
    let start = layout(Template::Auto);
    state.save("Default", &start).unwrap();
    let mut bad = start.clone();
    bad.panels.push(bad.panels[0].clone());
    assert!(state.save("Default", &bad).is_err());
    assert!(state.save(" \n", &start).is_err());
    assert_eq!(state.named["Default"], start);
    state.current = Some(bad);
    assert!(SavedLayouts::decode(&serde_json::to_string(&state).unwrap()).is_err());
    assert!(SavedLayouts::decode(r#"{"version":2,"current":null,"named":{}}"#).is_err());
    assert!(SavedLayouts::decode(&" ".repeat(MAX_LAYOUT_BYTES + 1)).is_err());
}
