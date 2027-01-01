use super::Waterfall;
use crate::{
    app::App,
    settings::{Action, Row, Section, Settings},
};
use crossterm::event::KeyCode;
use pipewireao_gui::profiling::ProfileExport;
use pipewireao_gui::profiling::{HeatSetting, Inspection, Monitor, ProfileMode, ProfileSetting};
use ratatui::{Frame, layout::Rect};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Field {
    Collection,
    Export(ProfileExport),
    Counter(&'static str),
    Display(ProfileSetting),
}

pub(crate) type ProfileSettings = Settings<&'static str, Field, (), (usize, String)>;

fn sections(
    inspection: &Inspection,
    waterfall: &Waterfall,
    monitor: &Monitor,
    profile: Option<&super::Profile>,
) -> Vec<Section<&'static str, Field>> {
    let mut sections = vec![Section::new(
        "Workspace profiling",
        "Workspace profiling",
        vec![Row::choice(
            Field::Collection,
            "Collection",
            profile.map_or("Off", |p| p.mode.label()),
        )],
    )];
    for title in ProfileSetting::SECTIONS {
        let rows: Vec<_> = inspection
            .settings()
            .iter()
            .filter(|f| f.section() == title)
            .map(|&field| {
                if field.removes_line() {
                    return Row::new(Field::Display(field), field.label(), "Remove");
                }
                let (i, choices) = field.choices(inspection, waterfall.window, monitor, profile);
                if field.checkbox() {
                    return Row::toggle(Field::Display(field), field.label(), i != 0);
                }
                let label = field.label();
                let field = Field::Display(field);
                match choices.get(i) {
                    Some(value) if choices.len() > 1 => Row::choice(field, label, value),
                    Some(value) => Row::read_only(field, label, value),
                    None => Row::read_only(field, label, "Waiting for source"),
                }
            })
            .collect();
        if !rows.is_empty() {
            sections.push(Section::new(title, title, rows));
        }
    }
    let exports: Vec<_> = ProfileExport::ALL
        .into_iter()
        .filter(|e| e.available(inspection, monitor))
        .map(|e| Row::new(Field::Export(e), format!("{} path", e.label()), ""))
        .collect();
    if !exports.is_empty() {
        sections.push(Section::new("Export", "Export", exports));
    }
    if let Some(p) = profile {
        let counters: Vec<_> = p
            .collection_counters()
            .map(|(label, n, _)| Row::read_only(Field::Counter(label), label, n.to_string()))
            .collect();
        if !counters.is_empty() {
            sections.push(Section::new(
                "Profile data quality",
                "Profile data quality",
                counters,
            ));
        }
    }
    sections
}

impl App {
    pub fn draw_profile_settings(&mut self, frame: &mut Frame<'_>, area: Rect) -> Rect {
        let (inspection, waterfall, snapshot) = self.profile_controls();
        let monitor = inspection
            .data(snapshot)
            .map_or(snapshot.monitor.as_ref(), |(_, _, m)| m);
        let title = inspection.view.title();
        let profile = inspection.data(snapshot).map(|(p, _, _)| p);
        let rows = sections(inspection, waterfall, monitor, profile);
        self.profile_settings
            .as_mut()
            .unwrap()
            .draw(frame, area, title, rows, "")
    }

    pub fn profile_settings_key(&mut self, key: KeyCode) -> bool {
        let Some(mut sidebar) = self.profile_settings.take() else {
            return false;
        };
        if !sidebar.entering_text() && matches!(key, KeyCode::Esc | KeyCode::Char('s')) {
            self.focus_content();
            return true;
        }
        let handled = sidebar.handles(key);
        if handled {
            let (inspection, waterfall, snapshot) = self.profile_controls();
            let monitor = inspection
                .data(snapshot)
                .map_or(snapshot.monitor.as_ref(), |(_, _, m)| m);
            let profile = inspection.data(snapshot).map(|(p, _, _)| p);
            let mode = profile.map(|p| p.mode);
            match sidebar.key(key, || sections(inspection, waterfall, monitor, profile)) {
                Some(Action::Activate(row)) => match row.field {
                    Field::Counter(_) => {}
                    Field::Export(_) => sidebar.begin_text_edit(row, (), 4096),
                    Field::Collection => sidebar.begin_choices(
                        row,
                        std::iter::once(None)
                            .chain(ProfileMode::ALL.map(Some))
                            .enumerate()
                            .map(|(i, m)| {
                                (
                                    (i, String::new()),
                                    m.map_or("Off", ProfileMode::label).to_owned(),
                                    mode == m,
                                )
                            }),
                    ),
                    Field::Display(field) if field.removes_line() => {
                        if let ProfileSetting::Heat(HeatSetting::RemoveTrace(i)) = field {
                            if i < waterfall.heat_focus {
                                waterfall.heat_focus -= 1;
                            }
                            waterfall.heat.clear();
                        }
                        field.apply(0, "", inspection, &mut waterfall.window);
                    }
                    Field::Display(field) if field.checkbox() => {
                        let (i, _) = field.choices(inspection, waterfall.window, monitor, profile);
                        field.apply(usize::from(i == 0), "", inspection, &mut waterfall.window);
                    }
                    Field::Display(field) => {
                        let (selected, choices) =
                            field.choices(inspection, waterfall.window, monitor, profile);
                        sidebar.begin_choices(
                            row,
                            choices
                                .into_iter()
                                .enumerate()
                                .skip(usize::from(field.adds_line()))
                                .map(|(i, label)| ((i, label.clone()), label, i == selected)),
                        );
                    }
                },
                Some(Action::Apply(edit)) => {
                    if let Field::Export(export) = edit.field {
                        let path = edit.text.text().trim();
                        let result = export.text(inspection, monitor).and_then(|text| {
                            use std::io::Write;
                            std::fs::File::create_new(path)
                                .and_then(|mut f| f.write_all(text.as_bytes()))
                                .map_err(|e| e.to_string())
                        });
                        match result {
                            Ok(()) => self.status = format!("Saved {path}"),
                            Err(e) => sidebar.reject(edit, e),
                        }
                    }
                }
                Some(Action::Choose(Field::Collection, (index, _))) => {
                    let selected = index.checked_sub(1).map(|i| ProfileMode::ALL[i]);
                    if mode != selected
                        && snapshot.connection_status
                            == pipewireao_gui::client::ConnectionStatus::Connected
                    {
                        self.set_collection(selected);
                    }
                }
                Some(Action::Choose(Field::Display(field), (index, name))) => {
                    field.apply(index, &name, inspection, &mut waterfall.window);
                    if field == ProfileSetting::Heat(HeatSetting::AddTrace) {
                        waterfall.heat_focus = inspection.heat.trace_count().saturating_sub(1);
                    }
                    if matches!(field, ProfileSetting::Trace | ProfileSetting::Source) {
                        *waterfall = Waterfall::default();
                    }
                }
                _ => {}
            }
        }
        self.profile_settings = Some(sidebar);
        handled
    }
}
