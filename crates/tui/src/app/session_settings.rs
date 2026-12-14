use pipewireao_gui::{
    client::{
        FloatStorage, ObservedPropertyValue, PropertyRole, PropertyShape, PropertyValue,
        PropertyVisibility, SourceControlSnapshot,
    },
    configuration::{CatalogPage, catalog_list_arguments},
    property_editor::{PropertyTree, RtcScalarProposal, property_display_name, property_tree},
    workspace::PanelTab,
};
use pipewireao_gui_native::configuration_service::{ConfigurationService, ServiceError};
use ratatui::{
    Frame,
    layout::{Position, Rect},
};

use super::*;
use crate::settings::{Action, Row, Section, Settings};

#[derive(Clone, PartialEq, Eq, Hash)]
enum Group {
    Scalars,
    Category(String),
    Artifacts,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Field {
    Graph,
    Visibility,
    Reload,
    Property(PropertyKey),
    CatalogRefresh,
    CatalogNext,
    CatalogItem(usize),
    Status,
}

enum Choice {
    Graph(String),
    Visibility(usize),
    Scalar(std::rc::Rc<RtcScalarProposal>, String),
}

pub(super) struct SessionSettings {
    tree: Settings<Group, Field, RtcScalarProposal, Choice>,
    graph: usize,
    visibility: usize,
    reload: bool,
    submission: Option<Submission>,
    catalog: Catalog,
}

#[derive(Default)]
struct Catalog {
    service: Option<ConfigurationService>,
    requested: bool,
    pending: Option<u64>,
    page: CatalogPage,
    status: String,
}

impl Catalog {
    fn request(&mut self, after: Option<u64>) -> Result<(), String> {
        self.requested = true;
        if self.service.is_none() {
            self.service = Some(ConfigurationService::configured()?);
        }
        self.service
            .as_mut()
            .expect("configuration service")
            .request("list", catalog_list_arguments(after))?;
        self.pending = Some(after.unwrap_or(0));
        Ok(())
    }

    fn poll(&mut self) -> bool {
        let Some(result) = self.service.as_mut().and_then(ConfigurationService::poll) else {
            return false;
        };
        let after = self.pending.take();
        let page = match result {
            Ok(value) => CatalogPage::decode(value, after),
            Err(ServiceError::Rejected(error)) => Err(error),
            Err(ServiceError::Unavailable(error)) => {
                self.service = None;
                Err(error)
            }
        };
        match page {
            Ok(page) => {
                self.page = page;
                self.status.clear();
            }
            Err(error) => self.status = error,
        }
        true
    }

    fn section(&self) -> Section<Group, Field> {
        let loading = self.pending.is_some();
        let row = if loading { Row::read_only } else { Row::new };
        let mut rows = vec![row(Field::CatalogRefresh, "Refresh catalog", "")];
        if self.page.next_after_sequence.is_some() {
            rows.push(row(Field::CatalogNext, "Next artifacts", ""));
        }
        if loading || !self.status.is_empty() || self.page.items.is_empty() {
            let status = if loading || !self.requested {
                "Loading artifacts…"
            } else if !self.status.is_empty() {
                &self.status
            } else {
                "No artifacts in this catalog page."
            };
            rows.push(Row::read_only(Field::Status, status, ""));
        }
        rows.extend(self.page.items.iter().enumerate().map(|(index, artifact)| {
            Row::read_only(
                Field::CatalogItem(index),
                artifact.label(),
                artifact.scope_label(),
            )
        }));
        Section::new(Group::Artifacts, "Artifacts", rows)
    }
}

impl Default for SessionSettings {
    fn default() -> Self {
        let mut tree = Settings::default();
        tree.open([Group::Scalars]);
        Self {
            tree,
            graph: 0,
            visibility: 0,
            reload: true,
            submission: None,
            catalog: Catalog::default(),
        }
    }
}

impl SessionSettings {
    pub(super) fn entering_text(&self) -> bool {
        self.tree.entering_text()
    }

    pub(super) fn input_mode(&self) -> Option<crate::settings::InputMode> {
        self.tree.input_mode()
    }

    fn graph_name<'a>(&self, app: &'a App) -> Option<&'a str> {
        app.declared_graphs().get(self.graph).map(String::as_str)
    }

    fn can_edit(&self, app: &App) -> bool {
        let rtc = app.rtc.snapshot_ref();
        self.submission.is_none()
            && !app.session_work_pending()
            && app.edit.is_none()
            && app.write.is_none()
            && (rtc.pending.is_none() || background_read(rtc))
            && app.matches()
    }

    fn sections(&self, app: &App) -> Vec<Section<Group, Field>> {
        let visibility = PropertyVisibility::SELECTABLE[self.visibility];
        let mut scalars = if let Some(graph) = self.graph_name(app) {
            let selection = if app.declared_graphs().len() > 1 {
                Row::choice
            } else {
                Row::read_only
            };
            let can_edit = self.can_edit(app);
            let reload = if can_edit { Row::new } else { Row::read_only };
            let mut scalars = Section::new(
                Group::Scalars,
                "Scalar properties",
                vec![
                    selection(Field::Graph, "Graph", graph),
                    Row::choice(Field::Visibility, "Visibility", visibility.label()),
                    reload(Field::Reload, "Reload values", ""),
                ],
            );
            if let Some(controls) = rtc_graph_controls(app.graph.snapshot(), graph) {
                let rtc = app.rtc.snapshot_ref();
                let mut drafts = RtcPropertyDrafts::default();
                drafts.reconcile(graph, controls, rtc, can_edit);
                let projected = drafts.projected_controls(controls, rtc, can_edit);
                scalars.children =
                    property_groups(property_tree(&projected, visibility, ""), &projected);
            }
            scalars
        } else {
            Section::new(Group::Scalars, "Scalar properties", Vec::new())
        };
        let status = match self.graph_name(app) {
            None => Some("Connect to a session with declared graph controls."),
            Some(_) if !app.matches() => Some("Waiting for a verified RTC session."),
            Some(graph) if rtc_graph_controls(app.graph.snapshot(), graph).is_none() => {
                Some("Waiting for advertised graph properties.")
            }
            _ => None,
        };
        if let Some(status) = status {
            scalars.push(Row::read_only(Field::Status, status, ""));
        }
        vec![scalars, self.catalog.section()]
    }

    fn request_catalog(&mut self, after: Option<u64>) {
        if let Err(error) = self.catalog.request(after) {
            self.catalog.status = error;
        }
    }

    fn begin_property(
        &mut self,
        mut row: Row<Field>,
        key: &PropertyKey,
        app: &App,
    ) -> Result<(), String> {
        let graph = self.graph_name(app).ok_or("No RTC graph selected")?;
        let controls = rtc_graph_controls(app.graph.snapshot(), graph)
            .ok_or("Waiting for advertised graph properties")?;
        let proposal = RtcScalarProposal::new(graph, key, controls, app.rtc.snapshot_ref())?;
        row.value = proposal.observed.value_text();
        let info = controls
            .properties
            .iter()
            .find(|property| &property.info.key == key)
            .map(|property| &property.info)
            .expect("proposal has advertised metadata");
        let choices: Vec<(String, String)> = match &info.shape {
            PropertyShape::Boolean { .. } => {
                vec![("false".into(), "Off".into()), ("true".into(), "On".into())]
            }
            PropertyShape::Enumeration { choices, .. } => choices
                .iter()
                .map(|choice| (choice.value.to_string(), choice.label.clone()))
                .collect(),
            _ => {
                self.tree.begin_text_edit(row, proposal, usize::MAX);
                return Ok(());
            }
        };
        let observed = row.value.clone();
        let proposal = std::rc::Rc::new(proposal);
        self.tree.begin_choices(
            row,
            choices.into_iter().map(|(value, label)| {
                let selected = value == observed;
                (Choice::Scalar(proposal.clone(), value), label, selected)
            }),
        );
        Ok(())
    }

    fn stage(&mut self, proposal: &RtcScalarProposal, text: &str, app: &App) -> Result<(), String> {
        if !self.can_edit(app) {
            return Err(
                "Wait for the pending RTC request or reconnect to the selected session.".into(),
            );
        }
        let graph = self.graph_name(app).ok_or("No RTC graph selected")?;
        let controls = rtc_graph_controls(app.graph.snapshot(), graph)
            .ok_or("Waiting for advertised graph properties")?;
        let rtc = app.rtc.snapshot_ref();
        proposal.validate(graph, controls, rtc)?;
        if RtcScalar::parse(proposal.observed.type_name(), text)? == proposal.observed {
            return Ok(());
        }
        let mut drafts = RtcPropertyDrafts::default();
        drafts.reconcile(graph, controls, rtc, true);
        drafts.stage_text(&proposal.key, text, controls, rtc)?;
        self.submission = Some(Submission {
            graph: graph.into(),
            drafts,
            artifacts: Vec::new(),
            from_transaction: false,
        });
        Ok(())
    }

    fn activate(&mut self, row: Row<Field>, app: &App) {
        match row.field.clone() {
            Field::Graph => self.tree.begin_choices(
                row,
                app.declared_graphs()
                    .iter()
                    .enumerate()
                    .map(|(i, name)| (Choice::Graph(name.clone()), name.clone(), i == self.graph)),
            ),
            Field::Visibility => self.tree.begin_choices(
                row,
                PropertyVisibility::SELECTABLE
                    .iter()
                    .enumerate()
                    .map(|(i, value)| {
                        (
                            Choice::Visibility(i),
                            value.label().into(),
                            i == self.visibility,
                        )
                    }),
            ),
            Field::Reload => self.reload = true,
            Field::Property(property) => {
                if let Err(error) = self.begin_property(row, &property, app) {
                    self.tree.show_error(error);
                }
            }
            Field::CatalogRefresh => self.request_catalog(None),
            Field::CatalogNext => self.request_catalog(self.catalog.page.next_after_sequence),
            Field::CatalogItem(_) | Field::Status => {}
        }
    }

    fn poll(&mut self, app: &mut App) -> bool {
        let mut changed = self.catalog.poll();
        if !self.catalog.requested && self.tree.section_open(Group::Artifacts) {
            self.request_catalog(None);
            changed = true;
        }
        if !app.busy() && app.edit.is_none() && app.write.is_none() {
            if let Some(submission) = self.submission.take() {
                app.confirm(submission);
                return true;
            }
            if self.reload
                && app.matches()
                && let Some(graph) = self.graph_name(app)
            {
                let command = RtcCommand::Properties {
                    graph: graph.into(),
                };
                self.reload = false;
                if let Err(error) = app.submit_request(command, true) {
                    self.tree.show_error(error);
                }
                return true;
            }
        }
        changed
    }
}

fn property_groups(
    tree: PropertyTree,
    controls: &SourceControlSnapshot,
) -> Vec<Section<Group, Field>> {
    tree.children
        .into_iter()
        .map(|(name, child)| {
            let rows = child
                .entries
                .iter()
                .filter_map(|&index| {
                    let property = &controls.properties[index];
                    let info = &property.info;
                    if info.role != PropertyRole::Value {
                        return None;
                    }
                    let value = match (&property.observed, &info.shape) {
                        (
                            ObservedPropertyValue::Value(PropertyValue::Enumeration(value)),
                            PropertyShape::Enumeration { choices, .. },
                        ) => choices
                            .iter()
                            .find(|choice| choice.value == *value)
                            .map_or_else(|| "Unknown".into(), |choice| choice.label.clone()),
                        (ObservedPropertyValue::Value(PropertyValue::Boolean(value)), _) => {
                            if *value {
                                "On".into()
                            } else {
                                "Off".into()
                            }
                        }
                        (
                            ObservedPropertyValue::Value(PropertyValue::Float(value)),
                            PropertyShape::Float {
                                storage: FloatStorage::Float,
                                ..
                            },
                        ) => (*value as f32).to_string(),
                        (ObservedPropertyValue::Value(value), _) => value_text(value),
                        (ObservedPropertyValue::Unknown, _) => "Unobserved".into(),
                        (ObservedPropertyValue::Unavailable, _) => "Unavailable".into(),
                    };
                    let field = Field::Property(info.key.clone());
                    let label = property_display_name(info);
                    let row = if info.writable
                        && matches!(
                            info.shape,
                            PropertyShape::Boolean { .. } | PropertyShape::Enumeration { .. }
                        ) {
                        Row::choice(field, label, value)
                    } else if info.writable {
                        Row::new(field, label, value)
                    } else {
                        Row::read_only(field, label, value)
                    };
                    Some(row.keywords(format!(
                        "{} {}",
                        info.name,
                        info.description.as_deref().unwrap_or_default()
                    )))
                })
                .collect::<Vec<_>>();
            let children = property_groups(child, controls);
            let mut section = Section::new(Group::Category(name.clone()), name, rows);
            section.children = children;
            section
        })
        .filter(|section| !section.is_empty())
        .collect()
}

impl App {
    pub(super) fn poll_session_settings(&mut self) -> bool {
        let Some(mut settings) = self.session_settings.take() else {
            return false;
        };
        let changed = settings.poll(self);
        self.session_settings = Some(settings);
        changed
    }

    pub(super) fn session_settings_key(&mut self, key: KeyCode) -> bool {
        let Some(mut settings) = self.session_settings.take() else {
            return false;
        };
        if !settings.entering_text() && matches!(key, KeyCode::Esc | KeyCode::Char('s')) {
            return true;
        }
        let handled = settings.tree.handles(key);
        if handled {
            let sections = settings.sections(self);
            match settings.tree.key(key, || sections) {
                Some(Action::Activate(row)) => settings.activate(row, self),
                Some(Action::Choose(_, choice)) => match choice {
                    Choice::Graph(name) => {
                        if let Some(index) = self.declared_graphs().iter().position(|g| g == &name)
                        {
                            settings.graph = index;
                            settings.reload = true;
                        } else {
                            settings.tree.show_error("Graph unavailable");
                        }
                    }
                    Choice::Visibility(index) => settings.visibility = index,
                    Choice::Scalar(proposal, value) => {
                        if let Err(error) = settings.stage(&proposal, &value, self) {
                            settings.tree.show_error(error);
                        }
                    }
                },
                Some(Action::Apply(edit)) => {
                    if let Err(error) = settings.stage(&edit.token, edit.text.text(), self) {
                        settings.tree.reject(edit, error);
                    }
                }
                None => {}
            }
        }
        settings.poll(self);
        self.session_settings = Some(settings);
        handled
    }

    pub fn draw_session_settings(&mut self, frame: &mut Frame<'_>, area: Rect) -> Rect {
        let mut settings = self
            .session_settings
            .take()
            .expect("Session Settings are open");
        let sections = settings.sections(self);
        let list = settings
            .tree
            .draw(frame, area, &PanelTab::RtcSession.title(&[]), sections, "");
        self.session_settings = Some(settings);
        list
    }

    pub fn click_session_settings(&mut self, position: Position) -> bool {
        self.session_settings
            .as_mut()
            .is_some_and(|settings| settings.tree.click(position))
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader, Write},
        os::unix::{fs::PermissionsExt, net::UnixListener},
        time::Duration,
    };

    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn artifact_settings_load_and_page_the_owner_catalog() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("configuration.sock");
        let listener = UnixListener::bind(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let owner = std::thread::spawn(move || {
            for after in [0, 4] {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                let request: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(request["request"]["op"], "list");
                assert_eq!(
                    request["request"]["arguments"],
                    catalog_list_arguments(Some(after))
                );
                let result = if after == 0 {
                    json!({
                        "items": [{
                            "id": "calibration-4", "content_oid": "content", "commit_oid": "commit",
                            "object_format": "sha256", "sequence": 4,
                            "manifest": {"label": "Calibration", "scope": {"graph": "fixture", "parameter": "matrix"}}
                        }],
                        "next_after_sequence": 4
                    })
                } else {
                    json!({"items": []})
                };
                writeln!(stream, "{}", json!({
                    "protocol": "pipewireao.management/1", "id": request["id"], "ok": true, "result": result
                })).unwrap();
            }
        });
        let mut app = App::new(None, None);
        let mut settings = SessionSettings::default();
        settings.catalog.service =
            Some(ConfigurationService::connect(path, "pipewireao.configuration/1").unwrap());
        assert!(!settings.poll(&mut app));
        settings.tree.open([Group::Artifacts]);
        assert!(settings.poll(&mut app));
        let poll_catalog = |settings: &mut SessionSettings, app: &mut App| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !settings.poll(app) {
                assert!(
                    Instant::now() < deadline,
                    "timed out receiving catalog page"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        poll_catalog(&mut settings, &mut app);
        assert_eq!(settings.catalog.page.items[0].label(), "Calibration");
        assert_eq!(
            settings.catalog.page.items[0].scope_label(),
            "fixture / matrix"
        );
        settings.activate(Row::new(Field::CatalogNext, "Next artifacts", ""), &app);
        poll_catalog(&mut settings, &mut app);
        assert!(settings.catalog.page.items.is_empty());
        assert_eq!(settings.catalog.page.next_after_sequence, None);
        owner.join().unwrap();
    }
}
