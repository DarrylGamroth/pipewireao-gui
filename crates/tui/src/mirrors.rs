use pipewireao_gui::{
    client::{ClientIntent, ClientSnapshot},
    operator_view::{OperatorViewDocument, OperatorViewSpec, instrument::InstrumentDefinition},
    view_panel::{DeformableMirrorSample, DeformableMirrorValues, ViewPanel},
    workspace::{
        PanelTab,
        panel_routing::{PanelRoute, ViewRole},
    },
};

use crate::mirror_settings::{MapSettings, Settings};

#[derive(Default)]
pub struct Mirrors {
    document: Option<OperatorViewDocument>,
    pub views: Vec<ViewPanel>,
    panels: Vec<(usize, ViewRole)>,
    observed: Vec<(usize, DeformableMirrorValues)>,
    active: Vec<usize>,
    selected: usize,
    selected_hidden: bool,
    slots: usize,
    pinned: Vec<usize>,
    pub settings: Option<Settings>,
    displays: Vec<MapSettings>,
    clipping_animating: bool,
    checked_instrument: bool,
    instrument_error: Option<String>,
}

impl Mirrors {
    pub fn new(document: Option<OperatorViewDocument>) -> Self {
        let mut mirrors = Self {
            document,
            ..Self::default()
        };
        mirrors.reset();
        mirrors
    }

    pub fn reset(&mut self) {
        self.views = mirror_views(self.document.as_ref());
        self.panels = mirror_panels(&self.views);
        if self.displays.len() != self.panels.len() {
            self.displays = self
                .panels
                .iter()
                .map(|&(_, role)| MapSettings::new(mirror_product(role)))
                .collect();
        }
        self.observed.clear();
        self.active.clear();
        self.settings = None;
        self.clipping_animating = false;
        self.checked_instrument = false;
        self.instrument_error = None;
    }

    pub fn resolve_instrument(
        &mut self,
        definition: impl FnOnce() -> Result<InstrumentDefinition, String>,
    ) -> Option<OperatorViewDocument> {
        let document = self.document.as_ref()?;
        if self.checked_instrument || !document.requires_instrument() {
            return None;
        }
        self.checked_instrument = true;
        match definition().and_then(|value| document.resolve_instrument(&value, crate::VIEW_LIMITS))
        {
            Ok(resolved) => {
                self.views = mirror_views(Some(&resolved));
                Some(resolved)
            }
            Err(error) => {
                self.instrument_error = Some(error);
                None
            }
        }
    }

    pub fn document(&self) -> Option<&OperatorViewDocument> {
        self.document.as_ref()
    }

    pub fn observe(&mut self, snapshot: &ClientSnapshot, displayed: bool) -> Vec<ClientIntent> {
        let editing = if displayed {
            self.shape_control_view()
        } else {
            None
        };
        let selected = if displayed {
            self.visible_panels()
        } else {
            Vec::new()
        };
        let mut wanted = Vec::new();
        let mut intents = Vec::new();
        for (index, view) in self.views.iter_mut().enumerate() {
            let editor_open = editing == Some(index);
            if !editor_open {
                view.cancel_queued_dm_control_edit();
            }
            let keep_offset = view.dm_control_awaiting_observation();
            let observes = |product| {
                selected.iter().any(|&panel| {
                    let (view, role) = self.panels[panel];
                    view == index && mirror_product(role) == product
                }) || (keep_offset && product == DeformableMirrorValues::EngineeringOffset)
            };
            if DeformableMirrorValues::ALL.into_iter().any(observes) {
                view.update_sources(snapshot);
            }
            for product in DeformableMirrorValues::ALL {
                let key = (index, product);
                if observes(product) {
                    view.request_dm_observation(product, &mut intents);
                    wanted.push(key);
                } else if self.observed.contains(&key) {
                    view.hide_dm_values(product, &mut intents);
                }
            }
        }
        self.observed = wanted;
        self.active = selected;
        intents
    }

    pub fn set_slots(&mut self, slots: usize) {
        self.slots = slots;
    }

    pub fn visible_panels(&self) -> Vec<usize> {
        if self.panels.is_empty() {
            return Vec::new();
        }
        let mut panels = self
            .pinned
            .iter()
            .copied()
            .filter(|&index| index != self.selected)
            .take(self.slots.saturating_sub(1))
            .collect::<Vec<_>>();
        if !self.selected_hidden {
            panels.push(self.selected);
        }
        panels.sort_unstable();
        panels
    }

    pub fn toggle_pin(&mut self) {
        if let Some(index) = self.pinned.iter().position(|&index| index == self.selected) {
            self.pinned.remove(index);
        } else if self.panel_open(self.selected) && self.pinned.len() < 3 {
            self.pinned.push(self.selected);
        }
    }

    pub fn is_pinned(&self, index: usize) -> bool {
        self.pinned.contains(&index)
    }

    pub fn panel_index(&self, tab: &PanelTab) -> Option<usize> {
        let PanelRoute::View(id, role) = tab.route() else {
            return None;
        };
        let role = if role == ViewRole::Primary {
            ViewRole::Values(DeformableMirrorValues::Demanded)
        } else {
            role
        };
        self.panels
            .iter()
            .position(|&(view, product)| self.views[view].id() == id && product == role)
    }

    pub fn panel_open(&self, index: usize) -> bool {
        index < self.panels.len()
            && (index == self.selected && !self.selected_hidden || self.is_pinned(index))
    }

    pub fn hide_panel(&mut self, index: usize) {
        self.pinned.retain(|&pinned| pinned != index);
        if index == self.selected {
            self.close_settings();
            if let Some(next) = self.pinned.first().copied() {
                self.select_panel(next);
            } else {
                self.selected_hidden = true;
            }
        }
    }

    pub fn switch_panel(&mut self, forward: bool) {
        let count = self.panels.len();
        if count > 1 {
            let index = if forward {
                (self.selected + 1) % count
            } else {
                (self.selected + count - 1) % count
            };
            self.select_panel(index);
        }
    }

    pub fn select_panel(&mut self, index: usize) {
        if index >= self.panels.len() {
            return;
        }
        let was_hidden = std::mem::take(&mut self.selected_hidden);
        if index == self.selected && !was_hidden {
            return;
        }
        let (previous, previous_role) = self.panels[self.selected];
        self.selected = index;
        let (view, role) = self.panels[index];
        if role == ViewRole::ShapeControl
            || ((view, role) != (previous, previous_role) && self.settings.is_some())
        {
            self.views[previous].cancel_queued_dm_control_edit();
            self.settings = Some(self.settings_for_panel());
        }
    }

    pub fn select_actuator(&mut self, forward: bool) {
        if let Some(count) = self.sample(self.selected).map(|sample| sample.values.len()) {
            let index = self.actuator(self.selected).min(count);
            let next = if forward {
                (index + 1).min(count - 1)
            } else {
                index.saturating_sub(1)
            };
            self.set_actuator(self.selected, next);
        }
    }

    pub fn actuator(&self, panel: usize) -> usize {
        self.views[self.panels[panel].0]
            .selected_dm_actuator()
            .unwrap_or_default()
    }

    pub fn set_actuator(&mut self, panel: usize, index: usize) {
        self.views[self.panels[panel].0].select_dm_actuator(index);
    }

    pub fn title(&self, panel: usize) -> String {
        let (index, role) = self.panels[panel];
        format!("{} · {}", self.views[index].title(), role.label())
    }

    #[cfg(test)]
    pub fn panel_count(&self) -> usize {
        self.panels.len()
    }

    pub fn has_panels(&self) -> bool {
        !self.panels.is_empty()
    }

    pub fn show_correction_roles(&self) -> bool {
        self.displays
            .get(self.selected)
            .is_some_and(|display| display.presentation.show_correction_roles)
    }

    pub fn toggle_correction_roles(&mut self) {
        if let Some(display) = self.displays.get_mut(self.selected) {
            display.presentation.show_correction_roles =
                !display.presentation.show_correction_roles;
        }
    }

    pub fn display(&self, panel: usize) -> &MapSettings {
        &self.displays[panel]
    }

    pub fn settings_parts(&mut self) -> Option<(&mut Settings, &mut ViewPanel, &mut MapSettings)> {
        let index = self.settings_view()?;
        Some((
            self.settings.as_mut()?,
            &mut self.views[index],
            &mut self.displays[self.selected],
        ))
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn sample(&self, panel: usize) -> Option<DeformableMirrorSample<'_>> {
        let &(index, role) = self.panels.get(panel)?;
        let view = &self.views[index];
        let mut sample = view.native_dm_sample(mirror_product(role))?;
        if role == ViewRole::ShapeControl
            && let Some(control) = view.dm_control_state()
            && control.draft().len() == sample.values.len()
            && control.draft().iter().all(|value| value.is_finite())
        {
            sample.values = control.draft();
        }
        Some(sample)
    }

    pub fn status(&self, panel: usize) -> &str {
        let (index, role) = self.panels[panel];
        self.views[index]
            .native_dm_status(mirror_product(role))
            .or(self.instrument_error.as_deref())
            .unwrap_or("Connect to the configured RTC to load the instrument definition.")
    }

    pub fn settings_view(&self) -> Option<usize> {
        self.settings.as_ref()?;
        Some(self.panels.get(self.selected)?.0)
    }

    pub fn shape_control_view(&self) -> Option<usize> {
        let index = self.settings_view()?;
        (self.panels[self.selected].1 == ViewRole::ShapeControl).then_some(index)
    }

    fn settings_for_panel(&self) -> Settings {
        Settings::new(self.panels[self.selected].1 == ViewRole::ShapeControl)
    }

    pub fn toggle_settings(&mut self) {
        if self.settings.is_some() {
            self.close_settings();
        } else if self.panel_open(self.selected) {
            self.settings = Some(self.settings_for_panel());
        }
    }

    pub fn close_settings(&mut self) {
        if let Some(index) = self.shape_control_view() {
            self.views[index].cancel_queued_dm_control_edit();
        }
        self.settings = None;
    }

    pub fn is_streaming(&self) -> bool {
        self.active
            .iter()
            .any(|&panel| self.sample(panel).is_some())
    }

    pub fn update_clipping(&mut self, time_seconds: f64) -> bool {
        let mut animating = false;
        for &index in &self.active {
            let (view, role) = self.panels[index];
            if mirror_product(role) == DeformableMirrorValues::Demanded {
                animating |= self.views[view].update_dm_clipping(time_seconds);
            }
        }
        // Paint once more when the last marker reaches zero or its panel retires.
        std::mem::replace(&mut self.clipping_animating, animating) || animating
    }

    pub fn clipping_animating(&self) -> bool {
        self.clipping_animating
    }
}

fn mirror_panels(views: &[ViewPanel]) -> Vec<(usize, ViewRole)> {
    let mut panels = Vec::new();
    for (index, view) in views.iter().enumerate() {
        panels.extend(
            DeformableMirrorValues::ALL
                .into_iter()
                .filter(|&product| {
                    view.has_native_dm_product(product)
                        || (view.requires_instrument() && view.has_dm_product_panel(product))
                })
                .map(|product| (index, ViewRole::Values(product))),
        );
        if view.has_dm_shape_control_panel() {
            panels.push((index, ViewRole::ShapeControl));
        }
    }
    panels
}

fn mirror_product(role: ViewRole) -> DeformableMirrorValues {
    match role {
        ViewRole::Primary => DeformableMirrorValues::Demanded,
        ViewRole::ShapeControl => DeformableMirrorValues::EngineeringOffset,
        ViewRole::Values(product) => product,
    }
}

fn mirror_views(document: Option<&OperatorViewDocument>) -> Vec<ViewPanel> {
    document
        .into_iter()
        .flat_map(OperatorViewDocument::views)
        .filter(|spec| matches!(spec, OperatorViewSpec::DeformableMirrorActuatorMap(_)))
        .cloned()
        .map(ViewPanel::new)
        .collect()
}

#[cfg(test)]
pub(crate) mod tests;
