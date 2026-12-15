use pipewireao_gui::{
    client::{ClientIntent, ClientSnapshot},
    operator_view::{OperatorViewDocument, OperatorViewSpec, instrument::InstrumentDefinition},
    view_panel::{DeformableMirrorSample, DeformableMirrorValues, ViewPanel},
    workspace::{
        PanelTab,
        panel_routing::{PanelRoute, ViewRole},
        view_tabs,
    },
};

use crate::{
    mirror_settings::{MapSettings, Settings},
    view::MapScale,
};
use pipewireao_gui::view_panel::SavedDisplay;

#[derive(Default)]
pub struct Mirrors {
    document: Option<OperatorViewDocument>,
    pub views: Vec<ViewPanel>,
    panels: Vec<(usize, ViewRole)>,
    observed: Vec<(usize, DeformableMirrorValues)>,
    active: Vec<usize>,
    selected: usize,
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
        self.replace_views(mirror_views(self.document.as_ref()));
        if self.panels.is_empty() {
            self.panels = mirror_panels(&self.views);
            self.displays = self
                .panels
                .iter()
                .map(|&(view, role)| MapSettings::new(mirror_product(&self.views[view], role)))
                .collect();
        }
        self.observed.clear();
        self.active.clear();
        for display in &mut self.displays {
            *display.meter.get_mut() = Default::default();
        }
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
                self.replace_views(mirror_views(Some(&resolved)));
                Some(resolved)
            }
            Err(error) => {
                self.instrument_error = Some(error);
                None
            }
        }
    }

    fn replace_views(&mut self, mut views: Vec<ViewPanel>) {
        for (old, new) in self.views.iter().zip(&mut views) {
            if old.id() == new.id() {
                new.restore_displays(&old.saved_displays());
            }
        }
        self.views = views;
    }

    pub fn can_add_view(&self, index: usize) -> bool {
        self.panels
            .get(index)
            .is_some_and(|&(v, role)| self.views[v].can_add_view(role))
    }

    pub fn add_view(&mut self, index: usize) -> Option<usize> {
        let (view, role) = *self.panels.get(index)?;
        self.views[view].add_view(role)?;
        self.panels
            .push((view, ViewRole::Instance(self.views[view].copy_count())));
        self.displays.push(self.displays[index].clone());
        Some(self.panels.len() - 1)
    }

    pub fn is_copy(&self, index: usize) -> bool {
        matches!(self.panels.get(index), Some((_, ViewRole::Instance(_))))
    }

    pub fn remove_view(
        &mut self,
        index: usize,
    ) -> Option<pipewireao_gui::workspace::arrange::RemovedView> {
        let &(v, ViewRole::Instance(instance)) = self.panels.get(index)? else {
            return None;
        };
        let removed = self.views[v].remove_view(instance)?;
        self.panels.remove(index);
        self.displays.remove(index);
        for (source, role) in &mut self.panels {
            if *source == v
                && let ViewRole::Instance(i) = role
                && *i > instance
            {
                *i -= 1;
            }
        }
        crate::workspace::remove_index(&mut self.active, index);
        if self.selected == index {
            self.settings = None;
            self.selected = self
                .panels
                .iter()
                .position(|(source, _)| *source == v)
                .unwrap();
        } else if self.selected > index {
            self.selected -= 1;
        }
        Some(removed)
    }

    pub fn saved_views(&self) -> pipewireao_gui::workspace::arrange::LinkedViews {
        self.views
            .iter()
            .enumerate()
            .filter(|(_, view)| view.copy_count() > 0)
            .map(|(v, view)| {
                let saved = self
                    .panels
                    .iter()
                    .zip(&self.displays)
                    .filter(|((id, role), _)| *id == v && matches!(role, ViewRole::Instance(_)))
                    .map(|(_, map)| SavedDisplay::Mirror {
                        presentation: map.presentation.clone(),
                        compact: matches!(map.scale, MapScale::Compact),
                    })
                    .collect();
                (view.id().to_owned(), saved)
            })
            .collect()
    }

    pub fn restore_maps(&mut self, maps: &[pipewireao_gui::workspace::arrange::MirrorMap]) {
        for map in maps {
            if let Some(index) = self.panel_index(&map.tab)
                && !self.is_copy(index)
                && self.displays[index].presentation.values == map.presentation.values
            {
                let display = &mut self.displays[index];
                display.presentation = map.presentation.clone().normalized();
                display.scale = if map.compact {
                    MapScale::Compact
                } else {
                    MapScale::Fit
                };
            }
        }
    }

    pub fn restore_views(&mut self, saved: &pipewireao_gui::workspace::arrange::LinkedViews) {
        for (index, view) in self.views.iter_mut().enumerate() {
            if let Some(displays) = saved.get(view.id()) {
                view.restore_displays(displays);
                for (i, (saved, normalized)) in
                    displays.iter().zip(view.saved_displays()).enumerate()
                {
                    if let (
                        SavedDisplay::Mirror { compact, .. },
                        SavedDisplay::Mirror { presentation, .. },
                    ) = (saved, normalized)
                    {
                        self.panels.push((index, ViewRole::Instance(i as u16 + 1)));
                        let mut map = MapSettings::new(presentation.values);
                        map.presentation = presentation;
                        if *compact {
                            map.scale = MapScale::Compact;
                        }
                        self.displays.push(map);
                    }
                }
            }
        }
    }

    pub fn document(&self) -> Option<&OperatorViewDocument> {
        self.document.as_ref()
    }

    pub fn observe(&mut self, snapshot: &ClientSnapshot, visible: Vec<usize>) -> Vec<ClientIntent> {
        let editing = self
            .shape_control_view()
            .filter(|_| visible.contains(&self.selected));
        let mut wanted = Vec::new();
        let mut intents = Vec::new();
        for (index, view) in self.views.iter_mut().enumerate() {
            let editor_open = editing == Some(index);
            if !editor_open {
                view.cancel_queued_dm_control_edit();
            }
            let keep_offset = view.dm_control_awaiting_observation();
            let observes = |product| {
                visible.iter().any(|&panel| {
                    self.panels[panel].0 == index
                        && self.displays[panel].presentation.values == product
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
        for &panel in &self.active {
            if !visible.contains(&panel) {
                *self.displays[panel].meter.get_mut() = Default::default();
            }
        }
        self.observed = wanted;
        self.active = visible;
        intents
    }

    pub fn panel_index(&self, tab: &PanelTab) -> Option<usize> {
        let PanelRoute::View(id, role) = tab.route() else {
            return None;
        };
        self.panels
            .iter()
            .position(|&(view, product)| self.views[view].id() == id && product == role)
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
        if index == self.selected {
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
        let view = &self.views[index];
        let title = role.title(view);
        if view
            .product_health(mirror_product(view, role))
            .is_some_and(|h| h.stale())
        {
            format!("{title} · Stale")
        } else {
            title
        }
    }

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

    pub fn chart_presets(
        &self,
        i: usize,
        snapshot: &ClientSnapshot,
    ) -> Vec<(
        pipewireao_gui::view_panel::ChartKind,
        pipewireao_gui::view_panel::ChartSource,
        String,
    )> {
        pipewireao_gui::view_panel::ChartSource::mirror(snapshot, &self.views[self.panels[i].0])
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn sample(&self, panel: usize) -> Option<DeformableMirrorSample<'_>> {
        let &(index, role) = self.panels.get(panel)?;
        mirror_sample(
            &self.views[index],
            mirror_product(&self.views[index], role),
            role == ViewRole::ShapeControl,
        )
    }

    pub fn status(&self, panel: usize) -> &str {
        let (index, role) = self.panels[panel];
        self.views[index]
            .native_dm_status(mirror_product(&self.views[index], role))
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
        } else if self.has_panels() {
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

    pub fn meters_settling(&self) -> bool {
        self.active
            .iter()
            .any(|&p| self.displays[p].meter.borrow().is_settling())
    }

    pub fn is_draft(&self, panel: usize) -> bool {
        self.panels[panel].1 == ViewRole::ShapeControl
    }

    pub fn update_clipping(&mut self, time_seconds: f64) -> bool {
        let mut animating = false;
        for &index in &self.active {
            let (view, role) = self.panels[index];
            if mirror_product(&self.views[view], role) == DeformableMirrorValues::Demanded {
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
        let mut shape_control = None;
        for tab in view_tabs(view) {
            let PanelRoute::View(_, role) = tab.route() else {
                continue;
            };
            if role == ViewRole::ShapeControl {
                // Keep the editor after the surface panels when cycling at the terminal.
                shape_control = Some((index, role));
            } else if view.requires_instrument()
                || view.has_native_dm_product(mirror_product(view, role))
            {
                panels.push((index, role));
            }
        }
        panels.extend(shape_control);
    }
    panels
}

pub(crate) fn mirror_sample(
    view: &ViewPanel,
    product: DeformableMirrorValues,
    shape_control: bool,
) -> Option<DeformableMirrorSample<'_>> {
    let mut sample = view.native_dm_sample(product)?;
    if shape_control
        && let Some(control) = view.dm_control_state()
        && control.draft().len() == sample.values.len()
        && control.draft().iter().all(|value| value.is_finite())
    {
        sample.values = control.draft();
    }
    Some(sample)
}

fn mirror_product(view: &ViewPanel, role: ViewRole) -> DeformableMirrorValues {
    if role == ViewRole::ShapeControl {
        DeformableMirrorValues::EngineeringOffset
    } else {
        view.mirror_values(role).expect("registered surface")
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
