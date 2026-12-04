use pipewireao_gui::{
    client::{ClientIntent, ClientSnapshot},
    operator_view::{OperatorViewDocument, OperatorViewSpec, instrument::InstrumentDefinition},
    view_panel::{DeformableMirrorSample, DeformableMirrorValues, ViewPanel},
};

#[derive(Default)]
pub struct Mirrors {
    document: Option<OperatorViewDocument>,
    pub views: Vec<ViewPanel>,
    panels: Vec<(usize, DeformableMirrorValues)>,
    active: Option<usize>,
    selected: usize,
    pub actuator: usize,
    show_correction_roles: bool,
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
        self.panels = self
            .views
            .iter()
            .enumerate()
            .flat_map(|(index, view)| {
                DeformableMirrorValues::ALL
                    .into_iter()
                    .filter(|&product| {
                        view.has_native_dm_product(product)
                            || (view.requires_instrument() && view.has_dm_product_panel(product))
                    })
                    .map(move |product| (index, product))
            })
            .collect();
        self.active = None;
        self.actuator = 0;
        self.clipping_animating = false;
        self.checked_instrument = false;
        self.instrument_error = None;
    }

    pub fn resolve_instrument(
        &mut self,
        definition: impl FnOnce() -> Result<InstrumentDefinition, String>,
    ) {
        if self.checked_instrument || !self.views.iter().any(ViewPanel::requires_instrument) {
            return;
        }
        self.checked_instrument = true;
        let Some(document) = self.document.as_ref() else {
            return;
        };
        match definition().and_then(|value| document.resolve_instrument(&value, crate::VIEW_LIMITS))
        {
            Ok(resolved) => self.views = mirror_views(Some(&resolved)),
            Err(error) => self.instrument_error = Some(error),
        }
    }

    pub fn observe(&mut self, snapshot: &ClientSnapshot, displayed: bool) -> Vec<ClientIntent> {
        let next = (displayed && self.selected < self.panels.len()).then_some(self.selected);
        let mut intents = Vec::new();
        if self.active != next
            && let Some(index) = self.active
        {
            let (view, product) = self.panels[index];
            self.views[view].hide_dm_values(product, &mut intents);
        }
        self.active = next;
        if let Some(index) = next {
            let (view, product) = self.panels[index];
            let view = &mut self.views[view];
            view.update_sources(snapshot);
            view.request_dm_observation(product, &mut intents);
        }
        intents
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
        if index < self.panels.len() && index != self.selected {
            self.selected = index;
            self.actuator = 0;
        }
    }

    pub fn select_actuator(&mut self, forward: bool) {
        if let Some(sample) = self.sample() {
            self.actuator = if forward {
                (self.actuator + 1).min(sample.values.len() - 1)
            } else {
                self.actuator.saturating_sub(1)
            };
        }
    }

    pub fn titles(&self) -> impl Iterator<Item = String> + '_ {
        self.panels
            .iter()
            .map(|&(index, product)| format!("{} · {}", self.views[index].title(), product.label()))
    }

    pub fn has_panels(&self) -> bool {
        !self.panels.is_empty()
    }

    pub fn show_correction_roles(&self) -> bool {
        self.show_correction_roles
    }

    pub fn toggle_correction_roles(&mut self) {
        self.show_correction_roles = !self.show_correction_roles;
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn sample(&self) -> Option<DeformableMirrorSample<'_>> {
        let &(index, product) = self.panels.get(self.selected)?;
        self.views[index].native_dm_sample(product)
    }

    pub fn status(&self) -> &str {
        let Some(&(index, product)) = self.panels.get(self.selected) else {
            return "Open a view configuration with live DM panels using --view-config.";
        };
        let view = &self.views[index];
        if let Some(status) = view.native_dm_status(product) {
            return status;
        }
        self.instrument_error
            .as_deref()
            .unwrap_or("Connect to the configured RTC to load the instrument definition.")
    }

    pub fn is_streaming(&self) -> bool {
        self.active.is_some() && self.sample().is_some()
    }

    pub fn update_clipping(&mut self, time_seconds: f64) -> bool {
        let animating = self.active.is_some_and(|index| {
            let (view, product) = self.panels[index];
            product == DeformableMirrorValues::Demanded
                && self.views[view].update_dm_clipping(time_seconds)
        });
        // Paint once more when the last marker reaches zero or its panel retires.
        std::mem::replace(&mut self.clipping_animating, animating) || animating
    }

    pub fn clipping_animating(&self) -> bool {
        self.clipping_animating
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
mod tests;
