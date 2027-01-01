//! Local presentation preferences. Arrangement never submits an RTC command.
use crate::{
    app::{App, Page},
    settings::Picker,
    text_input::TextInput,
    workspace::{Panel, layout_catalog, reconcile_arrangement},
};
use crossterm::event::KeyCode;
use pipewireao_gui::workspace::arrange::{
    Arrange, Direction, Layout as PanelLayout, LayoutPanel, SavedLayouts, Template,
};
use pipewireao_gui_native::layout_store;
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::Style,
    text::Line,
    widgets::{Block, Clear, Paragraph},
};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub struct Arrangement {
    pub current: Option<PanelLayout>,
    saved: SavedLayouts,
    path: Option<PathBuf>,
    editor: Option<Arrange>,
    pub picker: Option<Picker<LayoutChoice>>,
    preview_columns: usize,
    name: Option<TextInput>,
    message: String,
}

pub enum LayoutChoice {
    Load(PanelLayout),
    Template(Template),
    Add(LayoutPanel),
}

impl Arrangement {
    pub(crate) fn profile(
        &self,
        view: pipewireao_gui::profiling::ProfileView,
    ) -> Option<&pipewireao_gui::profiling::SavedProfile> {
        self.saved.profiles.get(&view)
    }
    pub fn editing(&self) -> bool {
        self.editor.is_some()
    }
    pub fn naming(&self) -> bool {
        self.name.is_some()
    }

    pub fn shortcuts(&self) -> Vec<(&'static str, &'static str)> {
        if self.naming() {
            return vec![("Enter", "Save named layout"), ("Esc", "Cancel name")];
        }
        if self.picker.is_some() {
            return crate::settings::PICKER_SHORTCUTS.to_vec();
        }
        let picked = self
            .editor
            .as_ref()
            .is_some_and(|editor| editor.picked().is_some());
        vec![
            ("↑↓←→", "Select a slot"),
            ("Space", if picked { "Place panel" } else { "Pick panel" }),
            (
                "Esc",
                if picked {
                    "Cancel pick"
                } else {
                    "Close Arrange"
                },
            ),
            ("Enter", "Apply layout"),
            ("t", "Choose template"),
            ("+", "Add available panel"),
            ("- / Del", "Remove selected panel"),
            ("s", "Save named layout"),
            ("l", "Load layout"),
            ("r", "Return to automatic layout"),
        ]
    }

    pub fn set_visibility(&mut self, id: LayoutPanel, visible: bool) {
        if let Some(layout) = &mut self.current {
            if visible && !layout.panels.contains(&id) {
                layout.panels.push(id.clone());
            }
            if !visible {
                layout.panels.retain(|panel| panel != &id);
            }
            self.persist();
        }
    }
    pub fn load(&mut self, path: Option<PathBuf>) {
        self.path = path;
        if let Some(path) = &self.path {
            match layout_store::load(path, None) {
                Ok(saved) => {
                    self.current = saved.current.clone();
                    self.saved = saved;
                }
                Err(error) => self.message = format!("Layout restore failed: {error}"),
            }
        }
    }
    fn latest(&self) -> io::Result<SavedLayouts> {
        let Some(path) = &self.path else {
            return Ok(self.saved.clone());
        };
        layout_store::load(path, None)
    }

    fn save(&mut self, name: Option<&str>) -> io::Result<()> {
        let edit = |merged: &mut SavedLayouts| {
            if let Some(name) = name {
                let draft = self.editor.as_ref().expect("naming an open draft").draft();
                merged.save(name, draft)?;
            } else {
                merged.current = self.current.clone();
            }
            Ok(())
        };
        if let Some(path) = &self.path {
            self.saved = layout_store::update(path, None, edit)?;
        } else {
            edit(&mut self.saved).map_err(io::Error::other)?;
        }
        Ok(())
    }

    pub fn save_views(
        &mut self,
        views: pipewireao_gui::workspace::arrange::WfsViews,
        linked: pipewireao_gui::workspace::arrange::LinkedViews,
        removed: Option<pipewireao_gui::workspace::arrange::RemovedView>,
    ) {
        if removed.is_none() && self.saved.wfs_views == views && self.saved.linked_views == linked {
            return;
        }
        if let (Some(removed), Some(current)) = (&removed, &mut self.current) {
            removed.update_layout(current);
        }
        let update = |saved: &mut SavedLayouts| {
            if let Some(removed) = removed {
                for layout in saved.named.values_mut() {
                    removed.update_layout(layout);
                }
                if let Some(layout) = &mut saved.current {
                    removed.update_layout(layout);
                }
            }
            saved.wfs_views = views;
            saved.linked_views = linked;
            Ok(())
        };
        let Some(path) = &self.path else {
            let _ = update(&mut self.saved);
            return;
        };
        match layout_store::update(path, None, update) {
            Ok(saved) => self.saved = saved,
            Err(error) => self.message = format!("View settings save failed: {error}"),
        }
    }

    fn persist(&mut self) {
        self.message = match self.save(None) {
            Ok(()) if self.path.is_some() => "Layout saved locally".into(),
            Ok(()) => "Applied for this session; local state directory unavailable".into(),
            Err(error) => format!("Layout save failed: {error}"),
        };
    }
}

pub fn storage_path(config: Option<&Path>) -> Option<PathBuf> {
    let root = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state"))
        })?;
    let scope = config.map(|path| fs::canonicalize(path).unwrap_or_else(|_| path.to_owned()));
    let mut hash = 0xcbf29ce484222325u64;
    if let Some(path) = scope {
        for byte in path.as_os_str().as_encoded_bytes() {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3);
        }
    }
    Some(
        root.join("pipewireao-tui")
            .join(format!("layout-{hash:016x}.json")),
    )
}

pub fn restore(app: &mut App, path: Option<PathBuf>) {
    app.workspace.arrangement.load(path);
    let saved = &app.workspace.arrangement.saved;
    app.wfs.restore_views(&saved.wfs_views);
    app.mirrors.restore_views(&saved.linked_views);
    app.mirrors.restore_maps(&saved.mirror_maps);
    app.measurements.restore_views(&saved.linked_views);
    reconcile_arrangement(app);
    if app.target.is_some() {
        app.show_page(Page::Sessions);
    }
}

fn current_layout(app: &App, catalog: &[(LayoutPanel, Panel, String)]) -> PanelLayout {
    let mut layout = app
        .workspace
        .arrangement
        .current
        .clone()
        .unwrap_or_else(|| PanelLayout {
            template: Template::Auto,
            panels: crate::workspace::layout_panels(app)
                .iter()
                .filter_map(|panel| {
                    catalog
                        .iter()
                        .find(|(_, id, _)| id == panel)
                        .map(|(key, _, _)| key.clone())
                })
                .collect(),
        });
    layout.retain_available(|id| catalog.iter().any(|(key, _, _)| key == id));
    layout
}

pub fn begin(app: &mut App) {
    let layout = current_layout(app, &layout_catalog(app));
    app.workspace.arrangement.editor = Some(Arrange::new(layout));
}

/// Capture presentation only, even when a shape or transaction draft exists.
pub fn save_workspace(app: &mut App) {
    let Some(path) = &app.workspace.arrangement.path else {
        app.status = "Workspace storage is unavailable".into();
        return;
    };
    let catalog = layout_catalog(app);
    let current = current_layout(app, &catalog);
    let result = layout_store::update(path, None, |saved| {
        saved.mirror_maps = catalog
            .iter()
            .filter_map(|(id, panel, _)| {
                let (LayoutPanel::Tab(tab), Panel::Mirror(index)) = (id, panel) else {
                    return None;
                };
                if app.mirrors.is_copy(*index) {
                    return None;
                }
                let map = app.mirrors.display(*index);
                Some(pipewireao_gui::workspace::arrange::MirrorMap {
                    tab: tab.clone(),
                    presentation: map.presentation.clone(),
                    compact: matches!(map.scale, crate::view::MapScale::Compact),
                })
            })
            .collect();
        saved.current = Some(current);
        for (&view, (panel, chart)) in &app.profile_panels {
            saved
                .profiles
                .insert(view, panel.save_display(chart.window));
        }
        saved.wfs_views = app.wfs.saved_views();
        saved.linked_views = app.linked_view_settings();
        Ok(())
    });
    app.status = match result {
        Ok(saved) => {
            app.workspace.arrangement.saved = saved;
            "Workspace saved locally".into()
        }
        Err(error) => format!("Workspace save failed: {error}"),
    };
}

pub fn key(app: &mut App, key: KeyCode) {
    let catalog = layout_catalog(app);
    let state = &mut app.workspace.arrangement;
    if let Some(mut picker) = state.picker.take() {
        match key {
            KeyCode::Esc => {}
            KeyCode::Enter if !picker.empty() => {
                let editor = state.editor.as_mut().unwrap();
                let available = |id: &LayoutPanel| catalog.iter().any(|(key, _, _)| key == id);
                match picker.finish() {
                    Some(LayoutChoice::Load(mut layout)) => {
                        let original = layout.panels.len();
                        layout.retain_available(available);
                        state.message = format!(
                            "Loaded into preview. {} unavailable panels skipped. Enter applies",
                            original - layout.panels.len()
                        );
                        editor.set_layout(layout);
                    }
                    Some(LayoutChoice::Template(template)) => editor.set_template(template),
                    Some(LayoutChoice::Add(panel)) if available(&panel) => editor.add(panel),
                    Some(LayoutChoice::Add(_)) => state.message = "Panel unavailable".into(),
                    None => {}
                }
            }
            key => {
                picker.key(key);
                state.picker = Some(picker);
            }
        }
        return;
    }
    if let Some(mut input) = state.name.take() {
        match key {
            KeyCode::Esc => {}
            KeyCode::Enter => {
                state.message = match state.save(Some(input.text())) {
                    Ok(()) if state.path.is_some() => "Named layout saved".into(),
                    Ok(()) => "Named layout saved for this session".into(),
                    Err(error) => {
                        state.name = Some(input);
                        format!("Layout save failed: {error}")
                    }
                };
            }
            key => {
                input.key(
                    key,
                    pipewireao_gui::workspace::arrange::MAX_LAYOUT_NAME_BYTES,
                );
                state.name = Some(input);
            }
        }
        return;
    }
    let editor = state.editor.as_mut().unwrap();
    match key {
        KeyCode::Esc => {
            if !editor.cancel_placement() {
                state.editor = None;
            }
        }
        KeyCode::Enter => {
            state.current = state.editor.take().map(Arrange::into_layout);
            state.persist();
        }
        KeyCode::Char(' ') => editor.place(),
        KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down => {
            let available = state.preview_columns.max(1);
            let columns = editor
                .draft()
                .template
                .columns(editor.draft().panels.len())
                .min(available)
                .max(1);
            if available < editor.draft().template.columns(editor.draft().panels.len()) {
                let target = match key {
                    KeyCode::Left => editor.cursor().saturating_sub(1),
                    KeyCode::Right => editor.cursor().saturating_add(1),
                    KeyCode::Up => editor.cursor().saturating_sub(columns),
                    _ => editor.cursor().saturating_add(columns),
                };
                editor.select(target);
            } else {
                editor.move_slot(match key {
                    KeyCode::Left => Direction::Left,
                    KeyCode::Right => Direction::Right,
                    KeyCode::Up => Direction::Up,
                    _ => Direction::Down,
                });
            }
        }
        KeyCode::Char('t') => {
            let current = editor.draft().template;
            state.picker = Some(Picker::new(
                "Template".into(),
                Template::GRIDS
                    .into_iter()
                    .map(|t| (LayoutChoice::Template(t), t.label().into(), t == current)),
            ));
        }
        KeyCode::Char('+') => {
            let available = catalog
                .into_iter()
                .filter(|(id, _, _)| !editor.draft().panels.contains(id))
                .map(|(id, _, title)| (LayoutChoice::Add(id), title, false));
            let picker = Picker::new("Add panel".into(), available);
            if picker.empty() {
                state.message = "All available panels are already in this layout".into();
            } else {
                state.picker = Some(picker);
            }
        }
        KeyCode::Delete | KeyCode::Char('-') => editor.remove(),
        KeyCode::Char('s') => state.name = Some(TextInput::default()),
        KeyCode::Char('l') => {
            match state.latest() {
                Ok(latest) => state.saved.named = latest.named,
                Err(error) => {
                    state.message = format!("Layout load failed: {error}");
                    return;
                }
            }
            let mut choices: Vec<_> = app
                .mirrors
                .document()
                .into_iter()
                .flat_map(|doc| doc.layout_presets())
                .map(|preset| (format!("Preset · {}", preset.name), preset.layout()))
                .filter(|(_, layout)| {
                    layout
                        .panels
                        .iter()
                        .all(|id| catalog.iter().any(|(key, _, _)| key == id))
                })
                .collect();
            choices.extend(
                state
                    .saved
                    .named
                    .iter()
                    .map(|(name, layout)| (format!("Saved · {name}"), layout.clone())),
            );
            if choices.is_empty() {
                state.message = "No layouts available".into();
            } else {
                state.picker = Some(Picker::new(
                    "Load layout".into(),
                    choices
                        .into_iter()
                        .map(|(label, layout)| (LayoutChoice::Load(layout), label, false)),
                ));
            }
        }
        KeyCode::Char('r') => {
            state.current = None;
            state.editor = None;
            state.persist();
        }
        _ => {}
    }
    app.status = state.message.clone();
    if key == KeyCode::Enter {
        reconcile_arrangement(app);
    }
}

pub fn draw(frame: &mut Frame<'_>, app: &mut App) {
    let catalog = layout_catalog(app);
    let state = &mut app.workspace.arrangement;
    let Some(editor) = &state.editor else {
        return;
    };
    let area = frame.area();
    frame.render_widget(Clear, area);
    if let Some(picker) = &mut state.picker {
        let [choices, footer] =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(area);
        picker.draw(frame, choices);
        crate::view::draw_footer(frame, footer, app);
        return;
    }
    let block = Block::bordered().title("Arrange layout… · local workspace");
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let [heading, preview, controls, names] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Fill(1),
        Constraint::Length(4),
        Constraint::Length(3),
    ])
    .areas(inner);
    frame.render_widget(
        Paragraph::new(vec![
            Line::raw(format!(
                "[t] Template ▾  {}",
                editor.draft().template.label()
            )),
            Line::raw("[↑↓←→] Slot  [Space] Pick/place  [F1] Help"),
        ]),
        heading,
    );
    let cells = cells(
        preview,
        editor.draft().panels.len(),
        editor.draft().template,
    );
    // Borders consume two rows. Switch to a scrolling list before they
    // obscure panel names, preserving the same slot order and selection.
    let compact = cells.iter().any(|area| area.height < 3);
    state.preview_columns = if compact {
        1
    } else {
        available_columns(preview)
    };
    let first = editor
        .cursor()
        .saturating_add(1)
        .saturating_sub(usize::from(preview.height));
    let mut offscreen_source = None;
    for (index, (id, area)) in editor.draft().panels.iter().zip(cells).enumerate() {
        let title = catalog
            .iter()
            .find(|(key, _, _)| key == id)
            .map(|(_, _, label)| label.as_str())
            .unwrap_or("Unavailable panel");
        let marker = if editor.picked() == Some(index) {
            " [source]"
        } else {
            ""
        };
        let style = if editor.cursor() == index {
            Style::new().light_blue()
        } else {
            Style::new()
        };
        if compact {
            if let Some(row) = index
                .checked_sub(first)
                .filter(|&row| row < usize::from(preview.height))
            {
                let cursor = if editor.cursor() == index { "▶" } else { " " };
                frame.render_widget(
                    Line::styled(format!("{cursor} {}{marker} {title}", index + 1), style),
                    Rect::new(preview.x, preview.y + row as u16, preview.width, 1),
                );
            } else if editor.picked() == Some(index) {
                offscreen_source = Some(Line::raw(format!("{}{} {title}", index + 1, marker)));
            }
            continue;
        }
        frame.render_widget(
            Paragraph::new(title).block(
                Block::bordered()
                    .title(format!("Slot {}{marker}", index + 1))
                    .style(style),
            ),
            area,
        );
    }
    frame.render_widget(
        Paragraph::new(vec![
            Line::raw("[+] Add panel ▾  [-/Del] Remove"),
            Line::raw("[s] Save  [l] Load layout ▾"),
            Line::raw("[Enter] Apply  [Esc] Cancel  [r] Automatic"),
            Line::raw(state.message.as_str()),
        ]),
        controls,
    );
    if let Some(input) = &state.name {
        input.draw(frame, names, "Save named layout: ", Style::new());
    } else if let Some(source) = offscreen_source {
        frame.render_widget(source, names);
    } else {
        frame.render_widget(
            Paragraph::new(vec![Line::raw(format!(
                "Saved: {}",
                state
                    .saved
                    .named
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ))]),
            names,
        );
    }
}

fn available_columns(area: Rect) -> usize {
    usize::from((area.width / 42).max(1))
}

pub fn cells(area: Rect, count: usize, template: Template) -> Vec<Rect> {
    if count == 0 {
        return Vec::new();
    }
    let available = available_columns(area);
    if template == Template::MainAndSidebar && available >= 2 && count > 1 {
        let [main, side] =
            Layout::horizontal([Constraint::Ratio(2, 3), Constraint::Ratio(1, 3)]).areas(area);
        return std::iter::once(main)
            .chain(
                Layout::vertical(vec![Constraint::Fill(1); count - 1])
                    .split(side)
                    .iter()
                    .copied(),
            )
            .collect();
    }
    let columns = template.columns(count).min(available).max(1).min(count);
    let rows = Layout::vertical(vec![Constraint::Fill(1); count.div_ceil(columns)]).split(area);
    rows.iter()
        .enumerate()
        .flat_map(|(index, &row)| {
            Layout::horizontal(vec![
                Constraint::Fill(1);
                columns.min(count - index * columns)
            ])
            .split(row)
            .to_vec()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pipewireao_gui::workspace::arrange::MAX_LAYOUT_BYTES;

    fn write(path: &Path, saved: &SavedLayouts) -> io::Result<()> {
        fs::write(path, serde_json::to_vec(saved)?)
    }

    #[test]
    fn saves_and_restores_current_and_named_layouts() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("layouts.json");
        let layout = PanelLayout {
            template: Template::ThreeColumns,
            panels: vec![LayoutPanel::RequestHistory],
        };
        let mut saved = SavedLayouts::default();
        saved.current = Some(layout.clone());
        saved.save("Night shift", &layout).unwrap();
        write(&path, &saved).unwrap();
        let mut state = Arrangement::default();
        state.load(Some(path));
        assert_eq!(state.current.unwrap().template, Template::ThreeColumns);
        assert_eq!(state.saved.named["Night shift"].panels, layout.panels);
    }
    #[test]
    fn observing_preset_previews_without_replacing_a_saved_layout_of_the_same_name() {
        let config = format!(
            "{}\nlayout_preset: [{{name: Observing, template: two_columns, views: [mean-slopes]}}]",
            include_str!("../../../config/xy-plot.example.yaml")
        );
        let doc =
            pipewireao_gui::operator_view::parse_and_validate(&config, crate::VIEW_LIMITS).unwrap();
        let preset = doc.layout_presets()[0].layout();
        let mut app = App::new(None, None);
        app.measurements = crate::measurements::Measurements::new(Some(&doc));
        app.mirrors = crate::mirrors::Mirrors::new(Some(doc));
        let saved = PanelLayout {
            template: Template::Auto,
            panels: vec![LayoutPanel::RequestHistory],
        };
        begin(&mut app);
        app.workspace
            .arrangement
            .saved
            .save("Observing", &saved)
            .unwrap();
        key(&mut app, KeyCode::Char('l'));
        key(&mut app, KeyCode::Down);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(90, 24)).unwrap();
        let screen: String = terminal
            .draw(|frame| draw(frame, &mut app))
            .unwrap()
            .buffer
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(screen.contains("Preset · Observing"));
        assert!(screen.contains("Saved · Observing"));
        key(&mut app, KeyCode::Enter);
        assert_eq!(
            app.workspace.arrangement.editor.as_ref().unwrap().draft(),
            &saved
        );
        key(&mut app, KeyCode::Char('l'));
        key(&mut app, KeyCode::Esc);
        assert_eq!(
            app.workspace.arrangement.editor.as_ref().unwrap().draft(),
            &saved
        );
        key(&mut app, KeyCode::Char('l'));
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Up);
        key(&mut app, KeyCode::Enter);
        assert_eq!(
            app.workspace.arrangement.editor.as_ref().unwrap().draft(),
            &preset
        );
        key(&mut app, KeyCode::Esc);
        assert!(app.workspace.arrangement.current.is_none());
        begin(&mut app);
        key(&mut app, KeyCode::Char('l'));
        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::Enter);
        assert_eq!(app.workspace.arrangement.current.as_ref(), Some(&preset));
        assert_eq!(app.workspace.arrangement.saved.named["Observing"], saved);
    }

    #[test]
    fn arrange_filters_available_panels_without_touching_the_active_layout() {
        let mut app = App::new(None, None);
        begin(&mut app);
        let draft = |app: &App| {
            app.workspace
                .arrangement
                .editor
                .as_ref()
                .unwrap()
                .draft()
                .clone()
        };
        let original = draft(&app);
        for key in "+graph".chars().map(KeyCode::Char) {
            app.key(key);
        }
        assert_eq!(draft(&app), original);
        app.key(KeyCode::Enter);
        assert!(draft(&app).panels.contains(&LayoutPanel::Tab(
            pipewireao_gui::workspace::PanelTab::Graph
        )));
        assert_eq!(draft(&app).panels.len(), original.panels.len() + 1);
        app.key(KeyCode::Esc);
        assert!(app.workspace.arrangement.current.is_none());
    }

    #[test]
    fn profile_window_follows_workspace_save_without_starting_observation() {
        use pipewireao_gui::profiling::{LatencyWindow, ProfileView};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.json");
        let mut app = App::new(None, None);
        app.workspace.arrangement.path = Some(path.clone());
        let (view, chart, _) = app.profile_for(ProfileView::Overview);
        chart.window = LatencyWindow::SixtySeconds;
        view.compare = true;
        save_workspace(&mut app);
        let mut restarted = App::new(None, None);
        restore(&mut restarted, Some(path));
        let (view, chart, graph) = restarted.profile_for(ProfileView::Overview);
        assert!(view.compare);
        assert_eq!(chart.window, LatencyWindow::SixtySeconds);
        assert!(graph.profile.is_none());
    }

    #[test]
    fn keyboard_preview_cancel_apply_save_and_restore() {
        use pipewireao_gui::workspace::PanelTab;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("layout.json");
        let mut app = App::new(None, None);
        let initial = PanelLayout {
            template: Template::TwoColumns,
            panels: vec![
                LayoutPanel::Tab(PanelTab::RtcSession),
                LayoutPanel::Tab(PanelTab::Graph),
            ],
        };
        app.workspace.arrangement.current = Some(initial.clone());
        app.workspace.arrangement.path = Some(path.clone());
        begin(&mut app);
        let page = app.page;
        assert!(!app.key(KeyCode::Char('q')));
        app.key(KeyCode::Char('a'));
        app.key(KeyCode::Char('u'));
        assert!(app.page == page);
        assert!(app.rtc.snapshot_ref().pending.is_none());
        key(&mut app, KeyCode::Char(' '));
        key(&mut app, KeyCode::Right);
        key(&mut app, KeyCode::Char(' '));
        assert_eq!(
            app.workspace
                .arrangement
                .editor
                .as_ref()
                .unwrap()
                .draft()
                .panels[0],
            initial.panels[1]
        );
        key(&mut app, KeyCode::Esc);
        assert_eq!(
            app.workspace.arrangement.current.as_ref().unwrap(),
            &initial
        );
        assert!(!path.exists());
        begin(&mut app);
        key(&mut app, KeyCode::Char('t'));
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::Char('s'));
        key(&mut app, KeyCode::Char('A'));
        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::Enter);
        let mut restarted = Arrangement::default();
        restarted.load(Some(path.clone()));
        assert_eq!(
            restarted.current.as_ref().unwrap().template,
            Template::ThreeColumns
        );
        let saved = layout_store::load(&path, None).unwrap();
        assert_eq!(
            saved.current.as_ref().unwrap().template,
            Template::ThreeColumns
        );
        assert_eq!(saved.named["A"].template, Template::ThreeColumns);
        app.workspace
            .arrangement
            .set_visibility(LayoutPanel::Tab(PanelTab::Graph), false);
        assert!(
            !crate::workspace::visible_panels(&app, 10).contains(&crate::workspace::Panel::Graph)
        );
        begin(&mut app);
        key(&mut app, KeyCode::Char('l'));
        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::Enter);
        assert_eq!(
            app.workspace
                .arrangement
                .current
                .as_ref()
                .unwrap()
                .panels
                .len(),
            2
        );
    }
    #[test]
    fn keyboard_help_preserves_arrange_pick_draft_name_and_focus() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new(None, None);
        let mut terminal = Terminal::new(TestBackend::new(54, 16)).unwrap();
        let mut screen = |app: &mut App| -> String {
            terminal
                .draw(|frame| {
                    crate::view::draw(frame, app);
                })
                .unwrap()
                .buffer
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect()
        };
        app.key(KeyCode::F(2));
        assert!(app.workspace.focused);
        app.key(KeyCode::Char('A'));
        app.key(KeyCode::Char('t'));
        assert!(screen(&mut app).contains("Three columns"));
        app.key(KeyCode::Esc);
        assert!(screen(&mut app).contains("[F1] Help"));
        let draft = |app: &App| {
            app.workspace
                .arrangement
                .editor
                .as_ref()
                .unwrap()
                .draft()
                .clone()
        };
        let initial = draft(&app);
        app.key(KeyCode::Char(' '));
        app.key(KeyCode::F(1));
        let help = screen(&mut app);
        assert!(help.contains("Keyboard shortcuts"));
        assert!(help.contains("[Esc]  Cancel pick"));
        assert!(help.contains("[Home/End] First/Last"));
        app.key(KeyCode::Char('t'));
        app.key(KeyCode::End);
        assert!(screen(&mut app).contains("Return to automatic layout"));
        app.key(KeyCode::Home);
        app.key(KeyCode::Esc);
        assert_eq!(draft(&app), initial);
        assert!(
            app.workspace
                .arrangement
                .editor
                .as_ref()
                .unwrap()
                .picked()
                .is_some()
        );
        app.key(KeyCode::Esc);
        assert!(
            app.workspace
                .arrangement
                .editor
                .as_ref()
                .unwrap()
                .picked()
                .is_none()
        );

        app.key(KeyCode::Char('s'));
        for character in "Night shift".chars() {
            app.key(KeyCode::Char(character));
        }
        app.key(KeyCode::F(1));
        let help = screen(&mut app);
        assert!(help.contains("[Enter]  Save named layout"));
        assert!(help.contains("Erase text"));
        app.key(KeyCode::Backspace);
        app.key(KeyCode::F(1));
        assert_eq!(
            app.workspace.arrangement.name.as_ref().unwrap().text(),
            "Night shift"
        );
        app.key(KeyCode::Esc);
        app.key(KeyCode::Esc);
        assert!(!app.workspace.arrangement.editing());
        assert!(app.workspace.focused);
    }

    #[test]
    fn unreadable_catalog_survives_apply_visibility_and_named_save() {
        use pipewireao_gui::workspace::PanelTab;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("layouts.json");
        let future = br#"{"version":2,"current":null,"named":{"Observer":{"template":"Auto","panels":["RequestHistory"]}}}"#;
        for data in [
            future.as_slice(),
            b"bad json",
            &vec![b' '; MAX_LAYOUT_BYTES + 1],
            &[0xff],
        ] {
            fs::write(&path, data).unwrap();
            let mut app = App::new(None, None);
            restore(&mut app, Some(path.clone()));
            assert!(app.workspace.arrangement.current.is_none());
            assert!(app.workspace.arrangement.message.contains("failed"));
            begin(&mut app);
            key(&mut app, KeyCode::Enter);
            assert!(fs::read(&path).unwrap() == data);
            assert!(app.status.contains("failed"));
            app.workspace
                .arrangement
                .set_visibility(LayoutPanel::Tab(PanelTab::Graph), true);
            assert!(fs::read(&path).unwrap() == data);
            begin(&mut app);
            for keycode in [KeyCode::Char('s'), KeyCode::Char('A'), KeyCode::Enter] {
                key(&mut app, keycode);
            }
            let state = &app.workspace.arrangement;
            assert!(state.message.contains("failed"));
            assert!(state.editing());
            assert!(!state.saved.named.contains_key("A"));
            assert!(fs::read(&path).unwrap() == data);
        }
    }

    #[test]
    fn layout_writes_merge_the_latest_catalog_and_failures_leave_the_draft_retryable() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("layouts.json");
        let mut app = App::new(None, None);
        restore(&mut app, Some(path.clone()));
        begin(&mut app);
        let elsewhere = PanelLayout {
            template: Template::ThreeColumns,
            panels: vec![LayoutPanel::RequestHistory],
        };
        let mut other = SavedLayouts::default();
        other.current = Some(elsewhere.clone());
        other.save("Other", &elsewhere).unwrap();
        write(&path, &other).unwrap();
        for code in [KeyCode::Char('s'), KeyCode::Char('A'), KeyCode::Enter] {
            key(&mut app, code);
        }
        let mut latest = layout_store::load(&path, None).unwrap();
        assert_eq!(latest.current, other.current);
        assert_eq!(latest.named["Other"], elsewhere);
        assert_ne!(latest.named["A"], elsewhere);
        latest.save("New", &elsewhere).unwrap();
        write(&path, &latest).unwrap();
        key(&mut app, KeyCode::Enter);
        let saved = layout_store::load(&path, None).unwrap();
        assert_eq!(saved.named, latest.named);
        assert_eq!(saved.current.as_ref(), Some(&saved.named["A"]));

        // A stale PID-based temporary belongs to another writer.
        let collision = path.with_extension(format!("{}.tmp", std::process::id()));
        fs::write(&collision, b"another writer").unwrap();
        let original = fs::read(&path).unwrap();
        app.workspace.arrangement.save(None).unwrap();
        assert_eq!(fs::read(&collision).unwrap(), b"another writer");
        assert_eq!(fs::read(&path).unwrap(), original);

        // A file where a directory is required produces a real read error even as root.
        app.workspace.arrangement.path = Some(path.join("nested"));
        begin(&mut app);
        for code in [KeyCode::Char('s'), KeyCode::Char('B'), KeyCode::Enter] {
            key(&mut app, code);
        }
        assert!(app.workspace.arrangement.message.contains("failed"));
        assert!(!app.workspace.arrangement.saved.named.contains_key("B"));
        app.workspace.arrangement.path = Some(path.clone());
        key(&mut app, KeyCode::Enter);
        assert_eq!(
            layout_store::load(&path, None).unwrap().named["B"],
            saved.named["A"]
        );
    }

    #[test]
    fn applying_and_restoring_layout_reconciles_focus_and_chart_visibility() {
        use crate::{
            app::Page,
            measurements::tests::measurements,
            workspace::{Panel, focused_panel, visible_panels},
        };
        use pipewireao_gui::workspace::PanelTab;

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("layout.json");
        let mut app = App::new(None, None);
        app.measurements = measurements();
        assert!(app.measurements.panel_open(0));
        assert!(!app.measurements.panel_open(2));
        app.workspace.arrangement.load(Some(path.clone()));
        begin(&mut app);
        app.workspace
            .arrangement
            .editor
            .as_mut()
            .unwrap()
            .set_layout(PanelLayout {
                template: Template::Auto,
                panels: vec![LayoutPanel::Tab(PanelTab::View("closed".into()))],
            });
        key(&mut app, KeyCode::Enter);
        assert_eq!(visible_panels(&app, 1), [Panel::Chart(2)]);
        assert_eq!(focused_panel(&app), Some(Panel::Chart(2)));
        assert!(!app.measurements.panel_open(0));
        assert!(app.measurements.panel_open(2));

        let mut restarted = App::new(None, None);
        restarted.measurements = measurements();
        restore(&mut restarted, Some(path));
        assert_eq!(visible_panels(&restarted, 1), [Panel::Chart(2)]);
        assert!(!restarted.measurements.panel_open(0));
        assert!(restarted.measurements.panel_open(2));
        restarted.key(KeyCode::Char('c'));
        assert_eq!(visible_panels(&restarted, 1), [Panel::Session]);

        begin(&mut restarted);
        key(&mut restarted, KeyCode::Delete);
        key(&mut restarted, KeyCode::Enter);
        assert!(restarted.page == Page::Empty);
        assert!(visible_panels(&restarted, 1).is_empty());
    }
    #[test]
    fn narrow_templates_reflow_and_main_has_sidebar() {
        let narrow = cells(Rect::new(0, 0, 40, 36), 3, Template::ThreeColumns);
        assert!(narrow.iter().all(|area| area.width == 40));
        let wide = cells(Rect::new(0, 0, 126, 36), 3, Template::MainAndSidebar);
        assert_eq!(wide[0].height, 36);
        assert!(wide[0].width > wide[1].width);
        assert_eq!(wide[1].x, wide[2].x);
    }
}
