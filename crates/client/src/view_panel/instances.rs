//! Each configured view owns its observation identity and shared selection.
//! Extra tabs keep independent display settings, history and graphics caches.
use super::{
    DeformableMirrorPresentation, DeformableMirrorValues, OperatorViewSpec, PanelContent,
    TimeSeriesPresentation, ViewPanel, ViewPanelOptions, ViewState, WfsOverlayPresentation,
    deformable_mirror::SurfaceCopy, wfs_overlay::WfsOverlay,
};
use crate::{
    array_display::{ArrayDisplay, ArrayPresentation},
    client::{ClientIntent, ClientSnapshot},
    workspace::{PanelTab, WfsDisplay, arrange::MAX_PANELS, instance_tab, panel_routing::ViewRole},
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub enum SavedDisplay {
    Image {
        mode: WfsDisplay,
        image: Box<ArrayPresentation>,
        outline: bool,
        layers: Option<WfsOverlayPresentation>,
    },
    Mirror {
        presentation: DeformableMirrorPresentation,
        #[serde(default)]
        compact: bool,
    },
    Chart(Box<TimeSeriesPresentation>),
}

pub(super) struct ImageCopy {
    mode: WfsDisplay,
    image: ArrayDisplay,
    outline: bool,
    layers: Option<WfsOverlayPresentation>,
    drag: Option<(f64, f64)>,
}

pub(super) enum DisplayCopy {
    Image(Box<ImageCopy>),
    Mirror(SurfaceCopy),
    Chart(Box<ViewPanel>),
}

impl DisplayCopy {
    fn save(&self) -> SavedDisplay {
        match self {
            Self::Image(copy) => SavedDisplay::Image {
                mode: copy.mode,
                image: Box::new(copy.image.presentation()),
                outline: copy.outline,
                layers: copy.layers.clone(),
            },
            Self::Mirror(copy) => SavedDisplay::Mirror {
                presentation: copy.presentation(),
                compact: false,
            },
            Self::Chart(chart) => chart
                .primary_display(ViewRole::Primary)
                .expect("chart display"),
        }
    }
}

fn pixels(
    state: &mut ViewState,
) -> Option<(
    &mut ArrayDisplay,
    Option<&mut WfsOverlay>,
    Option<&mut bool>,
)> {
    match state {
        ViewState::NdArray { panel, .. } if panel.metadata_indicator.is_none() => Some((
            &mut panel.display,
            panel.overlay.as_deref_mut(),
            Some(&mut panel.show_pixel_outline),
        )),
        ViewState::VideoSource { panel, .. } => {
            Some((&mut panel.display, panel.overlay.as_deref_mut(), None))
        }
        _ => None,
    }
}

impl ViewPanel {
    /// Rebuild the display registry on a new instrument generation. Never
    /// retain a sample, session identity, control draft or history here.
    pub fn restore_from(&mut self, previous: &Self) {
        if self.id() == previous.id()
            && self.kind() == previous.kind()
            && let Some(presentation) = previous.presentation()
            && self.restore_presentation(&presentation)
        {
            self.restore_displays(&previous.saved_displays());
        }
    }

    pub fn copy_count(&self) -> u16 {
        self.copies.len() as u16
    }

    fn copy_at(&self, index: u16) -> Option<&DisplayCopy> {
        self.copies.get(usize::from(index.checked_sub(1)?))
    }

    pub fn mirror_values(&self, role: ViewRole) -> Option<DeformableMirrorValues> {
        match role {
            ViewRole::Primary if self.has_dm_panels() => Some(DeformableMirrorValues::Demanded),
            ViewRole::Values(product) => Some(product),
            ViewRole::Instance(index) => match self.copy_at(index)? {
                DisplayCopy::Mirror(copy) => Some(copy.values()),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn wfs_display(&self, instance: u16) -> Option<WfsDisplay> {
        let overlay = self.overlay()?;
        crate::workspace::wfs_products(Some(overlay.spec()))?;
        if instance == 0 {
            return Some(overlay.mode);
        }
        match self.copy_at(instance)? {
            DisplayCopy::Image(copy) => Some(copy.mode),
            _ => None,
        }
    }

    pub fn chart(&self, index: u16) -> Option<&Self> {
        if index == 0 {
            return matches!(self.state, ViewState::TimeSeries { .. }).then_some(self);
        }
        match self.copy_at(index)? {
            DisplayCopy::Chart(view) => Some(view),
            _ => None,
        }
    }

    pub fn chart_mut(&mut self, index: u16) -> Option<&mut Self> {
        if index == 0 {
            return matches!(self.state, ViewState::TimeSeries { .. }).then_some(self);
        }
        match self.copies.get_mut(usize::from(index - 1))? {
            DisplayCopy::Chart(view) => Some(view),
            _ => None,
        }
    }

    /// Changing the input affects the whole chart group. Use the existing
    /// source transition so ranges and histories from other units are reset.
    pub fn sync_chart_source(&mut self, index: u16, snapshot: &ClientSnapshot) {
        let Some(ViewState::TimeSeries { panel, .. }) = self.chart(index).map(|v| &v.state) else {
            return;
        };
        let selected = panel.selection().clone();
        for i in 0..=self.copy_count() {
            if let Some(ViewState::TimeSeries { spec, panel }) =
                self.chart_mut(i).map(|v| &mut v.state)
                && panel.selection() != &selected
            {
                panel.select_source(selected.clone(), spec, snapshot);
            }
        }
    }

    pub fn can_add_view(&self, role: ViewRole) -> bool {
        if self.copies.len() + 1 >= MAX_PANELS
            || self.added.is_some()
            || role == ViewRole::ShapeControl
        {
            return false;
        }
        if matches!(role, ViewRole::Values(_)) && !self.has_dm_panels() {
            return false;
        }
        if let ViewRole::Instance(index) = role {
            return self.copy_at(index).is_some();
        }
        match &self.state {
            ViewState::TimeSeries { spec, .. } => spec.indicator().is_none(),
            ViewState::VideoSource { .. } => true,
            ViewState::NdArray { panel, .. } => panel.metadata_indicator.is_none(),
            ViewState::DeformableMirror { .. } => self
                .mirror_values(role)
                .is_some_and(|v| self.has_dm_product_panel(v)),
            _ => false,
        }
    }

    fn primary_display(&self, role: ViewRole) -> Option<SavedDisplay> {
        let (image, outline) = match &self.state {
            ViewState::NdArray { panel, .. } => (&panel.display, panel.show_pixel_outline),
            ViewState::VideoSource { panel, .. } => (&panel.display, false),
            ViewState::TimeSeries { panel, .. } => {
                return Some(SavedDisplay::Chart(Box::new(panel.presentation())));
            }
            ViewState::DeformableMirror { panel, .. } => {
                return Some(SavedDisplay::Mirror {
                    presentation: panel.values_presentation(self.mirror_values(role)?),
                    compact: false,
                });
            }
            _ => return None,
        };
        Some(SavedDisplay::Image {
            mode: self.wfs_display(0).unwrap_or_default(),
            image: Box::new(image.presentation()),
            outline,
            layers: self.overlay().map(WfsOverlay::presentation),
        })
    }

    pub fn saved_charts(&self) -> Vec<SavedDisplay> {
        self.primary_display(ViewRole::Primary)
            .into_iter()
            .chain(self.copies.iter().map(DisplayCopy::save))
            .collect()
    }

    pub fn restore_charts(&mut self, displays: &[SavedDisplay]) {
        if let Some((SavedDisplay::Chart(saved), copies)) = displays.split_first()
            && let ViewState::TimeSeries { panel, spec } = &mut self.state
            && panel.restore(saved, spec)
        {
            self.restore_displays(copies);
        }
    }

    pub fn saved_displays(&self) -> Vec<SavedDisplay> {
        self.copies.iter().map(DisplayCopy::save).collect()
    }

    pub fn restore_displays(&mut self, saved: &[SavedDisplay]) {
        self.copies.clear();
        self.added = None;
        for display in saved {
            if self.append_display(display).is_none() {
                break;
            }
        }
    }

    fn append_display(&mut self, saved: &SavedDisplay) -> Option<PanelTab> {
        if self.copies.len() + 1 >= MAX_PANELS {
            return None;
        }
        let instance = self.copy_count() + 1;
        let copy = match saved {
            SavedDisplay::Image {
                mode,
                image,
                outline,
                layers,
            } => {
                let (display, overlay, _) = pixels(&mut self.state)?;
                let layers = match (overlay, layers) {
                    (None, None) => None,
                    (Some(overlay), Some(saved)) => Some(overlay.normalized_layers(saved)?),
                    _ => return None,
                };
                DisplayCopy::Image(Box::new(ImageCopy {
                    mode: *mode,
                    image: display.copy_with_settings(image),
                    outline: *outline,
                    layers,
                    drag: None,
                }))
            }
            SavedDisplay::Mirror {
                presentation: saved,
                ..
            } if self.has_dm_product_panel(saved.values) => {
                let id = format!("{}-copy-{instance}", self.id());
                DisplayCopy::Mirror(self.dm()?.copy_surface(&id, saved))
            }
            SavedDisplay::Chart(saved) => {
                let ViewState::TimeSeries { spec, panel } = &self.state else {
                    return None;
                };
                if spec.indicator().is_some() || &saved.selected_source != panel.selection() {
                    return None;
                }
                let mut chart = Self::new(OperatorViewSpec::TimeSeries(spec.clone()));
                let ViewState::TimeSeries { spec, panel } = &mut chart.state else {
                    unreachable!()
                };
                if !panel.restore(saved, spec) {
                    return None;
                }
                DisplayCopy::Chart(Box::new(chart))
            }
            _ => return None,
        };
        self.copies.push(copy);
        Some(instance_tab(self.id(), instance))
    }

    pub fn add_view(&mut self, role: ViewRole) -> Option<PanelTab> {
        if !self.can_add_view(role) {
            return None;
        }
        let mut saved = match role {
            ViewRole::Instance(index) => self.copy_at(index)?.save(),
            _ => self.primary_display(role)?,
        };
        if let SavedDisplay::Image { mode, .. } = &mut saved
            && self.wfs_display(0).is_some()
        {
            *mode = mode.cycle(false);
        }
        self.append_display(&saved)
    }

    pub fn take_added_view(&mut self) -> Option<PanelTab> {
        self.added.take()
    }

    // Only presentation state moves. The same renderer, binding, source
    // selection, readout and command owner serve every image or surface.
    fn exchange_display(&mut self, instance: u16) {
        let Some(i) = instance.checked_sub(1) else {
            return;
        };
        match &mut self.copies[usize::from(i)] {
            DisplayCopy::Image(copy) => {
                let Some((image, overlay, outline)) = pixels(&mut self.state) else {
                    return;
                };
                std::mem::swap(image, &mut copy.image);
                if let Some(outline) = outline {
                    std::mem::swap(outline, &mut copy.outline);
                }
                if let (Some(overlay), Some(layers)) = (overlay, &mut copy.layers) {
                    std::mem::swap(&mut overlay.presentation, layers);
                    std::mem::swap(overlay.flux_drag_start.get_mut(), &mut copy.drag);
                    std::mem::swap(&mut overlay.mode, &mut copy.mode);
                }
            }
            DisplayCopy::Mirror(copy) => {
                if let ViewState::DeformableMirror { panel, .. } = &mut self.state {
                    panel.exchange_surface(copy)
                }
            }
            DisplayCopy::Chart(_) => {}
        }
    }

    pub(crate) fn show_instance(
        &mut self,
        ui: &mut egui::Ui,
        role: ViewRole,
        snapshot: &ClientSnapshot,
        options: ViewPanelOptions,
        intents: &mut Vec<ClientIntent>,
    ) {
        let instance = role.instance();
        if instance > self.copy_count() {
            return;
        }
        let id = egui::Id::unique(("operator-view-instance", self.id(), instance));
        let settings = options.content != PanelContent::Display;
        if role == ViewRole::Primary && !settings && self.wfs_display(0).is_none() {
            self.show_content(ui, snapshot, options, intents);
            return;
        }
        let mut mode = self.wfs_display(instance);
        let values = self.mirror_values(role);
        self.exchange_display(instance);
        let mut add = false;
        ui.push_id(id, |ui| {
            if settings && (mode.is_some() || self.can_add_view(role)) {
                ui.horizontal_wrapped(|ui| {
                    if let Some(display) = &mut mode {
                        let label = ui.label("Display");
                        egui::ComboBox::from_id_salt("shwfs-display")
                            .selected_text(display.label())
                            .show_ui(ui, |ui| {
                                for choice in WfsDisplay::ALL {
                                    ui.selectable_value(display, choice, choice.label());
                                }
                            })
                            .response
                            .labelled_by(label.id);
                        self.overlay_mut().unwrap().mode = *display;
                    }
                    add = ui
                        .add_enabled(self.can_add_view(role), egui::Button::new("Add view"))
                        .on_hover_text(
                            "Open another view with independent settings on the same source.",
                        )
                        .clicked();
                });
                ui.separator();
            }
            if let Some(values) = values {
                if role == ViewRole::Primary {
                    self.show_content(ui, snapshot, options, intents);
                } else {
                    self.show_dm_values_content(ui, values, options.content);
                }
            } else if let Some(display @ (WfsDisplay::Flux | WfsDisplay::Slopes)) = mode {
                self.show_wfs_product(ui, display, snapshot, options.content);
            } else if let Some(chart) = self.chart_mut(instance) {
                chart.show_content_at(ui, snapshot, options, id, intents);
                if settings {
                    self.sync_chart_source(instance, snapshot);
                }
            } else {
                self.show_content_at(ui, snapshot, options, id, intents);
            }
        });
        self.exchange_display(instance);
        if add {
            self.added = self.add_view(role);
        }
    }
}
