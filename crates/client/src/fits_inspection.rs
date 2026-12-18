//! Read-only inspection of owned local FITS arrays, independent of native readers.

mod array;
mod cube;
mod header;
#[cfg(test)]
mod tests;

pub use array::{InspectionArray, InspectionDataset, MAX_DECODED_BYTES, MAX_HEADER_CARDS};

use crate::settings_search::Section;
use crate::{
    array_display::{ArrayDisplay, ArrayPresentation, ScalarFrame},
    operator_view::ScalarColormap,
    panel::{Panel, PanelPresentation},
    view_panel::{
        PanelArea, PanelContent,
        layout::{settings_value, show_panel_content, show_settings_grid},
    },
};

/// Local file actions dispatched by the native host, never RTC mutations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InspectionAction {
    /// Choose an ordinary local FITS file.
    OpenFile,
    /// Read the physical zero-based HDU index.
    ReadDataset(usize),
    /// Cancel the current inspection transfer or read.
    Cancel,
}

/// One independently presented local file inspection panel.
pub struct FitsInspectionPanel {
    display: ArrayDisplay,
    filename: Option<String>,
    datasets: Vec<InspectionDataset>,
    selected: Option<usize>,
    array: Option<InspectionArray>,
    cube: cube::CubeControls,
    busy: bool,
    open_unavailable: Option<&'static str>,
    error: Option<String>,
}

impl Default for FitsInspectionPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl FitsInspectionPanel {
    /// Create an empty panel awaiting an explicit file choice.
    pub fn new() -> Self {
        let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
        let mut presentation = display.presentation();
        presentation.measurements = crate::array_display::Measurements {
            scope: crate::array_display::MeasurementScope::WholeImage,
            selected: vec![
                crate::array_display::RegionStatistic::Minimum,
                crate::array_display::RegionStatistic::Maximum,
                crate::array_display::RegionStatistic::Mean,
                crate::array_display::RegionStatistic::StandardDeviation,
                crate::array_display::RegionStatistic::FiniteSampleCount,
            ],
        };
        display.restore_presentation(&presentation);
        Self {
            display,
            filename: None,
            datasets: Vec::new(),
            selected: None,
            array: None,
            cube: Default::default(),
            busy: false,
            open_unavailable: None,
            error: None,
        }
    }

    /// Use the current configuration's palette catalog for display and restoration.
    pub fn set_colormaps(
        &mut self,
        catalog: std::sync::Arc<crate::operator_view::ColormapCatalog>,
    ) {
        self.display.set_colormaps(catalog);
    }

    /// Forget the previous file and its pixels before a new asynchronous choice.
    pub fn begin_open(&mut self) {
        self.filename = None;
        self.datasets.clear();
        self.selected = None;
        self.array = None;
        self.cube.stop();
        self.error = None;
        self.busy = true;
        self.display.invalidate_source_frame();
    }

    /// Suppress file actions while the native worker is running.
    pub fn set_open_unavailable(&mut self, reason: Option<&'static str>) {
        self.open_unavailable = reason;
    }

    pub fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
    }

    /// Adopt inspected metadata without opening or reading a file in the UI.
    pub fn set_datasets(&mut self, filename: String, datasets: Vec<InspectionDataset>) {
        self.filename = Some(filename);
        self.datasets = datasets;
        self.selected = self.datasets.first().map(|dataset| dataset.index);
        self.array = None;
        self.cube.stop();
        self.error = None;
        self.busy = false;
        self.display.invalidate_source_frame();
    }

    /// Clear old pixels while a selected HDU is decoded in the background.
    pub fn begin_loading(&mut self, dataset_index: usize) {
        self.selected = Some(dataset_index);
        self.array = None;
        self.cube.stop();
        self.error = None;
        self.busy = true;
        self.display.invalidate_source_frame();
    }

    /// Adopt a validated owned array from a matching file/read request.
    pub fn adopt_array(&mut self, array: InspectionArray) -> Result<(), String> {
        if self.selected != Some(array.dataset().index) {
            return Err("FITS read does not match the selected HDU".into());
        }
        let metadata = self
            .datasets
            .iter_mut()
            .find(|dataset| dataset.index == array.dataset().index)
            .ok_or("FITS read has no matching inspected HDU")?;
        // The reader reopens and validates the file. Its fresh metadata owns
        // the displayed provenance if the file changed after HDU discovery.
        *metadata = array.dataset().clone();
        self.reset_viewport([array.columns(), array.rows()], false);
        self.array = Some(array);
        self.busy = false;
        self.error = None;
        Ok(())
    }

    fn reset_viewport(&mut self, dimensions: [u32; 2], axis_order_changed: bool) {
        let mut presentation = self.display.presentation();
        if axis_order_changed || presentation.viewport_dimensions != Some(dimensions) {
            presentation.viewport = crate::array_display::Viewport::FULL;
            presentation.viewport_dimensions = Some(dimensions);
            presentation.query_region = None;
            presentation.show_query_statistics = false;
        }
        self.display.restore_presentation(&presentation);
    }

    /// Show a read error without retaining pixels from another dataset.
    pub fn set_error(&mut self, error: String) {
        self.array = None;
        self.cube.stop();
        self.busy = false;
        self.error = Some(error);
        self.display.invalidate_source_frame();
    }

    /// Display controls only; filenames and pixels are never persisted here.
    pub fn presentation(&self) -> ArrayPresentation {
        self.display.presentation()
    }

    /// Restore display preferences without opening any remembered file.
    pub fn restore_presentation(&mut self, saved: &ArrayPresentation) -> bool {
        self.display.restore_presentation(saved);
        true
    }

    /// Render the shared display/settings layout and return local file actions.
    pub fn show_content(
        &mut self,
        ui: &mut egui::Ui,
        content: PanelContent,
    ) -> Vec<InspectionAction> {
        <Self as Panel>::show(self, ui, (), content)
    }

    /// Describe the shared image controls and local axis convention.
    pub fn show_help(&self, ui: &mut egui::Ui) {
        ui.label(
            "By default, X follows FITS axis 1 and Y follows axis 2. Pixel indices are zero-based from the upper left. Cube slice numbers start at 1.",
        );
        self.display.show_controls_help(ui);
    }

    fn show_display(&mut self, ui: &mut egui::Ui, actions: &mut Vec<InspectionAction>) {
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if let Some(array) = &mut self.array {
            if !array.coordinates().is_empty() {
                self.cube.show(ui, array);
            }
            match self.display.show(ui, array, true) {
                Ok(Some(image)) => self.display.show_image_hover(&image, array),
                Ok(None) => {}
                Err(error) => {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
            }
        } else {
            if self.busy {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.weak("Reading local FITS file…");
                    if ui.button("Cancel").clicked() {
                        actions.push(InspectionAction::Cancel);
                    }
                });
            }
            self.display
                .show_waiting(ui, crate::view_panel::DATA_UNAVAILABLE);
        }
    }

    fn show_settings(&mut self, ui: &mut egui::Ui, actions: &mut Vec<InspectionAction>) {
        Section::new("Source")
            .keywords("File Open FITS HDU Primary HDU Local file")
            .matching_child(crate::settings_search::matches_any(
                ui,
                self.datasets.iter().map(|dataset| dataset.name.as_str()),
            ))
            .default_open(true)
            .show(ui, |ui| {
                show_settings_grid(ui, "fits-source", |ui| {
                    ui.label("Source");
                    settings_value(ui, "Local file");
                    ui.end_row();
                    ui.label("File");
                    if let Some(filename) = &self.filename {
                        settings_value(ui, filename);
                    } else {
                        ui.weak("—");
                    }
                    ui.end_row();
                    ui.label("Open");
                    let open = ui.add_enabled(
                        !self.busy && self.open_unavailable.is_none(),
                        egui::Button::new(("Open FITS…", egui::Atom::grow())).min_size(egui::vec2(
                            ui.spacing().combo_width,
                            ui.spacing().interact_size.y,
                        )),
                    );
                    if let Some(reason) = self.open_unavailable {
                        open.on_disabled_hover_text(reason);
                    } else if open.clicked() {
                        actions.push(InspectionAction::OpenFile);
                    }
                    ui.end_row();
                    if !self.datasets.is_empty() {
                        ui.label("HDU");
                        let current = self
                            .datasets
                            .iter()
                            .find(|dataset| Some(dataset.index) == self.selected);
                        let mut selected = self.selected;
                        ui.add_enabled_ui(!self.busy, |ui| {
                            egui::ComboBox::from_id_salt("fits-hdu")
                                .selected_text(current.map_or("—", |dataset| dataset.name.as_str()))
                                .show_ui(ui, |ui| {
                                    for dataset in &self.datasets {
                                        ui.selectable_value(
                                            &mut selected,
                                            Some(dataset.index),
                                            format!("{} · {}", dataset.index, dataset.name),
                                        );
                                    }
                                });
                        });
                        if selected != self.selected
                            && let Some(index) = selected
                        {
                            actions.push(InspectionAction::ReadDataset(index));
                        }
                        ui.end_row();
                    }
                });
            });
        if let Some(array) = &mut self.array
            && !array.coordinates().is_empty()
            && self.cube.show_settings(ui, array)
        {
            let dimensions = [array.columns(), array.rows()];
            self.reset_viewport(dimensions, true);
        }
        let frame = self.array.as_ref().map(|array| array as &dyn ScalarFrame);
        self.display.show_display_settings(ui, frame);
        self.display.show_measurements(ui, false, |_| {});
        self.display.show_histogram_settings(ui, frame);
        self.display.show_export_settings(ui, frame);
        Section::new("Metadata")
            .keywords("Dimensions Type Units HDU Source attributes")
            .show(ui, |ui| {
                if let Some(dataset) = self
                    .datasets
                    .iter()
                    .find(|dataset| Some(dataset.index) == self.selected)
                {
                    show_settings_grid(ui, "fits-metadata", |ui| {
                        for (label, value) in [
                            ("HDU", format!("{} · {}", dataset.index, dataset.name)),
                            (
                                "Dimensions",
                                dataset
                                    .shape
                                    .iter()
                                    .map(usize::to_string)
                                    .collect::<Vec<_>>()
                                    .join(" × "),
                            ),
                            ("Type", dataset.source_type.clone()),
                            (
                                "Units",
                                dataset
                                    .units
                                    .as_deref()
                                    .map(crate::units::display_units)
                                    .map(crate::units::compact_units)
                                    .unwrap_or("—")
                                    .to_owned(),
                            ),
                        ] {
                            ui.label(label);
                            settings_value(ui, &value);
                            ui.end_row();
                        }
                    });
                    if dataset.header.is_empty() {
                        Section::new("Source attributes").show(ui, |ui| {
                            show_settings_grid(ui, "fits-attributes", |ui| {
                                for (key, value) in &dataset.attributes {
                                    ui.label(key);
                                    settings_value(ui, value);
                                    ui.end_row();
                                }
                            });
                        });
                    }
                } else {
                    ui.weak("—");
                }
            });
        if let Some(array) = &self.array
            && !array.dataset().header.is_empty()
        {
            header::show(ui, &array.dataset().header);
        }
    }
}

impl Panel for FitsInspectionPanel {
    type Input<'a> = ();
    type Action = InspectionAction;
    fn show(&mut self, ui: &mut egui::Ui, _: (), content: PanelContent) -> Vec<InspectionAction> {
        let mut actions = Vec::new();
        show_panel_content(
            ui,
            egui::vec2(640.0, 480.0),
            content,
            ui.scope_id().with("fits-inspection"),
            |area, ui| match area {
                PanelArea::Display => self.show_display(ui, &mut actions),
                PanelArea::Settings => {
                    egui::ScrollArea::vertical()
                        .id_salt("fits-settings")
                        .show(ui, |ui| self.show_settings(ui, &mut actions));
                }
            },
        );
        actions
    }
    fn show_help(&self, ui: &mut egui::Ui) {
        FitsInspectionPanel::show_help(self, ui);
    }
}

impl PanelPresentation for FitsInspectionPanel {
    type Presentation = ArrayPresentation;
    fn presentation(&self) -> ArrayPresentation {
        FitsInspectionPanel::presentation(self)
    }
    fn restore_presentation(&mut self, saved: &ArrayPresentation) -> bool {
        FitsInspectionPanel::restore_presentation(self, saved)
    }
}
