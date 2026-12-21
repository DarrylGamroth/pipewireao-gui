//! Shared presentation-only layout editor for the desktop and browser hosts.

use super::{
    PanelTab,
    arrange::{Arrange, Direction, Layout, LayoutPanel, SavedLayouts, Template},
    tiles::TileWorkspace,
};

/// Transient editor state and explicitly saved named layouts.
#[derive(Default)]
pub struct ArrangeUi {
    /// Catalog persisted by the host independently of dock geometry.
    pub saved: SavedLayouts,
    presets: Vec<crate::operator_view::LayoutPreset>,
    editor: Option<Arrange>,
    name: String,
    notice: Option<String>,
    focus_slots: bool,
    scroll_to_slot: bool,
    pending_save: bool,
    changed_names: std::collections::BTreeSet<String>,
    changed_current: bool,
}

impl ArrangeUi {
    /// Restore the named catalog without applying a template over saved dock geometry.
    pub fn with_saved(saved: SavedLayouts) -> Self {
        Self {
            saved,
            ..Self::default()
        }
    }

    /// Replace the instrument choices when loading a new view document.
    pub fn set_presets(&mut self, presets: &[crate::operator_view::LayoutPreset]) {
        self.presets = presets.to_vec();
        self.editor = None;
    }

    /// Request an immediate host save after an explicit save or apply.
    pub fn take_save_request(&mut self) -> bool {
        std::mem::take(&mut self.pending_save)
    }

    pub fn remove_view(&mut self, removed: &super::arrange::RemovedView) {
        self.editor = None;
        for (name, layout) in &mut self.saved.named {
            if removed.update_layout(layout) {
                self.changed_names.insert(name.clone());
            }
        }
        if let Some(layout) = &mut self.saved.current {
            self.changed_current |= removed.update_layout(layout);
        }
        self.pending_save = true;
    }

    /// Save an explicitly named draft and request immediate host persistence.
    pub fn save_named(&mut self, name: &str, layout: &Layout) -> Result<(), &'static str> {
        self.saved.save(name, layout)?;
        self.changed_names.insert(name.trim().to_owned());
        self.pending_save = true;
        Ok(())
    }

    /// Untouched hosts should never rewrite a catalog during autosave.
    pub fn has_changes(&self) -> bool {
        !self.changed_names.is_empty() || self.changed_current
    }

    /// Merge only explicit edits with the latest catalog read from host storage.
    pub fn prepare_save(
        &self,
        existing: Option<&str>,
    ) -> Result<Option<SavedLayouts>, &'static str> {
        if !self.has_changes() {
            return Ok(None);
        }
        let mut merged = existing
            .map(SavedLayouts::decode)
            .transpose()?
            .unwrap_or_default();
        self.merge_into(&mut merged)?;
        Ok(Some(merged))
    }

    /// Apply the same edits to a native catalog under its writer lock.
    pub fn merge_into(&self, merged: &mut SavedLayouts) -> Result<(), &'static str> {
        for name in &self.changed_names {
            if let Some(layout) = self.saved.named.get(name) {
                merged.save(name, layout)?;
            }
        }
        if self.changed_current {
            merged.current = self.saved.current.clone();
        }
        Ok(())
    }

    /// Acknowledge a verified host write and retain names added by another instance.
    pub fn storage_succeeded(&mut self, merged: SavedLayouts) {
        self.saved = merged;
        if !self.changed_names.is_empty() {
            self.notice = Some("Named layout saved".into());
        }
        self.changed_names.clear();
        self.changed_current = false;
    }

    /// Report a storage failure alongside the editor controls.
    pub fn storage_failed(&mut self, error: impl Into<String>) {
        self.notice = Some(error.into());
    }

    /// Start from the panels currently admitted by the dock.
    pub fn open(&mut self, tiles: &TileWorkspace, choices: &[(PanelTab, String)]) {
        let mut layout = tiles.arrange_layout();
        layout.retain_available(|panel| matches!(panel, LayoutPanel::Tab(tab) if choices.iter().any(|(known, _)| known == tab)));
        if let Some(current) = &self.saved.current
            && current.panels == layout.panels
        {
            layout.template = current.template;
        }
        self.editor = Some(Arrange::new(layout));
        self.scroll_to_slot = false;
        self.focus_slots = true;
        self.notice = None;
    }

    /// Render a draft. Only Apply changes the live dock.
    pub fn show(
        &mut self,
        context: &egui::Context,
        choices: &[(PanelTab, String)],
    ) -> Option<Layout> {
        let editor = self.editor.as_mut()?;
        let mut apply = None;
        let mut save = false;
        let mut close = false;
        let id = egui::Id::unique("arrange-layout");
        let modal = egui::Modal::new(id).area(egui::Modal::default_area(id).accessible_name("Arrange layout")).show(context, |ui| {
            let viewport = context.content_rect();
            let body_height = (viewport.height() - 120.0).max(40.0);
            ui.set_width((viewport.width() * 0.75).max(720.0).min((viewport.width() - 32.0).max(1.0)));
            ui.set_max_height((viewport.height() - 32.0).max(1.0));
            ui.heading("Arrange layout");
            let help_id = id.with("shortcuts");
            let mut help = ui.data(|d| d.get_temp::<bool>(help_id)).unwrap_or(false);
            if ui.button("Keyboard help").clicked() || ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F1)) { help = !help; }
            if help {
                ui.label("Use Tab or Shift+Tab to move between presets, templates, slots and named layouts. In the slots, use arrows to select a panel and Enter or Space to pick or place it.");
                ui.label("Escape cancels a pick. Apply layout uses the draft. Cancel returns to the workspace.");
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) { help = false; }
            }
            ui.data_mut(|d| d.insert_temp(help_id, help));
            egui::ScrollArea::vertical().max_height(body_height).show(ui, |ui| {
                if !self.presets.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Preset");
                        for preset in &self.presets {
                            let available = preset.views.iter().all(|id| choices.iter().any(|(tab, _)| matches!(tab, PanelTab::View(view) if view == id)));
                            if ui.add_enabled(available, egui::Button::new(&preset.name)).clicked() {
                                editor.set_layout(preset.layout());
                                self.name.clear();
                                self.notice = None;
                                self.focus_slots = true;
                            }
                        }
                    });
                }
                ui.label("Drag a panel onto another to swap them, or click the two panels in order.");
                ui.horizontal_wrapped(|ui| {
                    ui.label("Template");
                    for template in Template::ALL {
                        if template == Template::MainAndSidebar && editor.draft().template != template { continue; }
                        if ui.selectable_label(editor.draft().template == template, template.label()).clicked() {
                            editor.set_template(template);
                            self.focus_slots = true;
                        }
                    }
                });
                ui.separator();
                let mut slot_activated = false;
                let slots = egui::UiBuilder::new()
                    .id_salt("arrange-slots-keyboard")
                    .sense(egui::Sense::focusable_noninteractive())
                    .accessibility_role(egui::Role::Group)
                    .accessibility_label("Layout slots");
                let response = ui.scope_builder(slots, |ui| {
                    ui.ctx().accesskit_node_builder(ui.unique_id(), |node| {
                        node.set_keyboard_shortcut("ArrowLeft ArrowRight ArrowUp ArrowDown Enter Space");
                        node.set_description("Arrow keys select a slot. Enter or Space picks or places its panel.");
                    });
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        slot_activated = slot_preview(ui, editor, choices, viewport.height() * 0.5, std::mem::take(&mut self.scroll_to_slot));
                    });
                }).response;
                // Register the grid before focusing it: the child owns pointer hover,
                // so grid interaction would otherwise surrender focus on this click.
                if self.focus_slots || slot_activated {
                    response.request_focus();
                    context.request_repaint();
                    self.focus_slots = false;
                }
                ui.memory_mut(|memory| memory.set_focus_lock_filter(response.id, egui::EventFilter {
                    horizontal_arrows: true, vertical_arrows: true, escape: true, tab: false,
                }));
                ui.horizontal(|ui| {
                    ui.menu_button("Add panel", |ui| {
                        for (tab, title) in choices {
                            let panel = LayoutPanel::Tab(tab.clone());
                            if !editor.draft().panels.contains(&panel) && ui.button(title).clicked() {
                                editor.add(panel);
                                ui.close();
                            }
                        }
                    });
                    if ui.add_enabled(!editor.draft().panels.is_empty(), egui::Button::new("Remove selected")).clicked() { editor.remove(); }
                    if ui.add_enabled(editor.picked().is_some(), egui::Button::new("Cancel pick")).clicked() { editor.cancel_placement(); }
                });
                ui.separator();
                let mut name_focused = false;
                ui.horizontal_wrapped(|ui| {
                    let label = ui.label("Name");
                    let response = ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(200.0_f32.min(ui.available_width())).hint_text("Layout name")).labelled_by(label.id);
                    name_focused = response.has_focus();
                    if ui.button("Save named layout").clicked() {
                        self.notice = None;
                        save = true;
                    }
                });
                ui.menu_button("Load named layout", |ui| {
                    for (name, layout) in &self.saved.named {
                        if ui.button(name).clicked() {
                            let mut layout = layout.clone();
                            layout.retain_available(|panel| matches!(panel, LayoutPanel::Tab(tab) if choices.iter().any(|(known, _)| known == tab)));
                            editor.set_layout(layout);
                            self.focus_slots = true;
                            self.name = name.clone();
                            ui.close();
                        }
                    }
                });
                if !slot_activated && !name_focused && response.has_focus() && !egui::Popup::is_any_open(context) {
                    let cursor = editor.cursor();
                    let handled = ui.input_mut(|input| {
                        let before = input.events.len();
                        input.events.retain(|event| !arrange_key(editor, event));
                        input.events.len() < before
                    });
                    if handled {
                        self.scroll_to_slot = cursor != editor.cursor();
                        context.request_repaint();
                    }
                }
            });
            if let Some(notice) = &self.notice {
                ui.label(notice);
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Apply layout").clicked() {
                    let layout = editor.draft().clone();
                    self.saved.current = Some(layout.clone());
                    self.changed_current = true;
                    self.pending_save = true;
                    apply = Some(layout);
                    close = true;
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });
        if modal.should_close() && !editor.cancel_placement() {
            close = true;
        }
        if save {
            let draft = editor.draft().clone();
            let name = self.name.clone();
            if let Err(error) = self.save_named(&name, &draft) {
                self.notice = Some(error.into());
            }
            context.request_repaint();
        }
        if close {
            self.editor = None;
            context.data_mut(|d| d.remove::<bool>(id.with("shortcuts")));
        }
        apply
    }
}

fn panel_title(panel: &LayoutPanel, choices: &[(PanelTab, String)]) -> String {
    match panel {
        LayoutPanel::Tab(tab) => choices
            .iter()
            .find(|(known, _)| known == tab)
            .map(|(_, title)| title.clone())
            .unwrap_or_else(|| "Unavailable panel".into()),
        LayoutPanel::SatelliteSpots => "Satellite spots".into(),
        LayoutPanel::RequestHistory => "Request history".into(),
    }
}

/// Draw the same panel order and proportions as the applied dock.
fn slot_preview(
    ui: &mut egui::Ui,
    editor: &mut Arrange,
    choices: &[(PanelTab, String)],
    height: f32,
    scroll_to_slot: bool,
) -> bool {
    let layout = editor.draft();
    let count = layout.panels.len();
    if count == 0 {
        ui.label("No panels in this layout");
        return false;
    }
    let sidebar = layout.template == Template::MainAndSidebar && count > 1;
    let columns = layout.template.columns(count);
    let rows = if sidebar {
        count - 1
    } else {
        count.div_ceil(columns)
    };
    let width = ui.available_width().max(72.0 * columns as f32);
    let height = height.max(rows as f32 * 36.0);
    let mut clicked = None;
    let mut dropped = None;
    egui::ScrollArea::horizontal()
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let (area, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
            let (main, side) = area.split_left_right_at_fraction(2.0 / 3.0);
            for (index, panel) in layout.panels.iter().enumerate() {
                let rect = if sidebar && index == 0 {
                    main
                } else {
                    let (grid, col, row, cols) = if sidebar {
                        (side, 0, index - 1, 1)
                    } else {
                        (area, index % columns, index / columns, columns)
                    };
                    let size = egui::vec2(grid.width() / cols as f32, grid.height() / rows as f32);
                    egui::Rect::from_min_size(
                        grid.min + egui::vec2(size.x * col as f32, size.y * row as f32),
                        size,
                    )
                };
                let rect = rect.shrink(2.0);
                let title = panel_title(panel, choices);
                let picked = editor.picked() == Some(index);
                let label = format!(
                    "{}{}. {title}",
                    if picked { "Picked: " } else { "" },
                    index + 1
                );
                let button = egui::Button::new(label)
                    .selected(editor.cursor() == index || picked)
                    .sense(egui::Sense::click_and_drag())
                    .truncate();
                let response = ui
                    .place(rect, button)
                    .on_hover_cursor(egui::CursorIcon::Grab);
                if scroll_to_slot && editor.cursor() == index {
                    response.scroll_to_me(None);
                }
                if response.drag_started() {
                    response.dnd_set_drag_payload(panel.clone());
                }
                if let Some(source) = response.dnd_hover_payload::<LayoutPanel>()
                    && source.as_ref() != panel
                {
                    ui.painter().rect_stroke(
                        rect,
                        3.0,
                        egui::Stroke::new(2.0, ui.visuals().selection.stroke.color),
                        egui::StrokeKind::Inside,
                    );
                }
                if let Some(source) = response.dnd_release_payload::<LayoutPanel>() {
                    dropped = layout
                        .panels
                        .iter()
                        .position(|known| known == source.as_ref())
                        .map(|from| (from, index));
                } else if response.clicked() {
                    clicked = Some(index);
                }
                response.on_hover_text(title);
            }
            if let Some(panel) = egui::DragAndDrop::payload::<LayoutPanel>(ui.ctx())
                && let Some(pointer) = ui.ctx().pointer_interact_pos()
            {
                let painter = ui
                    .ctx()
                    .layer_painter(egui::LayerId::new(egui::Order::Tooltip, ui.scope_id()));
                let text = painter.layout_no_wrap(
                    panel_title(&panel, choices),
                    egui::TextStyle::Button.resolve(ui.style()),
                    ui.visuals().text_color(),
                );
                let pos = pointer + egui::vec2(12.0, 16.0);
                painter.rect_filled(
                    egui::Rect::from_min_size(pos, text.size()).expand(4.0),
                    3.0,
                    ui.visuals().window_fill(),
                );
                painter.galley(pos, text, ui.visuals().text_color());
                if ui.clip_rect().intersect(area).contains(pointer) {
                    ui.scroll_to_rect(
                        egui::Rect::from_center_size(pointer, egui::vec2(32.0, 32.0)),
                        None,
                    );
                }
            }
        });
    if let Some((from, to)) = dropped {
        editor.swap_slots(from, to);
        true
    } else if let Some(index) = clicked {
        editor.select(index);
        editor.place();
        true
    } else {
        false
    }
}

fn arrange_key(editor: &mut Arrange, event: &egui::Event) -> bool {
    let egui::Event::Key {
        key,
        pressed: true,
        modifiers,
        ..
    } = event
    else {
        return false;
    };
    if modifiers.any() {
        return false;
    }
    match key {
        egui::Key::ArrowLeft => editor.move_slot(Direction::Left),
        egui::Key::ArrowRight => editor.move_slot(Direction::Right),
        egui::Key::ArrowUp => editor.move_slot(Direction::Up),
        egui::Key::ArrowDown => editor.move_slot(Direction::Down),
        egui::Key::Enter | egui::Key::Space => {
            editor.place();
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::kittest::Queryable;

    fn fixture() -> (TileWorkspace, Vec<(PanelTab, String)>) {
        let choices = vec![
            (PanelTab::Graph, "PipeWire graph".into()),
            (PanelTab::RtcSession, "RTC session".into()),
            (PanelTab::FitsInspection, "File inspection".into()),
        ];
        let workspace = TileWorkspace::with_visibility(&choices, &[], |_| true);
        (workspace, choices)
    }

    #[test]
    fn wide_grid_drag_swaps_only_on_a_slot_and_cancel_keeps_the_workspace() {
        let (tiles, choices) = fixture();
        let mut state = ArrangeUi::default();
        state.open(&tiles, &choices);
        let original = state.editor.as_ref().unwrap().draft().clone();
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(3840.0, 2160.0))
            .build_ui_state(
                |ui, state| {
                    state.show(ui.ctx(), &choices);
                },
                state,
            );
        harness.run();
        harness.get_by_label("Four columns").click();
        harness.run();
        let from = harness.get_by_label("1. PipeWire graph").rect();
        let to = harness.get_by_label("3. File inspection").rect();
        assert!(to.right() - from.left() > 1900.0);
        assert!(from.height() > 500.0);
        assert!((to.center().y - from.center().y).abs() < 1.0);

        // Start away from the title to exercise the whole tile as a drag target.
        let grab = from.left_top() + egui::vec2(12.0, 12.0);
        for destination in [harness.get_by_label("Cancel").rect().center(), to.center()] {
            harness.hover_at(grab);
            harness.run_steps(2);
            harness.drag_at(grab);
            harness.run_steps(1);
            harness.hover_at(grab + egui::vec2(16.0, 0.0));
            harness.run_steps(2);
            harness.hover_at(destination);
            harness.run_steps(2);
            assert_eq!(
                harness.state().editor.as_ref().unwrap().draft().panels,
                original.panels
            );
            harness.drop_at(destination);
            harness.run_steps(3);
        }
        let draft = harness.state().editor.as_ref().unwrap();
        assert_eq!(draft.draft().panels[2], original.panels[0]);
        assert_eq!(draft.draft().panels[0], original.panels[2]);
        assert_eq!(draft.cursor(), 2);
        assert!(draft.picked().is_none());
        harness.get_by_label("Cancel").click();
        harness.run();
        assert!(harness.state().saved.current.is_none());
        assert_eq!(tiles.arrange_layout(), original);
    }

    #[test]
    fn instrument_preset_is_a_preview_until_applied() {
        let (mut tiles, mut choices) = fixture();
        let panel = PanelTab::View("detector".into());
        tiles.register(panel.clone());
        choices.push((panel, "Detector".into()));
        let preset = crate::operator_view::LayoutPreset {
            name: "Observing".into(),
            template: Template::TwoColumns,
            views: vec!["detector".into()],
        };
        let expected = preset.layout();
        let original = tiles.arrange_layout();
        let mut state = ArrangeUi::default();
        state.saved.current = Some(original.clone());
        state.set_presets(&[preset]);
        state.open(&tiles, &choices);
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1000.0, 800.0))
            .build_ui_state(
                |ui, state| {
                    state.show(ui.ctx(), &choices);
                },
                state,
            );
        harness.run();
        harness.get_by_label("Observing").click();
        harness.run();
        assert_eq!(harness.state().editor.as_ref().unwrap().draft(), &expected);
        assert_eq!(harness.state().saved.current.as_ref(), Some(&original));
        harness.get_by_label("Apply layout").click();
        harness.run();
        assert_eq!(harness.state().saved.current.as_ref(), Some(&expected));
    }

    #[test]
    fn keyboard_pick_place_is_once_and_name_input_keeps_spaces() {
        let (tiles, choices) = fixture();
        let mut state = ArrangeUi::default();
        state.open(&tiles, &choices);
        let before = state.editor.as_ref().unwrap().draft().panels.clone();
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1000.0, 800.0))
            .build_ui_state(
                |ui, state| {
                    state.show(ui.ctx(), &choices);
                },
                state,
            );
        harness.run_steps(3);
        harness.key_press(egui::Key::Space);
        harness.run();
        assert_eq!(harness.state().editor.as_ref().unwrap().picked(), Some(0));
        harness.key_press(egui::Key::ArrowRight);
        harness.run();
        harness.key_press(egui::Key::Space);
        harness.run();
        let editor = harness.state().editor.as_ref().unwrap();
        assert_eq!(editor.picked(), None);
        assert_eq!(editor.draft().panels[0], before[1]);
        assert_eq!(editor.draft().panels[1], before[0]);
        harness.get_by_label("Name").click();
        harness.run();
        harness.event(egui::Event::Text("Night".into()));
        harness.key_press(egui::Key::Space);
        harness.event(egui::Event::Text(" ".into()));
        harness.event(egui::Event::Text("shift".into()));
        harness.run();
        assert_eq!(harness.state().name, "Night shift");
        assert_eq!(harness.state().editor.as_ref().unwrap().picked(), None);
    }

    #[test]
    fn escape_returns_from_help_then_pick_then_arrange_without_applying() {
        let (tiles, choices) = fixture();
        let mut state = ArrangeUi::default();
        state.open(&tiles, &choices);
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(850.0, 600.0))
            .build_ui_state(
                |ui, state| {
                    assert!(state.show(ui.ctx(), &choices).is_none());
                },
                state,
            );
        harness.run_steps(3);
        harness.key_press(egui::Key::Space);
        harness.run();
        harness.key_press(egui::Key::F1);
        harness.run();
        harness.key_press(egui::Key::Escape);
        harness.run();
        assert_eq!(harness.state().editor.as_ref().unwrap().picked(), Some(0));
        harness.key_press(egui::Key::Escape);
        harness.run();
        assert_eq!(harness.state().editor.as_ref().unwrap().picked(), None);
        harness.key_press(egui::Key::Escape);
        harness.run();
        assert!(harness.state().editor.is_none());
        assert!(harness.state().saved.current.is_none());
    }

    #[test]
    fn pointer_pick_keeps_keyboard_placement_after_separate_frames() {
        let (tiles, choices) = fixture();
        let mut state = ArrangeUi::default();
        state.open(&tiles, &choices);
        let before = state.editor.as_ref().unwrap().draft().panels.clone();
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1000.0, 800.0))
            .build_ui_state(
                |ui, state| {
                    state.show(ui.ctx(), &choices);
                },
                state,
            );
        harness.run_steps(3);
        harness.get_by_label("1. PipeWire graph").click();
        harness.run_steps(4);
        assert_eq!(harness.state().editor.as_ref().unwrap().picked(), Some(0));
        harness.key_press(egui::Key::ArrowRight);
        harness.run_steps(4);
        assert_eq!(harness.state().editor.as_ref().unwrap().cursor(), 1);
        harness.key_press(egui::Key::Space);
        harness.run_steps(4);
        let editor = harness.state().editor.as_ref().unwrap();
        assert_eq!(editor.picked(), None);
        assert_eq!(editor.draft().panels[0], before[1]);
        assert_eq!(editor.draft().panels[1], before[0]);
    }

    #[test]
    fn opening_prunes_transient_panels_and_preserves_matching_template() {
        let (mut tiles, choices) = fixture();
        tiles.register(PanelTab::View("port-inspector:42".into()));
        tiles.reveal(&PanelTab::View("port-inspector:42".into()));
        let mut state = ArrangeUi::default();
        state.open(&tiles, &choices);
        let mut layout = state.editor.as_ref().unwrap().draft().clone();
        assert_eq!(layout.panels.len(), choices.len());
        layout.template = Template::MainAndSidebar;
        tiles.apply_arrange_layout(&layout);
        state.saved.current = Some(layout.clone());
        state.open(&tiles, &choices);
        assert_eq!(state.editor.as_ref().unwrap().draft(), &layout);

        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1000.0, 800.0))
            .build_ui_state(
                |ui, state| {
                    state.show(ui.ctx(), &choices);
                },
                state,
            );
        harness.run();
        let main = harness.get_by_label("1. PipeWire graph").rect();
        let upper = harness.get_by_label("2. RTC session").rect();
        let lower = harness.get_by_label("3. File inspection").rect();
        assert_eq!(upper.left(), lower.left());
        assert!(lower.top() > upper.bottom());
        assert!(main.width() > 1.9 * upper.width());
        assert!(main.height() >= 2.0 * upper.height());
    }
}

#[cfg(test)]
mod storage_tests {
    use super::*;

    #[test]
    fn explicit_save_merges_fresh_names_and_untouched_catalog_does_not_write() {
        let layout = Layout {
            template: Template::TwoColumns,
            panels: vec![LayoutPanel::Tab(PanelTab::Graph)],
        };
        let mut state = ArrangeUi::default();
        assert_eq!(state.prepare_save(None).unwrap(), None);
        state.save_named("Local", &layout).unwrap();
        assert!(state.notice.is_none());
        state.storage_failed("Busy");
        assert_eq!(state.notice.as_deref(), Some("Busy"));
        let mut concurrent = SavedLayouts::default();
        concurrent.save("Other tab", &layout).unwrap();
        let serialized = serde_json::to_string(&concurrent).unwrap();
        let merged = state.prepare_save(Some(&serialized)).unwrap().unwrap();
        assert_eq!(merged.named.len(), 2);
        state.storage_succeeded(merged);
        assert_eq!(state.notice.as_deref(), Some("Named layout saved"));
        assert_eq!(state.prepare_save(None).unwrap(), None);
        assert!(state.saved.named.contains_key("Other tab"));
    }
}
