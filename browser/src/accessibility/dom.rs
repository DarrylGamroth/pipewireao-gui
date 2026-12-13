use std::collections::{HashMap, HashSet};

use egui::{
    Rect,
    accesskit::{Action, ActionData, ActionRequest, Node, NodeId, Role, Toggled, TreeUpdate},
};
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{
    Document, Element, FocusOptions, HtmlElement, HtmlInputElement, HtmlTextAreaElement,
};

pub(super) struct Dom {
    document: Document,
    pub(super) root: Element,
    pub(super) canvas: Element,
    pub(super) text_agent: Option<Element>,
    entries: HashMap<NodeId, Entry>,
    modal: Option<egui::LayerId>,
    return_focus: Option<NodeId>,
    restore_pending: bool,
}

struct Entry {
    element: Element,
    view: View,
}

#[derive(PartialEq)]
struct View {
    kind: Kind,
    name: String,
    text: String,
    placeholder: String,
    description: String,
    keyboard_shortcuts: String,
    expanded: Option<bool>,
    checked: Option<Toggled>,
    level: Option<usize>,
    disabled: bool,
    editable: bool,
    clickable: bool,
    focusable: bool,
    bounds: Option<Rect>,
    clipped: bool,
    selected: Option<bool>,
    modal: bool,
    opener: Option<NodeId>,
    minimum: Option<f64>,
    maximum: Option<f64>,
    number: Option<f64>,
    step: Option<f64>,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Text,
    Container(&'static str),
    Button(&'static str),
    Input(&'static str),
    Multiline,
}

impl Dom {
    pub(super) fn new(document: &Document) -> Result<Self, JsValue> {
        let canvas = document
            .get_element_by_id("gui")
            .ok_or_else(|| JsValue::from_str("Missing canvas"))?;
        let root = document
            .get_element_by_id("gui-accessibility")
            .ok_or_else(|| JsValue::from_str("Missing browser accessibility root"))?;
        // eframe inserts the hidden IME bridge immediately after the canvas.
        // Its native caret/IME handling still serves pointer-selected canvas edits.
        let text_agent = canvas
            .next_element_sibling()
            .filter(|element| element.tag_name() == "INPUT");
        for element in std::iter::once(&canvas).chain(text_agent.as_ref()) {
            if document.active_element().as_ref() == Some(element)
                && let Some(surface) = element.dyn_ref::<HtmlElement>()
            {
                surface.blur()?;
            }
            element.set_attribute("tabindex", "-1")?;
            element.set_attribute("aria-hidden", "true")?;
        }
        Ok(Self {
            document: document.clone(),
            root,
            canvas,
            text_agent,
            entries: HashMap::new(),
            modal: None,
            return_focus: None,
            restore_pending: false,
        })
    }

    fn active(&self) -> Option<Element> {
        self.document
            .active_element()
            .filter(|element| self.root.contains(Some(element)))
    }

    pub(super) fn focused_widget(&self) -> Option<NodeId> {
        if !self.document.has_focus().unwrap_or(false) {
            return None;
        }
        self.active().as_ref().and_then(widget_id)
    }

    pub(super) fn is_clipped(&self, id: NodeId) -> bool {
        self.entries
            .get(&id)
            .is_some_and(|entry| entry.view.clipped)
    }

    pub(super) fn accepts(&self, ctx: &egui::Context, action: &ActionRequest) -> bool {
        let Some(entry) = self.entries.get(&action.target_node) else {
            return false;
        };
        let allowed = match action.action {
            Action::Focus => entry.view.focusable,
            Action::Click => entry.view.clickable,
            Action::SetValue => {
                entry.view.editable
                    && match &action.data {
                        Some(ActionData::NumericValue(value)) => value.is_finite(),
                        Some(ActionData::Value(_)) => true,
                        _ => false,
                    }
            }
            _ => false,
        };
        // The AccessKit node reports enabled state for the last rendered pass.
        // Between passes, read_response can still return the disabled widget
        // from a dialog's sizing pass. Only use it to check the widget's layer.
        allowed
            && !entry.view.disabled
            && inspect_widgets(ctx, || {
                widget_response(ctx, action.target_node).is_some_and(|response| {
                    ctx.memory(|memory| memory.is_above_modal_layer(response.layer_id))
                })
            })
    }

    pub(super) fn update(
        &mut self,
        ctx: &egui::Context,
        update: TreeUpdate,
    ) -> Result<(), JsValue> {
        let Some(tree) = update.tree else {
            return Ok(());
        };
        let nodes: HashMap<_, _> = update.nodes.into_iter().collect();
        let modal = ctx.memory(|memory| memory.top_modal_layer());
        let active = self.active();
        let active_id = active.as_ref().and_then(widget_id);
        if modal.is_some() && self.modal.is_none() {
            self.return_focus = active_id.map(|id| {
                self.entries
                    .get(&id)
                    .and_then(|entry| entry.view.opener)
                    .unwrap_or(id)
            });
        }
        let projected = Projection {
            ctx,
            modal,
            nodes: &nodes,
        };
        let mut views = Vec::new();
        inspect_widgets(ctx, || {
            projected.children(tree.root, None, None, &mut views)
        });

        // Preserve browser focus and the screen reader's position across frequent egui passes.
        let mut siblings = HashMap::<Option<NodeId>, Element>::new();
        let rendered: HashSet<_> = views.iter().map(|(id, _, _)| *id).collect();
        self.entries.retain(|id, entry| {
            if rendered.contains(id) {
                true
            } else {
                entry.element.remove();
                false
            }
        });
        let mut first_focusable = None;
        let mut tab_lists = HashMap::<Option<NodeId>, Vec<NodeId>>::new();
        for (id, parent, view) in views {
            let parent_element = parent
                .and_then(|parent| self.entries.get(&parent))
                .map_or_else(|| self.root.clone(), |entry| entry.element.clone());
            let entry = self.entries.entry(id);
            let entry = match entry {
                std::collections::hash_map::Entry::Occupied(mut entry) => {
                    if entry.get().view.kind != view.kind {
                        entry.get().element.remove();
                        entry.insert(Self::create_in(&self.document, id, view)?);
                    } else if entry.get().view != view {
                        let existing = entry.get_mut();
                        view.apply(&existing.element)?;
                        existing.view = view;
                    }
                    entry.into_mut()
                }
                std::collections::hash_map::Entry::Vacant(entry) => {
                    entry.insert(Self::create_in(&self.document, id, view)?)
                }
            };
            let next = siblings
                .get(&parent)
                .map_or_else(|| parent_element.first_child(), |last| last.next_sibling());
            if next.as_ref() != Some(entry.element.as_ref()) {
                parent_element.insert_before(&entry.element, next.as_ref())?;
            }
            if entry.view.focusable && !entry.view.disabled {
                first_focusable.get_or_insert(id);
            }
            if entry.view.kind == Kind::Button("tab") && entry.view.focusable {
                tab_lists.entry(parent).or_default().push(id);
            }
            siblings.insert(parent, entry.element.clone());
        }
        // A removed or disabled tab may have held the only tab stop. Siblings
        // whose AccessKit views stayed identical still need to participate.
        for tabs in tab_lists.values() {
            let element = |id: &NodeId| &self.entries[id].element;
            let stop = tabs
                .iter()
                .find(|id| element(id).has_attribute("data-tab-focus"))
                .or_else(|| {
                    tabs.iter().find(|id| {
                        element(id).get_attribute("aria-selected").as_deref() == Some("true")
                    })
                })
                .unwrap_or(&tabs[0]);
            for id in tabs {
                let index = if id == stop { "0" } else { "-1" };
                if element(id).get_attribute("tabindex").as_deref() != Some(index) {
                    element(id).set_attribute("tabindex", index)?;
                }
            }
        }
        let restore = if modal.is_none() && self.modal.is_some() {
            self.return_focus.take()
        } else {
            None
        };
        self.modal = modal;
        if self.active().is_some()
            && let Some(entry) = self.entries.get(&update.focus)
            && entry.view.is_keyboard_group()
        {
            focus(&entry.element);
        }
        let document_is_unfocused = self
            .document
            .active_element()
            .is_none_or(|element| element.tag_name() == "BODY");
        if document_is_unfocused && (active.is_some() || self.restore_pending) {
            // An action may close a popup, replace the focused widget, or dismiss a modal.
            // Return to its opener when still present, then use the new egui focus or first control.
            let target = [restore, active_id, Some(update.focus), first_focusable]
                .into_iter()
                .flatten()
                .find_map(|id| {
                    self.entries
                        .get(&id)
                        .filter(|entry| entry.view.focusable && !entry.view.disabled)
                });
            if let Some(entry) = target {
                focus(&entry.element);
                self.restore_pending = false;
            } else {
                // Areas may require an invisible sizing pass before showing a widget.
                self.restore_pending = true;
            }
        } else {
            self.restore_pending = false;
        }
        Ok(())
    }

    fn create_in(document: &Document, id: NodeId, view: View) -> Result<Entry, JsValue> {
        let tag = match view.kind {
            Kind::Text => "span",
            Kind::Container(_) => "div",
            Kind::Button(_) => "button",
            Kind::Input(_) => "input",
            Kind::Multiline => "textarea",
        };
        let element = document.create_element(tag)?;
        if let Kind::Input(kind) = view.kind {
            element.set_attribute("type", kind)?;
        } else if tag == "button" {
            element.set_attribute("type", "button")?;
        }
        if matches!(view.kind, Kind::Input(_) | Kind::Multiline) {
            element.set_attribute("autocomplete", "off")?;
        }
        if matches!(
            view.kind,
            Kind::Input("text" | "search" | "password") | Kind::Multiline
        ) {
            element.set_attribute("maxlength", &super::MAX_EDIT_CHARACTERS.to_string())?;
        }
        if matches!(view.kind, Kind::Container(_)) {
            element.set_attribute("data-container", "")?;
        }
        if !matches!(view.kind, Kind::Container(_)) || view.focusable {
            element.set_attribute("data-widget", &id.0.to_string())?;
        }
        view.apply(&element)?;
        Ok(Entry { element, view })
    }
}

struct Projection<'a> {
    ctx: &'a egui::Context,
    modal: Option<egui::LayerId>,
    nodes: &'a HashMap<NodeId, Node>,
}

impl Projection<'_> {
    fn children(
        &self,
        id: NodeId,
        parent: Option<NodeId>,
        opener: Option<NodeId>,
        output: &mut Vec<(NodeId, Option<NodeId>, View)>,
    ) {
        if let Some(node) = self.nodes.get(&id) {
            for &child in node.children() {
                self.visit(child, parent, opener, output);
            }
        }
    }

    fn visit(
        &self,
        id: NodeId,
        parent: Option<NodeId>,
        opener: Option<NodeId>,
        output: &mut Vec<(NodeId, Option<NodeId>, View)>,
    ) {
        let Some(node) = self.nodes.get(&id) else {
            return;
        };
        if node.is_hidden() || matches!(node.role(), Role::TextRun | Role::Tooltip) {
            return;
        }
        let mut next_parent = parent;
        let mut next_opener = opener;
        let response = widget_response(self.ctx, id);
        let layer_allowed = self.modal.is_none()
            || response.as_ref().is_some_and(|response| {
                self.ctx
                    .memory(|memory| memory.is_above_modal_layer(response.layer_id))
            });
        if layer_allowed && let Some(mut view) = self.view(node, response.as_ref()) {
            // Buttons are accessibility leaves. Egui can attach a popup to their node.
            if matches!(view.kind, Kind::Container(_)) {
                next_parent = Some(id);
            }
            if matches!(view.kind, Kind::Button(_)) {
                next_opener = Some(id);
            }
            view.opener = opener;
            output.push((id, parent, view));
        }
        self.children(id, next_parent, next_opener, output);
    }

    fn view(&self, node: &Node, response: Option<&egui::Response>) -> Option<View> {
        let inherited_label = || {
            node.labelled_by()
                .iter()
                .filter_map(|id| {
                    let label = self.nodes.get(id)?;
                    label.label().or(label.value())
                })
                .collect::<Vec<_>>()
                .join(" ")
        };
        let name = node.label().map_or_else(inherited_label, str::to_owned);
        let name = if name.is_empty() {
            let combo_value = if node.role() == Role::ComboBox {
                node.value()
            } else {
                None
            };
            node.placeholder()
                .or(combo_value)
                .unwrap_or_default()
                .to_owned()
        } else {
            name
        };
        let kind = match node.role() {
            Role::Label | Role::Heading => Kind::Text,
            Role::Button | Role::DisclosureTriangle | Role::DefaultButton => Kind::Button(""),
            Role::CheckBox => Kind::Button("checkbox"),
            Role::RadioButton => Kind::Button("radio"),
            Role::Switch => Kind::Button("switch"),
            Role::Link => Kind::Button("link"),
            Role::MenuItem => Kind::Button("menuitem"),
            Role::MenuItemCheckBox => Kind::Button("menuitemcheckbox"),
            Role::MenuItemRadio => Kind::Button("menuitemradio"),
            Role::Tab => Kind::Button("tab"),
            Role::ComboBox => Kind::Button("combobox"),
            Role::ListBoxOption => Kind::Button("option"),
            Role::TextInput => Kind::Input("text"),
            Role::SearchInput => Kind::Input("search"),
            Role::PasswordInput => Kind::Input("password"),
            Role::MultilineTextInput => Kind::Multiline,
            Role::Slider => Kind::Input("range"),
            Role::SpinButton | Role::NumberInput => Kind::Input("number"),
            Role::Dialog | Role::AlertDialog => Kind::Container("dialog"),
            Role::Navigation => Kind::Container("navigation"),
            Role::Group => Kind::Container("group"),
            Role::Status => Kind::Container("status"),
            Role::TabList => Kind::Container("tablist"),
            Role::TabPanel => Kind::Container("tabpanel"),
            Role::List => Kind::Container("list"),
            Role::ListItem => Kind::Container("listitem"),
            Role::GenericContainer | Role::ScrollView
                if node.children().iter().any(|id| {
                    self.nodes
                        .get(id)
                        .is_some_and(|child| child.role() == Role::Tab)
                }) =>
            {
                Kind::Container("tablist")
            }
            _ => return None,
        };
        if matches!(kind, Kind::Button(_)) && name.is_empty() {
            return None;
        }
        let clip = response
            .filter(|response| response.interact_rect.is_positive())
            .map(|response| response.rect.intersect(response.interact_rect));
        let bounds = clip
            .or_else(|| {
                node.bounds().map(|rect| {
                    Rect::from_min_max(
                        egui::pos2(rect.x0 as f32, rect.y0 as f32),
                        egui::pos2(rect.x1 as f32, rect.y1 as f32),
                    )
                })
            })
            .filter(|rect| rect.is_finite() && rect.is_positive())
            .map(|rect| {
                let rect = response
                    .and_then(|response| self.ctx.layer_transform_to_global(response.layer_id))
                    .map_or(rect, |transform| transform * rect);
                egui::emath::TSTransform::from_scaling(self.ctx.zoom_factor()) * rect
            });
        let disabled = node.is_disabled();
        let keyboard_shortcuts = node.keyboard_shortcut().unwrap_or_default().to_owned();
        let keyboard_group = kind == Kind::Container("group") && !keyboard_shortcuts.is_empty();
        let focusable = !disabled
            && node.supports_action(Action::Focus)
            && (keyboard_group || !matches!(kind, Kind::Container(_) | Kind::Text));
        let clickable =
            !disabled && matches!(kind, Kind::Button(_)) && node.supports_action(Action::Click);
        Some(View {
            kind,
            name,
            text: node.value().unwrap_or_default().to_owned(),
            placeholder: node.placeholder().unwrap_or_default().to_owned(),
            description: node.description().unwrap_or_default().to_owned(),
            keyboard_shortcuts,
            expanded: node
                .is_expanded()
                .or_else(|| (node.role() == Role::ComboBox).then(|| !node.children().is_empty())),
            checked: node.toggled(),
            level: (node.role() == Role::Heading)
                .then(|| node.level().map_or(2, |level| level + 1)),
            disabled,
            editable: !disabled && !node.is_read_only() && node.supports_action(Action::SetValue),
            clickable,
            focusable,
            bounds,
            clipped: clip.is_none(),
            selected: node.is_selected(),
            modal: matches!(kind, Kind::Container("dialog"))
                && (node.is_modal()
                    || self.modal.is_some_and(|layer| {
                        response.is_some_and(|response| response.layer_id == layer)
                    })),
            opener: None,
            minimum: node.min_numeric_value(),
            maximum: node.max_numeric_value(),
            number: node.numeric_value(),
            step: node.numeric_value_step(),
        })
    }
}

impl View {
    fn is_keyboard_group(&self) -> bool {
        self.kind == Kind::Container("group") && self.focusable
    }

    fn apply(&self, element: &Element) -> Result<(), JsValue> {
        let role = match self.kind {
            Kind::Button(role) | Kind::Container(role) => role,
            Kind::Text if self.level.is_some() => "heading",
            _ => "",
        };
        attr(element, "role", (!role.is_empty()).then_some(role))?;
        attr(
            element,
            "aria-label",
            (!self.name.is_empty()).then_some(self.name.as_str()),
        )?;
        attr(
            element,
            "aria-description",
            (!self.description.is_empty()).then_some(self.description.as_str()),
        )?;
        attr(
            element,
            "aria-keyshortcuts",
            (!self.keyboard_shortcuts.is_empty()).then_some(self.keyboard_shortcuts.as_str()),
        )?;
        attr(element, "aria-expanded", self.expanded.map(bool_attr))?;
        attr(
            element,
            "aria-level",
            self.level.map(|level| level.to_string()).as_deref(),
        )?;
        attr(element, "aria-disabled", self.disabled.then_some("true"))?;
        attr(element, "aria-modal", self.modal.then_some("true"))?;
        let toggled = self.checked.map(|state| match state {
            Toggled::True => "true",
            Toggled::False => "false",
            Toggled::Mixed => "mixed",
        });
        match role {
            "checkbox" | "switch" | "radio" | "menuitemcheckbox" | "menuitemradio" => {
                attr(element, "aria-checked", toggled.or(Some("false")))?
            }
            "tab" | "option" => attr(
                element,
                "aria-selected",
                self.selected.map(bool_attr).or(toggled).or(Some("false")),
            )?,
            "" if matches!(self.kind, Kind::Button(_)) => attr(element, "aria-pressed", toggled)?,
            _ => {}
        }
        if role == "tab" {
            if !self.focusable {
                element.remove_attribute("data-tab-focus")?;
                element.set_attribute("tabindex", "-1")?;
            }
        } else if self.focusable {
            element.set_attribute("tabindex", "0")?;
        } else if matches!(
            self.kind,
            Kind::Input(_) | Kind::Multiline | Kind::Button(_)
        ) {
            element.set_attribute("tabindex", "-1")?;
        }
        if matches!(
            self.kind,
            Kind::Input(_) | Kind::Multiline | Kind::Button(_)
        ) {
            attr(element, "disabled", self.disabled.then_some(""))?;
        }
        if let Some(rect) = self.bounds {
            // These DOM controls occupy the same CSS coordinates as the egui widgets.
            element.set_attribute(
                "style",
                &format!(
                    "left:{}px;top:{}px;width:{}px;height:{}px;",
                    rect.min.x,
                    rect.min.y,
                    rect.width(),
                    rect.height()
                ),
            )?;
        }
        match self.kind {
            Kind::Text => set_text(element, &self.text),
            Kind::Input("range" | "number") => {
                attr(
                    element,
                    "min",
                    self.minimum.map(|value| value.to_string()).as_deref(),
                )?;
                attr(
                    element,
                    "max",
                    self.maximum.map(|value| value.to_string()).as_deref(),
                )?;
                let step = self
                    .step
                    .filter(|step| *step > 0.0)
                    .map_or_else(|| "any".to_owned(), |step| step.to_string());
                element.set_attribute("step", &step)?;
                if let (Some(input), Some(number)) =
                    (element.dyn_ref::<HtmlInputElement>(), self.number)
                {
                    if self.kind == Kind::Input("number") {
                        let accepted = number.to_string();
                        if input.default_value() != accepted {
                            input.set_default_value(&accepted);
                            input.set_value(&accepted);
                        }
                    } else if input.value_as_number() != number {
                        input.set_value_as_number(number);
                    }
                }
                attr(element, "readonly", (!self.editable).then_some(""))?;
            }
            Kind::Input(_) | Kind::Multiline => {
                attr(element, "data-editable-text", self.editable.then_some(""))?;
                attr(element, "readonly", (!self.editable).then_some(""))?;
                attr(
                    element,
                    "placeholder",
                    (!self.placeholder.is_empty()).then_some(&self.placeholder),
                )?;
                if element.has_attribute("data-composing") {
                    // Keep the browser's provisional text until it commits the composition.
                } else if self.kind == Kind::Input("password") {
                    // Only edits originating in this native password input may contain a secret.
                    // The egui node contains masking glyphs and must never replace those edits.
                    if self.text.is_empty() {
                        set_value(element, "");
                    }
                } else {
                    set_value(element, &self.text);
                }
            }
            Kind::Button(_) | Kind::Container(_) => {}
        }
        Ok(())
    }
}

fn bool_attr(value: bool) -> &'static str {
    if value { "true" } else { "false" }
}

fn attr(element: &Element, name: &str, value: Option<&str>) -> Result<(), JsValue> {
    match value {
        Some(value) if element.get_attribute(name).as_deref() != Some(value) => {
            element.set_attribute(name, value)
        }
        None if element.has_attribute(name) => element.remove_attribute(name),
        _ => Ok(()),
    }
}

fn set_text(element: &Element, value: &str) {
    if element.text_content().as_deref() != Some(value) {
        element.set_text_content(Some(value));
    }
}

fn set_value(element: &Element, value: &str) {
    if let Some(input) = element.dyn_ref::<HtmlInputElement>() {
        if input.value() != value {
            input.set_value(value);
        }
    } else if let Some(textarea) = element.dyn_ref::<HtmlTextAreaElement>()
        && textarea.value() != value
    {
        textarea.set_value(value);
    }
}

pub(super) fn text_value(element: &Element) -> Option<String> {
    element
        .dyn_ref::<HtmlInputElement>()
        .map(HtmlInputElement::value)
        .or_else(|| {
            element
                .dyn_ref::<HtmlTextAreaElement>()
                .map(HtmlTextAreaElement::value)
        })
}

pub(super) fn widget_id(element: &Element) -> Option<NodeId> {
    element
        .get_attribute("data-widget")?
        .parse()
        .ok()
        .map(NodeId)
}

fn widget_response(ctx: &egui::Context, id: NodeId) -> Option<egui::Response> {
    if id.0 == 0 {
        return None;
    }
    // Egui produced this high-entropy ID from its widget or UI ID. Synthetic
    // AccessKit nodes that have no corresponding egui response are ignored here.
    ctx.read_response(unsafe { egui::Id::from_high_entropy_bits(id.0) })
}

fn inspect_widgets<T>(ctx: &egui::Context, inspect: impl FnOnce() -> T) -> T {
    // read_response runs egui interaction logic. During a platform query it
    // must not surrender focus that the application assigned during the pass.
    let previous = ctx.options_mut(|options| {
        std::mem::replace(
            &mut options.input_options.surrender_focus_on,
            egui::SurrenderFocusOn::Never,
        )
    });
    let result = inspect();
    ctx.options_mut(|options| options.input_options.surrender_focus_on = previous);
    result
}

pub(super) fn focus(element: &Element) {
    if let Some(element) = element.dyn_ref::<HtmlElement>() {
        let options = FocusOptions::new();
        options.set_prevent_scroll(true);
        let _ = element.focus_with_options(&options);
    }
}

pub(super) fn move_between_tabs(element: &Element, key: &str) -> bool {
    if element.get_attribute("role").as_deref() != Some("tab") {
        return false;
    }
    let direction = match key {
        "ArrowLeft" => -1,
        "ArrowRight" => 1,
        "Home" | "End" => 0,
        _ => return false,
    };
    let Ok(Some(list)) = element.closest("[role='tablist']") else {
        return false;
    };
    let Ok(tabs) = list.query_selector_all("[role='tab']:not([disabled])") else {
        return false;
    };
    let Some(index) =
        (0..tabs.length()).find(|index| tabs.item(*index).as_ref() == Some(element.as_ref()))
    else {
        return false;
    };
    let next = match key {
        "Home" => 0,
        "End" => tabs.length() - 1,
        _ => (i64::from(index) + direction).rem_euclid(i64::from(tabs.length())) as u32,
    };
    if let Some(tab) = tabs
        .item(next)
        .and_then(|node| node.dyn_into::<Element>().ok())
    {
        if let Ok(Some(previous)) = list.query_selector("[data-tab-focus]") {
            let _ = previous.remove_attribute("data-tab-focus");
            let _ = previous.set_attribute("tabindex", "-1");
        }
        let _ = element.set_attribute("tabindex", "-1");
        let _ = tab.set_attribute("data-tab-focus", "");
        let _ = tab.set_attribute("tabindex", "0");
        focus(&tab);
    }
    true
}
