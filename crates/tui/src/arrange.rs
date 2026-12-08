//! Local presentation preferences. Arrangement never submits an RTC command.
use crate::{
    app::{App, Page},
    text_input::TextInput,
    workspace::{layout_catalog, reconcile_arrangement},
};
use crossterm::event::KeyCode;
use pipewireao_gui::workspace::arrange::{
    Arrange, Direction, Layout as PanelLayout, LayoutPanel, MAX_LAYOUT_BYTES, SavedLayouts,
    Template,
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Style, Stylize},
    text::Line,
    widgets::{Block, Clear, Paragraph},
};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

#[derive(Default)]
pub struct Arrangement {
    pub current: Option<PanelLayout>,
    saved: SavedLayouts,
    path: Option<PathBuf>,
    editor: Option<Arrange>,
    catalog_cursor: usize,
    loading: Option<LayoutPicker>,
    pub terminal_width: u16,
    name: Option<TextInput>,
    message: String,
}

struct LayoutPicker {
    selected: usize,
    choices: Vec<(String, PanelLayout)>,
}

impl Arrangement {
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
        if self.loading.is_some() {
            return vec![
                ("↑↓", "Choose layout"),
                ("Enter", "Load into preview"),
                ("Esc", "Return to Arrange"),
            ];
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
            ("t", "Cycle template"),
            ("j / k", "Choose available panel"),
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
            match read(path) {
                Ok(saved) => {
                    self.current = saved.current.clone();
                    self.saved = saved;
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => self.message = format!("Layout restore failed: {error}"),
            }
        }
    }
    fn persist(&mut self) {
        if let Some(latest) = self.path.as_deref().and_then(|path| read(path).ok()) {
            self.saved.named = latest.named;
        }
        self.saved.current = self.current.clone();
        self.message = match self.path.as_ref().map(|path| write(path, &self.saved)) {
            Some(Ok(())) => "Layout saved locally".into(),
            Some(Err(error)) => format!("Layout save failed: {error}"),
            None => "Applied for this session; local state directory unavailable".into(),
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
    reconcile_arrangement(app);
    if app.target.is_some() {
        app.show_page(Page::Sessions);
    }
}

fn read(path: &Path) -> io::Result<SavedLayouts> {
    let mut text = String::new();
    fs::File::open(path)?
        .take(MAX_LAYOUT_BYTES as u64 + 1)
        .read_to_string(&mut text)?;
    SavedLayouts::decode(&text).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn write(path: &Path, saved: &SavedLayouts) -> io::Result<()> {
    let text = serde_json::to_vec(saved)?;
    if text.len() > MAX_LAYOUT_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Layout storage limit exceeded",
        ));
    }
    fs::create_dir_all(
        path.parent()
            .ok_or_else(|| io::Error::other("Missing state directory"))?,
    )?;
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)?;
        file.write_all(&text)?;
        file.sync_all()?;
        fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

pub fn begin(app: &mut App) {
    let catalog = layout_catalog(app);
    let mut layout = app
        .workspace
        .arrangement
        .current
        .clone()
        .unwrap_or_else(|| PanelLayout {
            template: Template::Auto,
            panels: crate::workspace::visible_panels(app, usize::MAX)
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
    app.workspace.arrangement.editor = Some(Arrange::new(layout));
}

pub fn key(app: &mut App, key: KeyCode) {
    let catalog = layout_catalog(app);
    let state = &mut app.workspace.arrangement;
    if let Some(mut picker) = state.loading.take() {
        match key {
            KeyCode::Esc => return,
            KeyCode::Up => picker.selected = picker.selected.saturating_sub(1),
            KeyCode::Down => picker.selected = (picker.selected + 1).min(picker.choices.len() - 1),
            KeyCode::Enter => {
                let (_, mut layout) = picker.choices.swap_remove(picker.selected);
                let original = layout.panels.len();
                layout.retain_available(|id| catalog.iter().any(|(key, _, _)| key == id));
                state.message = format!(
                    "Loaded into preview; {} unavailable panels skipped. Enter applies",
                    original - layout.panels.len()
                );
                state.editor.as_mut().unwrap().set_layout(layout);
                return;
            }
            _ => {}
        }
        state.loading = Some(picker);
        return;
    }
    if let Some(mut input) = state.name.take() {
        match key {
            KeyCode::Esc => {}
            KeyCode::Enter => {
                if let Some(latest) = state.path.as_deref().and_then(|path| read(path).ok()) {
                    state.saved = latest;
                }
                match state
                    .saved
                    .save(input.text(), state.editor.as_ref().unwrap().draft())
                {
                    Ok(()) => {
                        let result = state.path.as_deref().map(|path| write(path, &state.saved));
                        state.message = match result {
                            Some(Ok(())) => "Named layout saved".into(),
                            Some(Err(error)) => format!("Layout save failed: {error}"),
                            None => "Named layout saved for this session".into(),
                        };
                    }
                    Err(error) => state.message = error.into(),
                }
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
            let available = usize::from((state.terminal_width.saturating_sub(2) / 42).max(1));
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
            let next = Template::GRIDS
                .iter()
                .position(|template| *template == editor.draft().template)
                .map_or(0, |index| (index + 1) % Template::GRIDS.len());
            editor.set_template(Template::GRIDS[next]);
        }
        KeyCode::Char('j') => {
            state.catalog_cursor = (state.catalog_cursor + 1).min(catalog.len().saturating_sub(1))
        }
        KeyCode::Char('k') => state.catalog_cursor = state.catalog_cursor.saturating_sub(1),
        KeyCode::Char('+') => {
            if let Some((id, _, _)) = catalog.get(state.catalog_cursor) {
                editor.add(id.clone());
            }
        }
        KeyCode::Delete | KeyCode::Char('-') => editor.remove(),
        KeyCode::Char('s') => state.name = Some(TextInput::default()),
        KeyCode::Char('l') => {
            if let Some(latest) = state.path.as_deref().and_then(|path| read(path).ok()) {
                state.saved.named = latest.named;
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
                state.loading = Some(LayoutPicker {
                    selected: 0,
                    choices,
                });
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

pub fn draw(frame: &mut Frame<'_>, app: &App) {
    let state = &app.workspace.arrangement;
    let Some(editor) = &state.editor else {
        return;
    };
    let catalog = layout_catalog(app);
    let area = frame.area();
    frame.render_widget(Clear, area);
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
                "[t] Template · {}",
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
        frame.render_widget(
            Paragraph::new(title).block(
                Block::bordered()
                    .title(format!("Slot {}{marker}", index + 1))
                    .style(style),
            ),
            area,
        );
    }
    let available = catalog
        .get(state.catalog_cursor)
        .map(|(_, _, title)| title.as_str())
        .unwrap_or("None");
    frame.render_widget(
        Paragraph::new(vec![
            Line::raw(format!("[j/k] Panel · {available}")),
            Line::raw("[+] Add  [-/Del] Remove  [s] Save  [l] Load"),
            Line::raw("[Enter] Apply  [Esc] Cancel  [r] Automatic"),
            Line::raw(state.message.as_str()),
        ]),
        controls,
    );
    if let Some(picker) = &state.loading {
        let selected = picker.selected;
        let lines: Vec<_> = picker
            .choices
            .iter()
            .map(|(name, _)| name)
            .enumerate()
            .map(|(index, name)| {
                let line = Line::raw(format!(
                    "{} {name}",
                    if index == selected { "▶" } else { " " }
                ));
                if index == selected {
                    line.light_blue()
                } else {
                    line
                }
            })
            .collect();
        frame.render_widget(
            Paragraph::new(lines)
                .scroll((selected.saturating_sub(1) as u16, 0))
                .block(Block::bordered().title("Load layout · [F1] Help · [Esc] Back")),
            inner,
        );
    } else if let Some(input) = &state.name {
        input.draw(frame, names, "Save named layout: ", Style::new());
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

pub fn cells(area: Rect, count: usize, template: Template) -> Vec<Rect> {
    if count == 0 {
        return Vec::new();
    }
    let available = usize::from((area.width / 42).max(1));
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
            .draw(|frame| draw(frame, &app))
            .unwrap()
            .buffer
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(screen.contains("Preset · Observing"));
        assert!(screen.contains("▶ Saved · Observing"));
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
        let saved = read(&path).unwrap();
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
    fn corrupt_storage_does_not_apply_a_layout() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("layouts.json");
        fs::write(&path, "bad json").unwrap();
        let mut state = Arrangement::default();
        state.load(Some(path));
        assert!(state.current.is_none());
        assert!(state.message.contains("failed"));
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
