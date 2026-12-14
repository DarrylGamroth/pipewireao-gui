use crossterm::event::KeyCode;
use pipewireao_gui::{
    client::{ClientIntent, ClientSnapshot},
    operator_view::{OperatorViewDocument, OperatorViewSpec, OverlaySpec, SourceBinding},
    view_panel::{DATA_UNAVAILABLE, WfsReadout, WfsSamples, pupil_color, pupil_flux_percentages},
    workspace::{PanelTab, WfsProduct, wfs_products, wfs_title},
    workspace_navigation::ViewGroups,
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Position, Rect},
    style::{Color, Style, Stylize},
    text::Line,
    widgets::{Paragraph, Row, Table, TableState},
};
use std::rc::Rc;

use crate::{
    mouse::{List as MouseList, MouseTargets},
    navigation::list_row,
    settings::{Action, Row as Setting, Section, Settings},
    view::{MapScale, PanelStyle},
};
mod map;

struct Sensor {
    id: String,
    product: Option<WfsProduct>,
    title: String,
    source: SourceBinding,
    kind: &'static str,
    readout: Option<Rc<WfsReadout>>,
    scale: MapScale,
    rows: TableState,
    show_table: bool,
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Field {
    View,
    Scale,
    Selection,
    ReadOnly(&'static str),
}

#[derive(Default)]
pub struct Wfs {
    sensors: Vec<Sensor>,
    selected: usize,
    observing: Vec<usize>,
    detectors: Vec<usize>,
    settings: Option<Settings<&'static str, Field>>,
}

impl Wfs {
    pub fn configure(&mut self, document: Option<&OperatorViewDocument>) {
        let mut previous = std::mem::take(&mut self.sensors);
        let selected = previous.get(self.selected).map(Sensor::tab);
        let mut maps = Vec::new();
        self.sensors = document
            .map(|document| {
                document
                    .views()
                    .iter()
                    .filter_map(|view| {
                        let overlay = document
                            .overlays()
                            .iter()
                            .find(|overlay| Some(overlay.id()) == view.overlay())?;
                        let products = wfs_products(Some(overlay));
                        if products.is_none() && !matches!(overlay, OverlaySpec::PyramidWavefrontSensor(spec) if spec.native_flux.is_some()) {
                            return None;
                        }
                        let (title, source, kind) = match view {
                            OperatorViewSpec::NdArray(spec) => {
                                (&spec.title, &spec.source, "ndarray")
                            }
                            OperatorViewSpec::VideoSource(spec) => {
                                (&spec.title, &spec.source, "video_source")
                            }
                            _ => return None,
                        };
                        let readout = WfsReadout::new(overlay).map(Rc::new);
                        let panel = |product: Option<WfsProduct>| Sensor {
                            id: view.id().to_owned(),
                            product,
                            title: if products.is_some() {
                                wfs_title(title, product)
                            } else {
                                title.clone()
                            },
                            source: products
                                .zip(product)
                                .map_or(source, |(bindings, product)| product.binding(bindings))
                                .clone(),
                            kind,
                            readout: readout.clone(),
                            scale: MapScale::default(),
                            rows: TableState::default(),
                            show_table: false,
                        };
                        if products.is_some() {
                            maps.extend(WfsProduct::ALL.map(|product| panel(Some(product))));
                        }
                        Some(panel(None))
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.sensors.extend(maps);
        self.observing.clear();
        self.detectors.clear();
        self.settings = None;
        self.selected = selected
            .as_ref()
            .and_then(|tab| self.panel_index(tab))
            .unwrap_or_else(|| self.selected.min(self.sensors.len().saturating_sub(1)));
        for sensor in &mut self.sensors {
            if let Some(old) = previous
                .iter_mut()
                .find(|old| old.id == sensor.id && old.product == sensor.product)
            {
                if let (Some(readout), Some(previous)) = (&sensor.readout, &old.readout) {
                    readout.select(previous.selected());
                }
                sensor.rows = std::mem::take(&mut old.rows);
                sensor.show_table = old.show_table;
                sensor.scale = old.scale;
            }
            sensor.sync_row();
        }
    }

    pub fn add_to_workspace<'a>(
        &self,
        groups: &mut ViewGroups<'_, PanelTab>,
        authored_group: impl Fn(&str) -> Option<&'a str>,
    ) {
        for sensor in &self.sensors {
            groups.add_source_view(
                sensor.tab(),
                &sensor.title,
                sensor.kind,
                &sensor.source,
                authored_group(&sensor.id),
            );
        }
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn panel_index(&self, tab: &PanelTab) -> Option<usize> {
        let (id, product) = match tab {
            PanelTab::View(id) => (id, None),
            PanelTab::Wfs(id, product) => (id, Some(*product)),
            _ => return None,
        };
        self.sensors
            .iter()
            .position(|sensor| &sensor.id == id && sensor.product == product)
    }

    pub fn has_sensors(&self) -> bool {
        !self.sensors.is_empty()
    }

    pub fn has_sensor(&self, index: usize) -> bool {
        index < self.sensors.len()
    }

    pub fn has_map(&self) -> bool {
        self.shack_hartmann_layout().is_some()
    }

    pub fn showing_map(&self) -> bool {
        self.has_map() && !self.sensors[self.selected].show_table
    }

    pub fn toggle_view(&mut self) {
        if self.has_map() {
            let sensor = &mut self.sensors[self.selected];
            sensor.show_table = !sensor.show_table;
        }
    }

    pub fn settings_open(&self) -> bool {
        self.settings.is_some()
    }

    pub fn settings_input(&self) -> Option<crate::settings::InputMode> {
        self.settings.as_ref().and_then(Settings::input_mode)
    }

    pub fn toggle_settings(&mut self) {
        self.settings = if self.settings.is_none() && self.has_sensors() {
            let mut settings = Settings::default();
            settings.open(["Display"]);
            Some(settings)
        } else {
            None
        };
    }

    pub fn click_settings(&mut self, position: Position) -> bool {
        self.settings
            .as_mut()
            .is_some_and(|settings| settings.click(position))
    }

    pub fn settings_key(&mut self, key: KeyCode) -> bool {
        let Some(mut settings) = self.settings.take() else {
            return false;
        };
        if !settings.entering_text() && matches!(key, KeyCode::Esc | KeyCode::Char('s')) {
            return true;
        }
        let handled = settings.handles(key);
        if handled {
            match settings.key(
                key,
                || self.setting_sections(),
                |field| matches!(field, Field::View | Field::Scale),
            ) {
                Some(Action::Activate(row, key)) => match row.field {
                    Field::View => self.toggle_view(),
                    Field::Scale => self.sensors[self.selected].scale.toggle(),
                    Field::Selection if key == KeyCode::Enter => settings.begin_edit(row, ()),
                    _ => {}
                },
                Some(Action::Apply(edit)) => {
                    let count = self.sensors[self.selected]
                        .readout
                        .as_ref()
                        .map_or(0, |readout| readout.origins().len());
                    if let Some(index) = edit
                        .text
                        .text()
                        .trim()
                        .parse::<usize>()
                        .ok()
                        .and_then(|index| index.checked_sub(1))
                        .filter(|index| *index < count)
                    {
                        self.select_row(index);
                    } else {
                        settings.reject(edit, format!("Enter a number from 1 to {count}"));
                    }
                }
                None => {}
            }
        }
        self.settings = Some(settings);
        handled
    }

    fn setting_sections(&self) -> Vec<Section<&'static str, Field>> {
        let Some(sensor) = self.sensors.get(self.selected) else {
            return Vec::new();
        };
        let Some(readout) = &sensor.readout else {
            return Vec::new();
        };
        let read_only = |label, value| Setting::read_only(Field::ReadOnly(label), label, value);
        let mut display = Vec::new();
        if self.has_map() {
            display.extend([
                Setting::new(
                    Field::View,
                    "View",
                    if self.showing_map() { "Map" } else { "Table" },
                ),
                Setting::new(Field::Scale, "Map scale", sensor.scale.label()),
            ]);
        }
        display.push(Setting::new(
            Field::Selection,
            if self.has_map() {
                "Subaperture"
            } else {
                "Pupil"
            },
            (sensor.selected() + 1).to_string(),
        ));
        let mut metadata = vec![read_only("Flux units", readout.flux_units().to_owned())];
        if let Some(units) = readout.slope_units() {
            metadata.push(read_only("Slope units", units.to_owned()));
        }
        vec![
            Section::new(
                "Source",
                "Source",
                vec![read_only(
                    sensor.product.map_or("Detector", WfsProduct::label),
                    sensor.source.node_name.clone(),
                )],
            ),
            Section::new("Display", "Display", display),
            Section::new("Metadata", "Metadata", metadata),
            Section::new(
                "Details",
                "Details",
                vec![read_only("View ID", sensor.id.clone())],
            ),
        ]
    }

    fn shack_hartmann_layout(
        &self,
    ) -> Option<&pipewireao_gui::operator_view::NativeShackHartmannLayout> {
        self.sensors
            .get(self.selected)?
            .readout
            .as_ref()?
            .shack_hartmann_layout()
    }

    pub fn select_from_map(&mut self, area: Rect, position: Position) {
        if let Some(layout) = self.shack_hartmann_layout()
            && let Some(index) = map::hit(
                layout,
                area,
                position,
                Some(self.sensors[self.selected].selected()),
            )
        {
            self.select_row(index);
        }
    }

    pub fn select_sensor(&mut self, index: usize) {
        if index < self.sensors.len() && index != self.selected {
            self.selected = index;
            self.sensors[index].sync_row();
            if self.settings.is_some() {
                self.settings = None;
                self.toggle_settings();
            }
        }
    }

    pub fn move_sensor(&mut self, forward: bool) {
        self.select_sensor(step(self.selected, forward));
    }

    pub fn select_row(&mut self, index: usize) {
        if let Some(sensor) = self.sensors.get_mut(self.selected) {
            if let Some(readout) = &sensor.readout {
                readout.select(index);
            }
            sensor.sync_row();
        }
    }

    pub fn move_row(&mut self, forward: bool) {
        if let Some(sensor) = self.sensors.get(self.selected) {
            self.select_row(step(sensor.selected(), forward));
        }
    }

    pub fn navigate_rows(&mut self, key: KeyCode) {
        if let Some(sensor) = self.sensors.get(self.selected)
            && let Some(readout) = &sensor.readout
            && let Some(row) = list_row(sensor.selected(), readout.origins().len(), key)
        {
            self.select_row(row);
        }
    }

    pub fn is_streaming(&self) -> bool {
        !self.observing.is_empty()
    }

    pub fn observe(
        &mut self,
        snapshot: &ClientSnapshot,
        mut visible: Vec<usize>,
    ) -> Vec<ClientIntent> {
        // All visible siblings use the same canonical observation identity.
        // Only request the detector while its image (not its table) is shown.
        let mut detectors = Vec::new();
        visible = visible
            .into_iter()
            .filter_map(|index| {
                let panel = self.sensors.get(index)?;
                let readout = panel.readout.as_ref()?;
                if panel.product.is_none()
                    && readout.shack_hartmann_layout().is_some()
                    && panel.kind == "ndarray"
                    && !panel.show_table
                {
                    detectors.push(index);
                }
                self.sensors
                    .iter()
                    .position(|s| s.id == panel.id && s.product.is_none())
            })
            .collect();
        visible.sort_unstable();
        visible.dedup();
        let mut intents = Vec::new();
        for &index in &self.detectors {
            if !detectors.contains(&index) {
                let sensor = &self.sensors[index];
                if let Some(readout) = &sensor.readout {
                    intents.push(readout.observe_detector(snapshot, &sensor.id, None));
                }
            }
        }
        for &index in &detectors {
            let sensor = &self.sensors[index];
            if let Some(readout) = &sensor.readout {
                intents.push(readout.observe_detector(snapshot, &sensor.id, Some(&sensor.source)));
            }
        }
        self.detectors = detectors;
        for &index in &self.observing {
            if !visible.contains(&index) {
                let sensor = &self.sensors[index];
                if let Some(readout) = &sensor.readout {
                    intents.extend(readout.hide(&sensor.id));
                }
            }
        }
        for &index in &visible {
            let sensor = &self.sensors[index];
            if let Some(readout) = &sensor.readout {
                intents.extend(readout.observe(snapshot, &sensor.id));
            }
        }
        self.observing = visible;
        intents
    }

    pub fn draw_settings(&mut self, frame: &mut Frame<'_>, area: Rect) -> Rect {
        let sections = self.setting_sections();
        if let Some(settings) = &mut self.settings {
            let title = &self.sensors[self.selected].title;
            return settings.draw(frame, area, title, sections, "");
        }
        Rect::default()
    }

    pub fn draw_panel(
        &mut self,
        frame: &mut Frame<'_>,
        content: Rect,
        index: usize,
        snapshot: &ClientSnapshot,
        mouse: &mut MouseTargets,
        style: PanelStyle,
    ) {
        let sensor = &mut self.sensors[index];
        sensor.sync_row();
        let block = style.block(&sensor.title);
        let Some(readout) = &sensor.readout else {
            frame.render_widget(Paragraph::new(DATA_UNAVAILABLE).block(block), content);
            return;
        };
        let samples = readout.samples(snapshot, &sensor.id);
        let image = sensor.product.is_none()
            && !sensor.show_table
            && readout.shack_hartmann_layout().is_some();
        let detector = if image {
            readout.detector(snapshot, &sensor.id, &sensor.source)
        } else {
            None
        };
        let block = if image && detector.is_none() && samples.is_some() {
            block.title_top(Line::from("Detector unavailable").dim().right_aligned())
        } else if samples.is_none() {
            block.title_top(
                Line::from(format!(
                    "{} · Geometry only",
                    readout.missing_samples_status(snapshot)
                ))
                .dim()
                .right_aligned(),
            )
        } else {
            block
        };
        let inner = block.inner(content);
        frame.render_widget(block, content);
        if !sensor.show_table
            && let Some(layout) = readout.shack_hartmann_layout()
        {
            let map = map::draw(
                frame,
                inner,
                map::Display {
                    readout,
                    layout,
                    product: sensor.product,
                    detector,
                    samples: samples.as_ref().and_then(|samples| match samples {
                        WfsSamples::Subapertures(rows) => Some(rows.as_slice()),
                        WfsSamples::Pupils(_) => None,
                    }),
                    scale: sensor.scale,
                },
            );
            mouse.wfs_maps.push(map);
            return;
        }
        let unit_rows = if readout.slope_units().is_some() {
            2
        } else {
            1
        };
        let [units, table] =
            Layout::vertical([Constraint::Length(unit_rows), Constraint::Fill(1)]).areas(inner);
        let origins = readout.origins();
        let (headers, widths, rows) = if let Some(slope_units) = readout.slope_units() {
            frame.render_widget(
                Paragraph::new(format!(
                    "Slopes ({slope_units})\nFlux ({})",
                    readout.flux_units()
                )),
                units,
            );
            let samples = match samples {
                Some(WfsSamples::Subapertures(samples)) => Some(samples),
                _ => None,
            };
            let rows: Vec<_> = origins
                .iter()
                .enumerate()
                .map(|(index, &[row, column])| {
                    let sample = samples.as_ref().and_then(|s| s.get(index));
                    let slope = sample.and_then(|s| s.slope);
                    Row::new(vec![
                        (index + 1).to_string(),
                        format!("({column}, {row})"),
                        slope_number(slope.map(|v| v[0]), true),
                        slope_number(slope.map(|v| v[1]), true),
                        number(sample.and_then(|s| s.flux)),
                        sample
                            .map_or("—", |s| if s.valid { "Yes" } else { "No" })
                            .into(),
                    ])
                })
                .collect();
            (
                vec![
                    "Subaperture",
                    "Origin (x, y)",
                    "Slope X",
                    "Slope Y",
                    "Flux",
                    "Valid",
                ],
                vec![12, 14, 12, 12, 12, 5],
                rows,
            )
        } else {
            frame.render_widget(
                Paragraph::new(format!("Flux ({})", readout.flux_units())),
                units,
            );
            let samples = match samples {
                Some(WfsSamples::Pupils(values)) => Some(values),
                _ => None,
            };
            let percentages = pupil_flux_percentages(samples);
            let rows = origins
                .iter()
                .enumerate()
                .map(|(index, &[row, column])| {
                    let [r, g, b] = pupil_color(index);
                    Row::new(vec![
                        ratatui::text::Text::styled(
                            (index + 1).to_string(),
                            Style::new().fg(Color::Rgb(r, g, b)),
                        ),
                        format!("({column}, {row})").into(),
                        samples
                            .map_or_else(
                                || "—".to_string(),
                                |values| format!("{:.0}", values[index]),
                            )
                            .into(),
                        percentages
                            .map_or_else(
                                || "—".to_string(),
                                |values| format!("{:.1}%", values[index]),
                            )
                            .into(),
                    ])
                })
                .collect();
            (
                vec!["Pupil", "Origin (x, y)", "Flux", "Share of total"],
                vec![6, 14, 15, 15],
                rows,
            )
        };
        let count = rows.len();
        frame.render_stateful_widget(
            Table::new(rows, widths.into_iter().map(Constraint::Length))
                .header(Row::new(headers).bold())
                .row_highlight_style(Style::new().reversed()),
            table,
            &mut sensor.rows,
        );
        let rows = Rect::new(
            table.x,
            table.y.saturating_add(1),
            table.width,
            table.height.saturating_sub(1),
        );
        mouse.list(rows, MouseList::WfsRows, sensor.rows.offset(), count);
    }
}

impl Sensor {
    fn tab(&self) -> PanelTab {
        match self.product {
            Some(product) => PanelTab::Wfs(self.id.clone(), product),
            None => PanelTab::View(self.id.clone()),
        }
    }

    fn selected(&self) -> usize {
        self.readout
            .as_ref()
            .map_or(0, |readout| readout.selected())
    }

    fn sync_row(&mut self) {
        self.rows
            .select(self.readout.as_ref().map(|readout| readout.selected()));
    }
}

fn step(index: usize, forward: bool) -> usize {
    if forward {
        index.saturating_add(1)
    } else {
        index.saturating_sub(1)
    }
}

fn slope_number(value: Option<f32>, scientific: bool) -> String {
    let Some(value) = value else {
        return "—".into();
    };
    let sign = if value.is_sign_negative() { "" } else { " " };
    if scientific {
        format!("{sign}{value:.5e}")
    } else {
        format!("{sign}{value:.5}")
    }
}

fn number(value: Option<f32>) -> String {
    value.map_or_else(|| "—".into(), |value| format!("{value:.5e}"))
}

#[cfg(test)]
pub(crate) mod tests;
