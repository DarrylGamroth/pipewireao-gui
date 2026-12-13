//! Target-neutral editor for generic advertised `PropInfo`/`Props` controls.

mod rtc;
pub use rtc::{
    RtcPropertyDrafts, RtcScalarProposal, observed_rtc_control, rtc_graph_controls,
    validate_property_value, validate_rtc_scalar,
};
pub(crate) mod rtc_controls;
pub(crate) use rtc_controls::RtcPropertyEditor;

use std::collections::BTreeMap;

use egui;

use crate::client::{
    ClientIntent, DraftSubmissionState, FloatStorage, ObservedPropertyValue, PropInfoSnapshot,
    PropertyKey, PropertyRole, PropertyShape, PropertySnapshot, PropertyValue, PropertyVisibility,
    RequestStage, SourceControlSnapshot,
};
use crate::settings_search;
use crate::view_panel::layout::{settings_label, settings_label_width, show_settings_grid};

impl PropertyVisibility {
    /// Visibility levels that can be selected in Settings.
    pub const SELECTABLE: [Self; 3] = [Self::Beginner, Self::Expert, Self::Guru];

    /// Label shared by the property editors.
    pub fn label(self) -> &'static str {
        match self {
            Self::Beginner => "Beginner",
            Self::Expert => "Expert",
            Self::Guru => "Guru",
            Self::Invisible => "Invisible",
        }
    }

    fn shown_at(self, selected: Self) -> bool {
        self != Self::Invisible && self <= selected
    }
}

/// Advertised property groups and their indices into the source snapshot.
#[derive(Default)]
pub struct PropertyTree {
    pub entries: Vec<usize>,
    pub children: BTreeMap<String, PropertyTree>,
}

#[derive(Clone, Copy)]
struct PropertyTreeOptions {
    searching: bool,
    flatten_controls: bool,
    show_tooltips: bool,
    direct_engineering_access: bool,
}

#[derive(Default)]
struct PropertyEdits {
    completed: Vec<PropertyKey>,
    shown: Vec<PropertyKey>,
    started: Vec<PropertyKey>,
}

pub struct PropertyEditor {
    search: String,
    visibility: PropertyVisibility,
}

impl Default for PropertyEditor {
    fn default() -> Self {
        Self {
            search: String::new(),
            visibility: PropertyVisibility::Beginner,
        }
    }
}

impl PropertyEditor {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn matches_settings(
        &self,
        ui: &egui::Ui,
        controls: Option<&SourceControlSnapshot>,
    ) -> bool {
        settings_search::query(ui).is_some_and(|query| {
            !query.is_empty()
                && controls.is_some_and(|controls| {
                    controls
                        .properties
                        .iter()
                        .any(|property| property_matches(&property.info, self.visibility, query))
                })
        })
    }

    /// The caller owns the bounded scroll viewport for these controls.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        view_id: &str,
        controls: Option<&SourceControlSnapshot>,
        show_tooltips: bool,
        direct_engineering_access: bool,
        intents: &mut Vec<ClientIntent>,
    ) {
        self.show_with_commits(
            ui,
            view_id,
            controls,
            PropertyTreeOptions {
                searching: false,
                flatten_controls: false,
                show_tooltips,
                direct_engineering_access,
            },
            intents,
        );
    }

    fn show_with_commits(
        &mut self,
        ui: &mut egui::Ui,
        view_id: &str,
        controls: Option<&SourceControlSnapshot>,
        options: PropertyTreeOptions,
        intents: &mut Vec<ClientIntent>,
    ) -> PropertyEdits {
        let mut completed = PropertyEdits::default();
        ui.push_id(("source-controls", view_id), |ui| {
            self.show_scoped(ui, controls, options, intents, &mut completed);
        });
        completed
    }

    fn show_scoped(
        &mut self,
        ui: &mut egui::Ui,
        controls: Option<&SourceControlSnapshot>,
        mut options: PropertyTreeOptions,
        intents: &mut Vec<ClientIntent>,
        completed: &mut PropertyEdits,
    ) {
        ui.separator();
        if controls.is_some_and(|controls| {
            controls
                .properties
                .iter()
                .any(|property| property.info.visibility.is_some())
        }) {
            let visibility = show_settings_grid(ui, "source-control-visibility-grid", |ui| {
                let label = ui.label("Visibility");
                let response = egui::ComboBox::from_id_salt("source-control-visibility")
                    .truncate()
                    .selected_text(self.visibility.label())
                    .show_ui(ui, |ui| {
                        for visibility in PropertyVisibility::SELECTABLE {
                            ui.selectable_value(
                                &mut self.visibility,
                                visibility,
                                visibility.label(),
                            );
                        }
                    })
                    .response
                    .labelled_by(label.id);
                ui.end_row();
                response
            });
            if options.show_tooltips {
                visibility.on_hover_text(
                    "Beginner shows basic controls. Expert and Guru include the lower levels.",
                );
            }
        }
        let settings_query = settings_search::query(ui).map(str::to_owned);
        if settings_query.is_none() {
            ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Search properties"));
        }

        let Some(controls) = controls else {
            ui.label("No advertised properties.");
            return;
        };
        if let Some(diagnostic) = &controls.diagnostic {
            ui.colored_label(ui.visuals().error_fg_color, diagnostic);
        }
        if controls.properties.is_empty() {
            ui.label("No advertised properties.");
            return;
        }

        let shared_search = settings_query.is_some();
        let search = settings_query.unwrap_or_else(|| self.search.to_lowercase());
        let tree = property_tree(controls, self.visibility, &search);
        options.searching = !search.is_empty();
        if shared_search {
            if tree.entries.is_empty() && tree.children.is_empty() {
                return;
            }
            settings_search::found(ui);
        }
        show_tree(ui, &tree, controls, "", options, intents, completed);
    }
}

/// Group visible properties by their advertised metadata.
pub fn property_tree(
    controls: &SourceControlSnapshot,
    visibility: PropertyVisibility,
    search: &str,
) -> PropertyTree {
    let mut root = PropertyTree::default();
    for (index, property) in controls.properties.iter().enumerate() {
        if !property_matches(&property.info, visibility, search) {
            continue;
        }
        let group = property.info.group.as_deref().unwrap_or(&[]);
        let mut branch = &mut root;
        if group.is_empty() {
            branch = branch.children.entry("General".to_owned()).or_default();
        } else {
            for category in group {
                branch = branch.children.entry(category.clone()).or_default();
            }
        }
        branch.entries.push(index);
    }
    root
}

fn property_matches(info: &PropInfoSnapshot, visibility: PropertyVisibility, query: &str) -> bool {
    if !info
        .visibility
        .unwrap_or(PropertyVisibility::Beginner)
        .shown_at(visibility)
    {
        return false;
    }
    if query.is_empty() {
        return true;
    }
    [
        info.name.as_str(),
        property_display_name(info),
        info.description.as_deref().unwrap_or_default(),
        &info.group.as_deref().unwrap_or_default().join("/"),
    ]
    .into_iter()
    .any(|text| settings_search::matches(query, text))
}

fn show_tree(
    ui: &mut egui::Ui,
    tree: &PropertyTree,
    controls: &SourceControlSnapshot,
    path: &str,
    options: PropertyTreeOptions,
    intents: &mut Vec<ClientIntent>,
    completed: &mut PropertyEdits,
) {
    if !tree.entries.is_empty() {
        let grid_path = if path.is_empty() { "root" } else { path };
        let label_width = settings_label_width(ui.available_width());
        show_settings_grid(ui, ("source-control-properties", grid_path), |ui| {
            for index in &tree.entries {
                show_entry(
                    ui,
                    controls,
                    &controls.properties[*index],
                    label_width,
                    options,
                    intents,
                    completed,
                );
            }
        });
    }
    for (category, child) in &tree.children {
        let child_path = if path.is_empty() {
            category.clone()
        } else {
            format!("{path}/{category}")
        };
        if options.flatten_controls && category == "Controls" && !path.is_empty() {
            show_tree(
                ui,
                child,
                controls,
                &child_path,
                options,
                intents,
                completed,
            );
            continue;
        }
        egui::CollapsingHeader::new(category)
            .id_salt(("source-control-category", &child_path))
            .open(options.searching.then_some(true))
            .show(ui, |ui| {
                show_tree(
                    ui,
                    child,
                    controls,
                    &child_path,
                    options,
                    intents,
                    completed,
                );
            });
    }
}

fn show_entry(
    ui: &mut egui::Ui,
    controls: &SourceControlSnapshot,
    property: &PropertySnapshot,
    label_width: f32,
    options: PropertyTreeOptions,
    intents: &mut Vec<ClientIntent>,
    completed: &mut PropertyEdits,
) {
    completed.shown.push(property.info.key.clone());
    let label = settings_label(ui, property_display_name(&property.info), label_width);
    let scope = property_scope_id(ui.scope_id(), controls, &property.info.key);
    let (value, state, changed) = ui
        .scope_builder(
            egui::UiBuilder::new()
                .scope_id(scope)
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| {
                let (value, changed) = show_value(ui, property, options.direct_engineering_access);
                let state = (property_state(property) != "observed")
                    .then(|| ui.weak(property_state(property)));
                (value, state, changed)
            },
        )
        .inner;
    ui.end_row();

    if value.is_pointer_button_down_on() || value.gained_focus() {
        completed.started.push(property.info.key.clone());
    }
    if value.enabled()
        && options.direct_engineering_access
        && property.info.writable
        && edit_finished(ui, &value, &property.info.shape)
    {
        completed.completed.push(property.info.key.clone());
    }
    if options.show_tooltips {
        let response = if let Some(state) = state {
            value.union(state)
        } else {
            value
        };
        label
            .union(response)
            .on_hover_text(property_tooltip(&property.info));
    }
    if let Some(value) = changed {
        intents.push(ClientIntent::UpdatePropertyDraft {
            source: controls.source,
            prop_info_revision: controls.prop_info_revision,
            base_props_revision: controls.props_revision,
            key: property.info.key.clone(),
            value,
        });
    }
}

fn property_scope_id(
    parent: egui::Id,
    controls: &SourceControlSnapshot,
    key: &PropertyKey,
) -> egui::Id {
    // Input queued for a previous frame must follow its advertised property, not its row.
    parent.with((controls.source, controls.prop_info_revision, key))
}

fn edit_finished(ui: &egui::Ui, response: &egui::Response, shape: &PropertyShape) -> bool {
    if matches!(
        shape,
        PropertyShape::Boolean { .. } | PropertyShape::Enumeration { .. }
    ) {
        response.changed()
    } else {
        !ui.input(|input| input.key_pressed(egui::Key::Escape))
            && (response.drag_stopped()
                || response.lost_focus()
                || (response.has_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter))))
    }
}

pub fn property_display_name(info: &PropInfoSnapshot) -> &str {
    info.display_name.as_deref().unwrap_or(&info.name)
}

fn property_tooltip(info: &PropInfoSnapshot) -> String {
    let mut tooltip = match info.description.as_deref() {
        Some(description) if !description.trim().is_empty() && description != info.name => {
            format!("{}\n\n{description}", info.name)
        }
        _ => info.name.clone(),
    };
    if !info.writable {
        tooltip.push_str("\n\nRead-only in this view.");
    }
    tooltip
}

fn show_value(
    ui: &mut egui::Ui,
    property: &PropertySnapshot,
    direct_engineering_access: bool,
) -> (egui::Response, Option<PropertyValue>) {
    if property.info.role == PropertyRole::MomentaryCommand {
        let response = ui.add_enabled(
            property.info.writable && direct_engineering_access,
            egui::Button::new("Submit"),
        );
        let value = response
            .clicked()
            .then(|| command_value(&property.info.shape));
        return (response, value);
    }

    if !property.info.writable && matches!(property.info.shape, PropertyShape::Boolean { .. }) {
        let value = match &property.observed {
            ObservedPropertyValue::Value(PropertyValue::Boolean(true)) => "True",
            ObservedPropertyValue::Value(PropertyValue::Boolean(false)) => "False",
            ObservedPropertyValue::Value(_) => "type mismatch",
            ObservedPropertyValue::Unknown | ObservedPropertyValue::Unavailable => "—",
        };
        return (ui.label(value), None);
    }
    if !property.info.writable
        && matches!(
            property.observed,
            ObservedPropertyValue::Unknown | ObservedPropertyValue::Unavailable
        )
    {
        return (ui.label("—"), None);
    }

    let mut draft = property
        .draft
        .as_ref()
        .map(|draft| draft.value.clone())
        .or_else(|| {
            property
                .in_flight
                .as_ref()
                .map(|request| request.value.clone())
        })
        .or_else(|| match &property.observed {
            ObservedPropertyValue::Value(value) => Some(value.clone()),
            ObservedPropertyValue::Unknown | ObservedPropertyValue::Unavailable => None,
        })
        .unwrap_or_else(|| property.info.shape.default_value());
    let response = ui
        .add_enabled_ui(property.info.writable && direct_engineering_access, |ui| {
            edit_value(ui, &property.info, &mut draft)
        })
        .inner;
    let changed = (response.enabled() && response.changed()).then_some(draft);
    (response, changed)
}

fn edit_value(
    ui: &mut egui::Ui,
    info: &PropInfoSnapshot,
    value: &mut PropertyValue,
) -> egui::Response {
    match (&info.shape, value) {
        (PropertyShape::Boolean { .. }, PropertyValue::Boolean(value)) => ui.checkbox(value, ""),
        (PropertyShape::Integer { constraint, .. }, PropertyValue::Integer(value)) => {
            let mut editor = egui::DragValue::new(value);
            if let (Some(minimum), Some(maximum)) = (constraint.minimum, constraint.maximum) {
                editor = editor.range(minimum..=maximum);
            }
            if let Some(step) = constraint.step {
                editor = editor.speed(step as f64);
            }
            ui.add(editor)
        }
        (
            PropertyShape::Float {
                storage,
                constraint,
            },
            PropertyValue::Float(value),
        ) => {
            // Match the owner's float representation instead of rounding fine
            // scalar edits according to the pointer drag speed.
            let mut editor =
                egui::DragValue::new(value).custom_formatter(move |value, _| match storage {
                    FloatStorage::Float => (value as f32).to_string(),
                    FloatStorage::Double => value.to_string(),
                });
            if let (Some(minimum), Some(maximum)) = (constraint.minimum, constraint.maximum) {
                editor = editor.range(minimum..=maximum);
            }
            if let Some(step) = constraint.step {
                editor = editor.speed(step);
            }
            ui.add(editor)
        }
        (PropertyShape::Enumeration { choices, .. }, PropertyValue::Enumeration(value)) => {
            let previous = *value;
            let selected = choices
                .iter()
                .find(|choice| choice.value == *value)
                .map(|choice| choice.label.as_str())
                .unwrap_or("unknown");
            let mut response = egui::ComboBox::from_id_salt(&info.name)
                .selected_text(selected)
                .show_ui(ui, |ui| {
                    for choice in choices {
                        ui.selectable_value(value, choice.value, &choice.label);
                    }
                })
                .response;
            if *value != previous {
                response.mark_changed();
            }
            response
        }
        (PropertyShape::String { .. }, PropertyValue::String(value)) => {
            ui.text_edit_singleline(value)
        }
        _ => ui.colored_label(ui.visuals().error_fg_color, "type mismatch"),
    }
}

fn command_value(shape: &PropertyShape) -> PropertyValue {
    match shape {
        PropertyShape::Boolean { .. } => PropertyValue::Boolean(true),
        _ => shape.default_value(),
    }
}

fn property_state(property: &PropertySnapshot) -> &'static str {
    if let Some(request) = &property.in_flight {
        return match &request.stage {
            RequestStage::Requested => "requested",
            RequestStage::Submitted | RequestStage::AwaitingReceipt => "submitted",
            RequestStage::ObservedAfterSubmission { .. }
            | RequestStage::Rejected { .. }
            | RequestStage::Indeterminate { .. } => "in-flight",
        };
    }
    if let Some(result) = &property.last_result {
        return match &result.stage {
            RequestStage::ObservedAfterSubmission {
                matches_requested: true,
            } => "observed after submission",
            RequestStage::ObservedAfterSubmission {
                matches_requested: false,
            } => "observed adjusted value",
            RequestStage::Rejected { .. } => "rejected",
            RequestStage::Indeterminate { .. } => "indeterminate",
            RequestStage::Requested => "requested",
            RequestStage::Submitted | RequestStage::AwaitingReceipt => "submitted",
        };
    }
    if let Some(draft) = &property.draft {
        return match draft.submission_state {
            DraftSubmissionState::ReadyToSubmit => "draft",
            DraftSubmissionState::NeedsValidation => "draft (needs validation)",
        };
    }
    match property.observed {
        ObservedPropertyValue::Value(_) => "observed",
        ObservedPropertyValue::Unavailable => "unavailable",
        ObservedPropertyValue::Unknown => "unknown",
    }
}

#[cfg(test)]
mod tests;
