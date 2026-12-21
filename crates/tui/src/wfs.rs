use crossterm::event::KeyCode;
use pipewireao_gui::{
    array_display::{DetectorScale, DisplayRange, FluxNormalization, Scale},
    client::{ClientIntent, ClientSnapshot},
    operator_view::{
        ColormapCatalog, OperatorViewDocument, OperatorViewSpec, OverlaySpec, ScalarColormap,
        SourceBinding,
    },
    view_panel::{
        DATA_UNAVAILABLE, ShackHartmannFluxScale as FluxScale, WfsReadout, WfsSamples, pupil_color,
        pupil_flux_percentages,
    },
    workspace::{
        PanelTab, WfsDisplay,
        arrange::{MAX_PANELS, WfsViewSettings, WfsViews},
        instance_tab, wfs_products,
    },
    workspace_navigation::ViewGroups,
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Position, Rect},
    style::{Color, Style, Stylize},
    text::Line,
    widgets::{Paragraph, Row, Table, TableState},
};
use std::{rc::Rc, sync::Arc};

use crate::{
    mouse::{List as MouseList, MouseTargets},
    navigation::list_row,
    settings::{Action, Row as Setting, Section, Settings},
    view::{MapScale, PanelStyle},
};
use pipewireao_gui::view_panel::focal_plane::{Layer, Overlay, SpotLayers};
mod detector;
mod map;
use detector::{ColourScale, Detector};

#[derive(Clone)]
struct Sensor {
    id: String,
    instance: u16,
    display: WfsDisplay,
    shwfs: bool,
    health: pipewireao_gui::view_panel::SourceHealth,
    image: bool,
    focal: Option<Overlay>,
    layers: SpotLayers,
    spot_count: usize,
    center: [f64; 2],
    title: String,
    source: SourceBinding,
    kind: &'static str,
    readout: Option<Rc<WfsReadout>>,
    scale: MapScale,
    detector: Detector,
    flux: ColourScale,
    rows: TableState,
    show_table: bool,
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Field {
    Layer(Layer),
    Display,
    View,
    Scale,
    Stretch,
    Range,
    Normalization,
    Limit,
    Colormap,
    Percentile,
    Threshold,
    Exponent,
    Black,
    White,
    ResetLevels,
    Selection,
    ReadOnly(&'static str),
}

enum Choice {
    Display(WfsDisplay),
    Table(bool),
    Scale(MapScale),
    Stretch(Scale),
    Range(DisplayRange),
    Normalization(FluxNormalization),
    Colormap(Option<ScalarColormap>),
}

#[derive(Default)]
pub struct Wfs {
    changed: bool,
    sensors: Vec<Sensor>,
    selected: usize,
    observing: Vec<usize>,
    detectors: Vec<usize>,
    catalog: Arc<ColormapCatalog>,
    settings: Option<Settings<&'static str, Field, (), Choice>>,
}

impl Wfs {
    pub fn configure(&mut self, document: Option<&OperatorViewDocument>) {
        let saved = self.saved_views();
        let mut previous = std::mem::take(&mut self.sensors);
        let selected = previous.get(self.selected).map(Sensor::tab);

        self.catalog = document.map(|d| d.colormaps().clone()).unwrap_or_default();
        self.sensors = document
            .map(|document| {
                let analysis = document
                    .focal_analyses()
                    .map(OperatorViewSpec::NdArray)
                    .collect::<Vec<_>>();
                document
                    .views()
                    .iter()
                    .map(|view| (view, false))
                    .chain(analysis.iter().map(|view| (view, true)))
                    .filter_map(|(view, table)| {
                        let focal = match view {
                            OperatorViewSpec::NdArray(spec) => spec
                                .egui
                                .as_ref()
                                .and_then(|e| e.focal_plane.as_deref())
                                .map(|spec| {
                                    let mut overlay = Overlay::new(spec.clone());
                                    overlay.analysis = table;
                                    overlay
                                }),
                            _ => None,
                        };
                        let overlay = document
                            .overlays()
                            .iter()
                            .find(|overlay| Some(overlay.id()) == view.overlay());
                        let image = focal.is_some()
                            || match view {
                                OperatorViewSpec::NdArray(s) => {
                                    s.overlay.is_none()
                                        && s.plane_name.is_none()
                                        && s.expected_schema.is_none()
                                        && s.ratatui.is_none()
                                        && s.source.trigger_state.is_none()
                                        && s.source.optical_classification.is_none()
                                        && s.egui
                                            .as_ref()
                                            .is_none_or(|p| p.metadata_indicator.is_none())
                                }
                                _ => false,
                            };
                        let products = wfs_products(overlay);
                        if !image
                            && products.is_none()
                            && !matches!(overlay, Some(OverlaySpec::PyramidWavefrontSensor(spec))
                                if spec.native_flux.is_some())
                        {
                            return None;
                        }
                        let (title, source, kind, palette) = match view {
                            OperatorViewSpec::NdArray(spec) => (
                                &spec.title,
                                &spec.source,
                                "ndarray",
                                spec.egui.as_ref().map(|defaults| defaults.colormap.clone()),
                            ),
                            OperatorViewSpec::VideoSource(spec) => (
                                &spec.title,
                                &spec.source,
                                "video_source",
                                spec.egui.as_ref().map(|defaults| defaults.colormap.clone()),
                            ),
                            _ => return None,
                        };
                        Some(Sensor {
                            id: view.id().to_owned(),
                            instance: 0,
                            display: WfsDisplay::Detector,
                            shwfs: products.is_some(),
                            title: title.clone(),
                            source: source.clone(),
                            kind,
                            image,
                            focal,
                            layers: Default::default(),
                            spot_count: 0,
                            health: Default::default(),
                            center: [0.5; 2],
                            readout: overlay.and_then(WfsReadout::new).map(Rc::new),
                            flux: ColourScale::flux(),
                            detector: Detector::new(
                                palette.unwrap_or(ScalarColormap::Grayscale),
                                match view {
                                    OperatorViewSpec::NdArray(spec) => {
                                        DetectorScale::from_view(spec)
                                    }
                                    _ => DetectorScale::None,
                                },
                            ),
                            scale: MapScale::default(),
                            rows: TableState::default(),
                            show_table: false,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.restore_views(&saved);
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
                .find(|old| old.id == sensor.id && old.instance == sensor.instance)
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

    pub fn saved_views(&self) -> WfsViews {
        let mut saved = WfsViews::new();
        for s in self.sensors.iter().filter(|s| s.shwfs || s.image) {
            saved
                .entry(s.id.clone())
                .or_default()
                .push(WfsViewSettings {
                    display: s.display,
                    spot_layers: s.layers,
                    table: s.show_table,
                    compact: matches!(s.scale, MapScale::Compact),
                    detector: s.detector.colors.settings.clone(),
                    zoom: s.detector.zoom,
                    flux: s.flux.settings.clone(),
                });
        }
        saved
    }

    pub fn restore_views(&mut self, saved: &WfsViews) {
        for (id, views) in saved {
            let Some(primary) = self
                .sensors
                .iter()
                .position(|s| (s.shwfs || s.image) && &s.id == id && s.instance == 0)
            else {
                continue;
            };
            for (i, view) in views.iter().enumerate() {
                let Ok(instance) = u16::try_from(i) else {
                    break;
                };
                let index = if let Some(index) = self.panel_index(&instance_tab(id, instance)) {
                    index
                } else {
                    let mut sensor = self.sensors[primary].clone();
                    sensor.instance = instance;
                    self.sensors.push(sensor);
                    self.sensors.len() - 1
                };
                let s = &mut self.sensors[index];
                s.layers = view.spot_layers;
                s.detector.colors.restore(&view.detector, &self.catalog);
                s.detector.zoom = view.zoom.clamp(1, s.zoom_limit());
                s.flux.restore(&view.flux, &self.catalog);
                if !s.image {
                    s.display = view.display;
                    s.show_table = view.table;
                }
                s.scale = if view.compact {
                    MapScale::Compact
                } else {
                    MapScale::Fit
                };
            }
        }
    }

    pub fn can_add_view(&self, index: usize) -> bool {
        self.sensors.get(index).is_some_and(|sensor| {
            (sensor.shwfs || sensor.image)
                && self.sensors.iter().filter(|s| s.id == sensor.id).count() < MAX_PANELS
        })
    }

    pub fn add_view(&mut self, index: usize) -> Option<usize> {
        let mut copy = self.sensors.get(index)?.clone();
        let count = self.sensors.iter().filter(|s| s.id == copy.id).count();
        if !(copy.shwfs || copy.image) || count >= MAX_PANELS {
            return None;
        }
        copy.instance = count as u16;
        if !copy.image {
            copy.display = copy.display.cycle(false);
        }
        copy.show_table = false;
        self.sensors.push(copy);
        Some(self.sensors.len() - 1)
    }

    pub fn is_copy(&self, index: usize) -> bool {
        self.sensors
            .get(index)
            .is_some_and(|sensor| sensor.instance != 0)
    }

    pub fn remove_view(
        &mut self,
        index: usize,
    ) -> Option<pipewireao_gui::workspace::arrange::RemovedView> {
        if !self.is_copy(index) {
            return None;
        }
        let sensor = self.sensors.remove(index);
        for sibling in &mut self.sensors {
            if sibling.id == sensor.id && sibling.instance > sensor.instance {
                sibling.instance -= 1;
            }
        }
        // Observations and detector subscriptions are indexed by original sensors.
        if self.selected == index {
            self.settings = None;
            self.selected = self.sensors.iter().position(|s| s.id == sensor.id).unwrap();
        } else if self.selected > index {
            self.selected -= 1;
        }
        Some(pipewireao_gui::workspace::arrange::RemovedView {
            id: sensor.id,
            instance: sensor.instance,
        })
    }

    pub fn take_settings_change(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    pub fn add_to_workspace<'a>(
        &self,
        groups: &mut ViewGroups<'_, PanelTab>,
        authored_group: impl Fn(&str) -> Option<&'a str>,
    ) {
        for sensor in &self.sensors {
            groups.add_source_view(
                sensor.tab(),
                &sensor.label(),
                sensor.kind,
                &sensor.source,
                authored_group(&sensor.id),
            );
        }
    }

    pub fn chart_presets(
        &self,
        i: usize,
        snapshot: &ClientSnapshot,
    ) -> Vec<(
        pipewireao_gui::view_panel::ChartKind,
        pipewireao_gui::view_panel::ChartSource,
        String,
    )> {
        let s = &self.sensors[i];
        s.readout
            .as_ref()
            .map(|r| pipewireao_gui::view_panel::ChartSource::sensor(snapshot, r, &s.title))
            .unwrap_or_default()
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn panel_index(&self, tab: &PanelTab) -> Option<usize> {
        let (id, instance) = match tab {
            PanelTab::View(id) => (id, 0),
            PanelTab::Instance(id, instance) => (id, *instance),
            _ => return None,
        };
        self.sensors
            .iter()
            .position(|s| &s.id == id && s.instance == instance)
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

    pub fn showing_detector(&self) -> bool {
        self.sensors
            .get(self.selected)
            .is_some_and(|s| s.image && !s.analysis())
            || self.showing_map() && self.sensors[self.selected].display == WfsDisplay::Detector
    }

    pub fn zoom(&mut self, key: KeyCode) {
        if !self.showing_detector() {
            return;
        }
        let limit = self.sensors[self.selected].zoom_limit();
        let zoom = &mut self.sensors[self.selected].detector.zoom;
        *zoom = match key {
            KeyCode::Char('=') => zoom.saturating_mul(2).min(limit),
            KeyCode::Char('-') => zoom
                .saturating_sub(1)
                .checked_ilog2()
                .map_or(1, |power| 1 << power),
            _ => 1,
        };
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
            match settings.key(key, || self.setting_sections()) {
                Some(Action::Choose(_, choice)) => {
                    let sensor = &mut self.sensors[self.selected];
                    match choice {
                        Choice::Display(mode) => sensor.display = mode,
                        Choice::Table(table) => sensor.show_table = table,
                        Choice::Scale(scale) => sensor.scale = scale,
                        Choice::Stretch(scale) => {
                            let colors = sensor.colors_mut();
                            if colors.settings.scale != scale {
                                colors.settings.scale = scale;
                                if scale == Scale::Log
                                    || !matches!(colors.range(), DisplayRange::Detector(_))
                                {
                                    colors.reset_levels();
                                }
                            }
                        }
                        Choice::Range(mode) => {
                            let colors = sensor.colors_mut();
                            colors.settings.set_range(mode, colors.levels());
                            colors.automatic = None;
                        }
                        Choice::Normalization(mode) => {
                            sensor.flux.settings.set_flux_normalization(mode);
                            sensor.flux.automatic = None;
                        }
                        Choice::Colormap(map) => sensor.colors_mut().settings.colormap = map,
                    }
                    self.changed = true;
                }
                Some(Action::Activate(row)) => match row.field {
                    Field::Layer(layer) => {
                        let value = self.sensors[self.selected].layers.value(layer);
                        *value = !*value;
                        self.changed = true;
                    }
                    Field::Display => {
                        let current = self.sensors[self.selected].display;
                        settings.begin_choices(
                            row,
                            WfsDisplay::ALL.map(|mode| {
                                (Choice::Display(mode), mode.label().into(), mode == current)
                            }),
                        );
                    }
                    Field::View => {
                        let map = self.showing_map();
                        settings.begin_choices(
                            row,
                            [
                                (Choice::Table(false), "Map".into(), map),
                                (Choice::Table(true), "Table".into(), !map),
                            ],
                        );
                    }
                    Field::Scale => settings.begin_choices(
                        row,
                        self.sensors[self.selected]
                            .scale
                            .choices()
                            .map(|(scale, label, current)| (Choice::Scale(scale), label, current)),
                    ),
                    Field::Stretch => {
                        let current = self.sensors[self.selected].colors().settings.scale;
                        settings.begin_choices(
                            row,
                            Scale::ALL.map(|mode| {
                                (Choice::Stretch(mode), mode.label().into(), mode == current)
                            }),
                        );
                    }
                    Field::Range => {
                        let colors = self.sensors[self.selected].colors();
                        settings.begin_choices(
                            row,
                            colors.detector.choices(colors.settings.scale).map(|mode| {
                                (
                                    Choice::Range(mode),
                                    mode.description(),
                                    mode == colors.range(),
                                )
                            }),
                        );
                    }
                    Field::Normalization => {
                        let current = self.sensors[self.selected].flux.settings.flux_normalization;
                        settings.begin_choices(
                            row,
                            FluxNormalization::ALL.map(|mode| {
                                (
                                    Choice::Normalization(mode),
                                    mode.label().into(),
                                    mode == current,
                                )
                            }),
                        );
                    }
                    Field::Colormap => {
                        let sensor = &self.sensors[self.selected];
                        let current = sensor.colors().palette();
                        let choices = FluxScale::palettes(&self.catalog)
                            .filter(|map| map.is_some() || sensor.display == WfsDisplay::Flux)
                            .map(|map| {
                                let selected = map.as_ref() == current;
                                let name = FluxScale::palette_name(map.as_ref()).to_owned();
                                (Choice::Colormap(map), name, selected)
                            });
                        settings.begin_choices(row, choices);
                    }
                    Field::ResetLevels => {
                        self.sensors[self.selected].colors_mut().reset_levels();
                        self.changed = true;
                    }
                    Field::Selection
                    | Field::Threshold
                    | Field::Exponent
                    | Field::Percentile
                    | Field::Limit
                    | Field::Black
                    | Field::White => settings.begin_edit(row, ()),
                    _ => {}
                },
                Some(Action::Apply(edit)) if edit.field != Field::Selection => {
                    match self.sensors[self.selected]
                        .colors_mut()
                        .edit(edit.field, edit.text.text())
                    {
                        Ok(()) => self.changed = true,
                        Err(message) => settings.reject(edit, message),
                    }
                }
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
        if sensor.image {
            let mut sections = Vec::new();
            if !sensor.analysis() {
                if let Some(focal) = &sensor.focal {
                    let mut layers = sensor.layers;
                    sections.push(Section::new(
                        "Layers",
                        "Layers",
                        focal
                            .layers()
                            .map(|layer| {
                                Setting::toggle(
                                    Field::Layer(layer),
                                    layer.label(),
                                    *layers.value(layer),
                                )
                            })
                            .collect(),
                    ));
                }
                sections.extend(sensor.colors().sections());
            }
            sections.push(Section::new(
                "Source",
                "Source",
                vec![Setting::read_only(
                    Field::ReadOnly("Source"),
                    "Source",
                    sensor.source.node_name.clone(),
                )],
            ));
            sections.push(Section::new(
                "Details",
                "Details",
                sensor
                    .health
                    .fields()
                    .iter()
                    .map(|(k, v)| Setting::read_only(Field::ReadOnly(k), *k, v.clone()))
                    .collect(),
            ));
            return sections;
        }
        let Some(readout) = &sensor.readout else {
            return Vec::new();
        };
        let read_only = |label, value| Setting::read_only(Field::ReadOnly(label), label, value);
        let mut display = Vec::new();
        if self.has_map() {
            if sensor.shwfs {
                display.push(Setting::choice(
                    Field::Display,
                    "Display",
                    sensor.display.label(),
                ));
            }
            display.extend([
                Setting::choice(
                    Field::View,
                    "View",
                    if self.showing_map() { "Map" } else { "Table" },
                ),
                Setting::choice(Field::Scale, "Map scale", sensor.scale.label()),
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
        let mut sections = vec![
            Section::new(
                "Source",
                "Source",
                vec![read_only("Detector", sensor.source.node_name.clone())],
            ),
            Section::new("Display", "Display", display),
        ];
        if sensor.shwfs && matches!(sensor.display, WfsDisplay::Detector | WfsDisplay::Flux) {
            sections.extend(sensor.colors().sections());
        }
        sections.extend([
            Section::new("Metadata", "Metadata", metadata),
            Section::new(
                "Details",
                "Details",
                std::iter::once(read_only("View ID", sensor.id.clone()))
                    .chain(
                        sensor
                            .health
                            .fields()
                            .iter()
                            .map(|(k, v)| read_only(k, v.clone())),
                    )
                    .collect(),
            ),
        ]);
        sections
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

    pub fn select_from_map(&mut self, area: Rect, position: Position, zoom: Option<u32>) {
        if let Some(sensor) = self.sensors.get_mut(self.selected).filter(|s| s.image)
            && area.contains(position)
        {
            let side = 1. / f64::from(sensor.detector.zoom);
            for (c, f) in sensor.center.iter_mut().zip([
                (f64::from(position.y - area.y) + 0.5) / f64::from(area.height),
                (f64::from(position.x - area.x) + 0.5) / f64::from(area.width),
            ]) {
                *c = ((*c - side / 2.).clamp(0., 1. - side) + side * f).clamp(0., 1.);
            }
            return;
        }
        if let Some(layout) = self.shack_hartmann_layout()
            && let Some(index) = map::hit(
                layout,
                area,
                position,
                Some(self.sensors[self.selected].selected()),
                zoom,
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
            if sensor.analysis() && index < sensor.spot_count {
                sensor.rows.select(Some(index));
            }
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
            && let Some(row) = list_row(
                sensor.selected(),
                sensor
                    .readout
                    .as_ref()
                    .map_or(sensor.spot_count, |r| r.origins().len()),
                key,
            )
        {
            self.select_row(row);
        }
    }

    pub fn tick_sources(&mut self) -> bool {
        let mut changed = false;
        for sensor in &mut self.sensors {
            changed |= sensor.health.tick();
        }
        changed
    }
    pub fn meters_settling(&self) -> bool {
        self.sensors.iter().any(|s| s.detector.meters.is_settling())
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
        for (index, sensor) in self.sensors.iter_mut().enumerate() {
            let role = sensor.display.binding();
            sensor
                .health
                .observe(snapshot, &sensor.id, role, std::time::Instant::now());
            let maximum = snapshot
                .resolve_ndarray_source(&sensor.source)
                .and_then(|node| snapshot.detector_max_adu(node.identity?));
            sensor.detector.update_limit(maximum);
            if let Some(focal) = &mut sensor.focal {
                let source = snapshot
                    .resolve_ndarray_source(&sensor.source)
                    .and_then(|n| n.identity);
                focal.update(snapshot, source);
            }
            if !visible.contains(&index)
                || sensor.display != WfsDisplay::Detector
                || sensor.show_table
            {
                sensor.detector.meters = Default::default();
            }
        }
        let mut detectors = Vec::new();
        visible = visible
            .into_iter()
            .filter_map(|index| {
                let panel = self.sensors.get(index)?;
                let readout = panel.readout.as_ref();
                if !panel.image && readout.is_none() {
                    return None;
                }
                let primary = self
                    .sensors
                    .iter()
                    .position(|s| s.id == panel.id && s.instance == 0)?;
                if panel.display == WfsDisplay::Detector
                    && readout.is_some_and(|r| r.shack_hartmann_layout().is_some())
                    && panel.kind == "ndarray"
                    && !panel.show_table
                {
                    detectors.push(primary);
                }
                Some(primary)
            })
            .collect();
        detectors.sort_unstable();
        detectors.dedup();
        visible.sort_unstable();
        visible.dedup();
        let mut intents = Vec::new();
        for &index in &self.detectors {
            if !detectors.contains(&index) {
                let sensor = &self.sensors[index];
                if let Some(readout) = &sensor.readout {
                    intents.extend(readout.detector_observations(snapshot, &sensor.id, None));
                }
            }
        }
        for &index in &detectors {
            let sensor = &self.sensors[index];
            if let Some(readout) = &sensor.readout {
                intents.extend(readout.detector_observations(
                    snapshot,
                    &sensor.id,
                    Some(&sensor.source),
                ));
            }
        }
        self.detectors = detectors;
        for &index in &self.observing {
            if !visible.contains(&index) {
                let sensor = &self.sensors[index];
                if let Some(readout) = &sensor.readout {
                    intents.extend(readout.hide(&sensor.id));
                } else if sensor.image {
                    if let Some(focal) = &sensor.focal {
                        focal.request(&sensor.id, &mut intents, false);
                    }
                    intents.push(pipewireao_gui::view_panel::WfsDetector::image_intent(
                        snapshot, &sensor.id, None,
                    ));
                }
            }
        }
        for &index in &visible {
            let sensor = &self.sensors[index];
            if let Some(readout) = &sensor.readout {
                intents.extend(readout.observe(snapshot, &sensor.id));
            } else if sensor.image {
                if let Some(focal) = &sensor.focal {
                    focal.request(&sensor.id, &mut intents, true);
                }
                intents.push(pipewireao_gui::view_panel::WfsDetector::image_intent(
                    snapshot,
                    &sensor.id,
                    Some(&sensor.source),
                ));
            }
        }
        self.observing = visible;
        intents
    }

    pub fn draw_settings(&mut self, frame: &mut Frame<'_>, area: Rect) -> Rect {
        let sections = self.setting_sections();
        if let Some(settings) = &mut self.settings {
            let title = self.sensors[self.selected].label();
            return settings.draw(frame, area, &title, sections, "");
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
        let label = sensor.label();
        let block = style.data_block(&label, sensor.health.stale());
        if sensor.image
            && let Some(pixels) = pipewireao_gui::view_panel::WfsDetector::scalar(
                snapshot,
                &sensor.id,
                &sensor.source,
            )
        {
            let area = block.inner(content);
            frame.render_widget(block, content);
            if let Some(focal) = &sensor.focal
                && focal.analysis
            {
                match focal.table(snapshot, Some(pixels.frame())) {
                    Ok(data) => {
                        sensor.draw_spots(frame, area, data, mouse);
                    }
                    Err(message) => {
                        sensor.spot_count = 0;
                        frame.render_widget(Paragraph::new(message), area);
                    }
                }
                return;
            }
            let raster = sensor.detector.prepare(pixels, &sensor.id);
            let map = map::scalar(frame, area, raster, sensor.center, |draw| {
                if let Some(focal) = &sensor.focal {
                    focal.markers(snapshot, pixels.frame(), sensor.layers, draw);
                }
            });
            mouse.wfs_maps.push((map, Some(sensor.detector.zoom)));
            return;
        }
        let Some(readout) = &sensor.readout else {
            frame.render_widget(Paragraph::new(DATA_UNAVAILABLE).block(block), content);
            return;
        };
        let samples = readout.samples(snapshot, &sensor.id);
        let image = sensor.display == WfsDisplay::Detector
            && !sensor.show_table
            && readout.shack_hartmann_layout().is_some();
        let detector = if image {
            readout.detector(snapshot, &sensor.id, &sensor.source)
        } else {
            None
        };
        if detector.is_none() {
            sensor.detector.meters = Default::default();
        }
        let colors = &sensor.detector.colors;
        let warning = detector.and_then(|pixels| {
            pixels.saturation_warning(
                &mut sensor.detector.monitor,
                colors.detector.limit(colors.range()),
            )
        });
        let block = if let Some(warning) = warning {
            block.title_top(Line::from(warning).red().bold().right_aligned())
        } else if image && detector.is_none() && samples.is_some() {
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
            let rows = samples.as_ref().and_then(|samples| match samples {
                WfsSamples::Subapertures(rows) => Some(rows.as_slice()),
                WfsSamples::Pupils(_) => None,
            });
            let map = map::draw(
                frame,
                inner,
                map::Display {
                    readout,
                    layout,
                    product: sensor.display,
                    detector: detector.map(|pixels| sensor.detector.prepare(pixels, &sensor.id)),
                    samples: rows,
                    flux: &mut sensor.flux,
                    scale: sensor.scale,
                },
            );
            mouse
                .wfs_maps
                .push((map, detector.map(|_| sensor.detector.zoom)));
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
    fn draw_spots(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        data: pipewireao_gui::view_panel::focal_plane::SpotTable,
        mouse: &mut MouseTargets,
    ) {
        self.spot_count = data.rows.len();
        let selected = self
            .rows
            .selected()
            .unwrap_or(0)
            .min(self.spot_count.saturating_sub(1));
        self.rows.select(Some(selected));
        let [summary, table] = Layout::vertical([
            Constraint::Length(u16::from(!data.summary.is_empty())),
            Constraint::Fill(1),
        ])
        .areas(area);
        frame.render_widget(Line::raw(data.summary).dim(), summary);
        let widths = |headers: &[&str]| {
            headers
                .iter()
                .enumerate()
                .map(|(i, h)| {
                    data.rows
                        .iter()
                        .map(|row| row[i].chars().count())
                        .max()
                        .unwrap_or_default()
                        .max(h.len()) as u16
                })
                .collect::<Vec<_>>()
        };
        let mut headers = data.headers;
        let mut sizes = widths(&headers);
        let fits =
            |sizes: &[u16]| sizes.iter().sum::<u16>() + sizes.len() as u16 - 1 <= table.width;
        if !fits(&sizes) {
            for title in &mut headers {
                *title = match *title {
                    "Spot" => "#",
                    "X (px)" => "X",
                    "Y (px)" => "Y",
                    "Major (px)" => "Major",
                    "Minor (px)" => "Minor",
                    "Amplitude" => "Amp",
                    "Phase (rad)" => "φ rad",
                    "Quality" => "State",
                    other => other,
                };
            }
            sizes = widths(&headers);
        }
        if !fits(&sizes) {
            // Keep every value readable even when only one row fits horizontally.
            let cells = &data.rows[selected];
            let rows = headers
                .into_iter()
                .zip(cells)
                .map(|(key, value)| Row::new([key, value.as_str()]));
            frame.render_widget(
                Table::new(rows, [Constraint::Length(9), Constraint::Fill(1)]),
                table,
            );
            return;
        }
        frame.render_stateful_widget(
            Table::new(
                data.rows.into_iter().map(Row::new),
                sizes.into_iter().map(Constraint::Length),
            )
            .header(Row::new(headers).bold())
            .row_highlight_style(Style::new().reversed()),
            table,
            &mut self.rows,
        );
        mouse.list(
            Rect::new(
                table.x,
                table.y.saturating_add(1),
                table.width,
                table.height.saturating_sub(1),
            ),
            MouseList::WfsRows,
            self.rows.offset(),
            self.spot_count,
        );
    }

    fn analysis(&self) -> bool {
        self.focal.as_ref().is_some_and(|o| o.analysis)
    }

    fn zoom_limit(&self) -> u32 {
        if self.image {
            return 64;
        }
        let Some(layout) = self
            .readout
            .as_ref()
            .and_then(|readout| readout.shack_hartmann_layout())
        else {
            return 1;
        };
        let [height, width] = layout.detector_shape;
        let [rows, columns] = layout.subaperture_shape;
        (height / rows).min(width / columns).max(1)
    }

    fn colors(&self) -> &ColourScale {
        if self.display == WfsDisplay::Flux {
            &self.flux
        } else {
            &self.detector.colors
        }
    }
    fn colors_mut(&mut self) -> &mut ColourScale {
        if self.display == WfsDisplay::Flux {
            &mut self.flux
        } else {
            &mut self.detector.colors
        }
    }
    fn tab(&self) -> PanelTab {
        instance_tab(&self.id, self.instance)
    }

    fn label(&self) -> String {
        if self.shwfs {
            self.display.title(&self.title, self.instance)
        } else if self.instance > 0 {
            format!("{} {}", self.title, self.instance + 1)
        } else {
            self.title.clone()
        }
    }

    fn selected(&self) -> usize {
        if self.analysis() {
            return self.rows.selected().unwrap_or_default();
        }
        self.readout
            .as_ref()
            .map_or(0, |readout| readout.selected())
    }

    fn sync_row(&mut self) {
        if self.analysis() {
            return;
        }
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
