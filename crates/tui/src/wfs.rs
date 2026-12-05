use pipewireao_gui::{
    client::{ClientIntent, ClientSnapshot},
    operator_view::{OperatorViewDocument, OperatorViewSpec, OverlaySpec},
    view_panel::{WfsReadout, WfsSamples},
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Position, Rect},
    style::{Style, Stylize},
    widgets::{Block, List, ListState, Paragraph, Row, Table, TableState},
};

use crate::mouse::{List as MouseList, MouseTargets};
mod map;

struct Sensor {
    id: String,
    title: String,
    readout: Option<WfsReadout>,
}

#[derive(Default)]
pub struct Wfs {
    sensors: Vec<Sensor>,
    selected: usize,
    rows: TableState,
    observing: Option<usize>,
    show_table: bool,
    show_slopes: bool,
}

impl Wfs {
    pub fn configure(&mut self, document: Option<&OperatorViewDocument>) {
        self.sensors = document
            .into_iter()
            .flat_map(|document| {
                document.views().iter().filter_map(|view| {
                    let overlay = document
                        .overlays()
                        .iter()
                        .find(|overlay| Some(overlay.id()) == view.overlay())?;
                    let products = match overlay {
                        OverlaySpec::ShackHartmannWavefrontSensor(spec) => {
                            spec.native_products.is_some()
                        }
                        OverlaySpec::PyramidWavefrontSensor(spec) => spec.native_flux.is_some(),
                    };
                    if !products {
                        return None;
                    }
                    let title = match view {
                        OperatorViewSpec::NdArray(spec) => &spec.title,
                        OperatorViewSpec::VideoSource(spec) => &spec.title,
                        _ => return None,
                    };
                    Some(Sensor {
                        id: view.id().to_owned(),
                        title: title.clone(),
                        readout: WfsReadout::new(overlay),
                    })
                })
            })
            .collect();
        self.observing = None;
        self.selected = self.selected.min(self.sensors.len().saturating_sub(1));
        self.select_row(self.rows.selected().unwrap_or_default());
    }

    pub fn has_sensors(&self) -> bool {
        !self.sensors.is_empty()
    }

    pub fn has_map(&self) -> bool {
        self.shack_hartmann_layout().is_some()
    }

    pub fn showing_map(&self) -> bool {
        self.has_map() && !self.show_table
    }

    pub fn show_flux(&self) -> bool {
        !self.show_slopes
    }

    pub fn toggle_view(&mut self) {
        if self.has_map() {
            self.show_table = !self.show_table;
        }
    }

    pub fn toggle_flux(&mut self) {
        if self.showing_map() {
            self.show_slopes = !self.show_slopes;
        }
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
                self.show_flux(),
                self.rows.selected(),
            )
        {
            self.select_row(index);
        }
    }

    pub fn select_sensor(&mut self, index: usize) {
        if index < self.sensors.len() && index != self.selected {
            self.selected = index;
            self.rows = TableState::default();
            self.select_row(0);
        }
    }

    pub fn move_sensor(&mut self, forward: bool) {
        self.select_sensor(step(self.selected, forward));
    }

    pub fn select_row(&mut self, index: usize) {
        let last = self
            .sensors
            .get(self.selected)
            .and_then(|sensor| sensor.readout.as_ref())
            .and_then(|readout| readout.origins().len().checked_sub(1));
        self.rows.select(last.map(|last| index.min(last)));
    }

    pub fn move_row(&mut self, forward: bool) {
        self.select_row(step(self.rows.selected().unwrap_or_default(), forward));
    }

    pub fn is_streaming(&self) -> bool {
        self.observing.is_some()
    }

    pub fn observe(&mut self, snapshot: &ClientSnapshot, visible: bool) -> Vec<ClientIntent> {
        let selected = self
            .sensors
            .get(self.selected)
            .filter(|sensor| visible && sensor.readout.is_some())
            .map(|_| self.selected);
        let mut intents = Vec::new();
        if let Some(index) = self.observing.filter(|index| Some(*index) != selected) {
            let sensor = &self.sensors[index];
            if let Some(readout) = &sensor.readout {
                intents.extend(readout.hide(&sensor.id));
            }
        }
        if let Some(index) = selected {
            let sensor = &self.sensors[index];
            if let Some(readout) = &sensor.readout {
                intents.extend(readout.observe(snapshot, &sensor.id));
            }
        }
        self.observing = selected;
        intents
    }

    pub fn draw(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        snapshot: &ClientSnapshot,
        mouse: &mut MouseTargets,
    ) {
        let Some(sensor) = self.sensors.get(self.selected) else {
            frame.render_widget(Paragraph::new("No WFS measurements configured."), area);
            return;
        };
        let content = if self.sensors.len() > 1 {
            let layout = if area.width >= 100 {
                Layout::horizontal([Constraint::Length(26), Constraint::Fill(1)])
            } else {
                Layout::vertical([Constraint::Length(5), Constraint::Fill(1)])
            };
            let [navigation, content] = layout.areas(area);
            let block = Block::bordered().title("Wavefront sensors");
            let inner = block.inner(navigation);
            let mut selection = ListState::default().with_selected(Some(self.selected));
            frame.render_stateful_widget(
                List::new(self.sensors.iter().map(|sensor| sensor.title.as_str()))
                    .block(block)
                    .highlight_style(Style::new().reversed()),
                navigation,
                &mut selection,
            );
            mouse.list(
                inner,
                MouseList::WfsSensors,
                selection.offset(),
                self.sensors.len(),
            );
            content
        } else {
            area
        };
        let block = Block::bordered().title(&*sensor.title);
        let Some(readout) = &sensor.readout else {
            frame.render_widget(Paragraph::new("Data unavailable").block(block), content);
            return;
        };
        let inner = block.inner(content);
        frame.render_widget(block, content);
        let samples = readout.samples(snapshot, &sensor.id);
        if !self.show_table
            && let Some(layout) = readout.shack_hartmann_layout()
        {
            mouse.wfs_map = map::draw(
                frame,
                inner,
                readout,
                layout,
                samples.as_ref().and_then(|samples| match samples {
                    WfsSamples::Subapertures(rows) => Some(rows.as_slice()),
                    WfsSamples::Pupils(_) => None,
                }),
                self.rows.selected().unwrap_or_default(),
                self.show_flux(),
            );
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
                        number(slope.map(|v| v[0])),
                        number(slope.map(|v| v[1])),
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
            let rows = origins
                .iter()
                .enumerate()
                .map(|(index, &[row, column])| {
                    Row::new(vec![
                        (index + 1).to_string(),
                        format!("({column}, {row})"),
                        samples
                            .map_or_else(|| "—".into(), |values| format!("{:.0}", values[index])),
                    ])
                })
                .collect();
            (
                vec!["Pupil", "Origin (x, y)", "Flux"],
                vec![6, 14, 15],
                rows,
            )
        };
        let count = rows.len();
        frame.render_stateful_widget(
            Table::new(rows, widths.into_iter().map(Constraint::Length))
                .header(Row::new(headers).bold())
                .row_highlight_style(Style::new().reversed()),
            table,
            &mut self.rows,
        );
        let rows = Rect::new(
            table.x,
            table.y.saturating_add(1),
            table.width,
            table.height.saturating_sub(1),
        );
        mouse.list(rows, MouseList::WfsRows, self.rows.offset(), count);
    }
}

fn step(index: usize, forward: bool) -> usize {
    if forward {
        index.saturating_add(1)
    } else {
        index.saturating_sub(1)
    }
}

fn number(value: Option<f32>) -> String {
    value.map_or_else(|| "—".into(), |value| format!("{value:.5e}"))
}

#[cfg(test)]
mod tests;
