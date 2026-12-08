//! Browser platform adapter for the same AccessKit tree and actions egui uses on desktop.

mod dom;

use std::{cell::RefCell, rc::Rc};

use egui::accesskit::{Action, ActionData, ActionRequest, NodeId, TreeId};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use web_sys::{Document, Element, Event, EventTarget, HtmlInputElement, InputEvent, KeyboardEvent};

use dom::Dom;

// Even the largest session configuration fits in one native editor.
const MAX_EDIT_CHARACTERS: usize = pipewireao_gui::session_bridge::MAX_RESOURCE_BYTES;
const MAX_PENDING_EDITS: usize = 4;
const MAX_PENDING_KEYS: usize = 8;

pub(super) struct Accessibility {
    dom: Dom,
    pending: Rc<RefCell<BrowserInput>>,
    _listeners: Vec<Listener>,
}

#[derive(Default)]
struct BrowserInput {
    focus: Option<NodeId>,
    click: Option<NodeId>,
    edits: Vec<ActionRequest>,
    keys: Vec<(NodeId, egui::Key)>,
}

impl BrowserInput {
    fn queue(&mut self, id: NodeId, action: Action, data: Option<ActionData>) {
        match action {
            Action::Focus => self.focus = Some(id),
            Action::Click => {
                self.click.get_or_insert(id);
            }
            Action::SetValue => {
                let edit = request(id, action, data);
                // Text and range input emit successive complete values before repaint.
                if let Some(previous) = self.edits.iter_mut().find(|value| value.target_node == id)
                {
                    *previous = edit;
                } else if self.edits.len() < MAX_PENDING_EDITS {
                    self.edits.push(edit);
                }
            }
            _ => {}
        }
    }
}

impl Accessibility {
    pub(super) fn new(ctx: &egui::Context, document: &Document) -> Result<Self, JsValue> {
        let dom = Dom::new(document)?;
        ctx.enable_accesskit();
        let pending = Rc::new(RefCell::new(BrowserInput::default()));
        let root = dom.root.clone();
        let mut listeners = Vec::new();
        for name in [
            "focusin",
            "click",
            "input",
            "compositionstart",
            "compositionend",
            "change",
        ] {
            let ctx = ctx.clone();
            let pending = pending.clone();
            listeners.push(Listener::install(
                root.as_ref(),
                name,
                false,
                move |event| {
                    let Some(element) = event_element(&event) else {
                        return;
                    };
                    let Some(id) = dom::widget_id(&element) else {
                        return;
                    };
                    let (action, data) = match name {
                        "focusin" => (Action::Focus, None),
                        "click" if element.tag_name() == "BUTTON" => {
                            dom::focus(&element);
                            (Action::Click, None)
                        }
                        "compositionstart" if element.has_attribute("data-editable-text") => {
                            let _ = element.set_attribute("data-composing", "");
                            return;
                        }
                        "input" | "compositionend"
                            if element.has_attribute("data-editable-text") =>
                        {
                            if event
                                .dyn_ref::<InputEvent>()
                                .is_some_and(InputEvent::is_composing)
                            {
                                return;
                            }
                            let _ = element.remove_attribute("data-composing");
                            let Some(text) = dom::text_value(&element) else {
                                return;
                            };
                            if text.len() > 3 * MAX_EDIT_CHARACTERS {
                                return;
                            }
                            (Action::SetValue, Some(ActionData::Value(text.into())))
                        }
                        "input" | "change" => {
                            let Some(input) = element.dyn_ref::<HtmlInputElement>() else {
                                return;
                            };
                            if (name == "input" && input.type_() != "range")
                                || (name == "change" && input.type_() != "number")
                            {
                                return;
                            }
                            (
                                Action::SetValue,
                                Some(ActionData::NumericValue(input.value_as_number())),
                            )
                        }
                        _ => return,
                    };
                    pending.borrow_mut().queue(id, action, data);
                    ctx.request_repaint();
                },
            )?);
        }
        let queue = pending.clone();
        let repaint = ctx.clone();
        listeners.push(Listener::install(
            root.as_ref(),
            "keydown",
            false,
            move |event| {
                let Some(key) = event.dyn_ref::<KeyboardEvent>() else {
                    return;
                };
                if key.alt_key() || key.ctrl_key() || key.meta_key() || key.is_composing() {
                    return;
                }
                let Some(element) = event_element(&event) else {
                    return;
                };
                let Some(id) = dom::widget_id(&element) else {
                    return;
                };
                if key.repeat()
                    && element.tag_name() == "BUTTON"
                    && matches!(key.key().as_str(), "Enter" | " ")
                {
                    event.prevent_default();
                    return;
                }
                if dom::move_between_tabs(&element, &key.key()) {
                    event.prevent_default();
                    return;
                }
                let name = key.key();
                if name == "Escape"
                    && let Some(input) = element.dyn_ref::<HtmlInputElement>()
                    && input.type_() == "number"
                {
                    // Cancellation must take effect before Tab can commit the browser edit.
                    input.set_value(&input.default_value());
                    queue
                        .borrow_mut()
                        .edits
                        .retain(|edit| edit.target_node != id);
                }
                let shortcut = if name == " " { "Space" } else { &name };
                let group_shortcut = element.get_attribute("role").as_deref() == Some("group")
                    && element
                        .get_attribute("aria-keyshortcuts")
                        .is_some_and(|keys| {
                            keys.split_ascii_whitespace().any(|key| key == shortcut)
                        });
                let egui_key = match name.as_str() {
                    "Escape" => egui::Key::Escape,
                    "F1" => egui::Key::F1,
                    "Enter"
                        if element.has_attribute("data-editable-text")
                            && element.tag_name() == "INPUT" =>
                    {
                        egui::Key::Enter
                    }
                    _ if group_shortcut => {
                        let Some(key) = egui::Key::from_name(shortcut) else {
                            return;
                        };
                        key
                    }
                    _ => return,
                };
                event.prevent_default();
                let repeat_arrow = matches!(
                    egui_key,
                    egui::Key::ArrowUp
                        | egui::Key::ArrowDown
                        | egui::Key::ArrowLeft
                        | egui::Key::ArrowRight
                );
                if !key.repeat() || repeat_arrow {
                    let mut pending = queue.borrow_mut();
                    if pending.keys.len() < MAX_PENDING_KEYS {
                        pending.keys.push((id, egui_key));
                    }
                    repaint.request_repaint();
                }
            },
        )?);

        let canvas = dom.canvas.clone();
        let text_agent = dom.text_agent.clone();
        let context = ctx.clone();
        listeners.push(Listener::install(
            document.as_ref(),
            "keydown",
            true,
            move |event| {
                let Some(key) = event.dyn_ref::<KeyboardEvent>() else {
                    return;
                };
                if key.key() != "Tab" || key.alt_key() || key.ctrl_key() || key.meta_key() {
                    return;
                }
                let Some(element) = event_element(&event) else {
                    return;
                };
                let eframe_surface = element == canvas || text_agent.as_ref() == Some(&element);
                let modal = root.query_selector("[aria-modal='true']").ok().flatten();
                if !eframe_surface && modal.is_none() {
                    return;
                }
                let scope = modal.as_ref().unwrap_or(&root);
                let Ok(controls) = scope.query_selector_all("[data-widget][tabindex='0']") else {
                    return;
                };
                let Some(last) = controls.length().checked_sub(1) else {
                    return;
                };
                let index = if eframe_surface {
                    // eframe consumes Tab on its input surfaces. Continue from its current widget.
                    let focused =
                        context.memory(|memory| memory.focused().map(|id| id.accesskit_id()));
                    let current = focused.and_then(|id| {
                        (0..controls.length()).find(|index| {
                            controls
                                .item(*index)
                                .and_then(|node| node.dyn_into::<Element>().ok())
                                .as_ref()
                                .and_then(dom::widget_id)
                                == Some(id)
                        })
                    });
                    if key.shift_key() {
                        current
                            .and_then(|index| index.checked_sub(1))
                            .unwrap_or(last)
                    } else {
                        current.map_or(0, |index| (index + 1) % controls.length())
                    }
                } else {
                    let (edge, opposite) = if key.shift_key() {
                        (0, last)
                    } else {
                        (last, 0)
                    };
                    if controls.item(edge).as_ref() != Some(element.as_ref()) {
                        return;
                    }
                    opposite
                };
                if let Some(control) = controls.item(index).and_then(|node| node.dyn_into().ok()) {
                    event.prevent_default();
                    event.stop_propagation();
                    dom::focus(&control);
                }
            },
        )?);
        Ok(Self {
            dom,
            pending,
            _listeners: listeners,
        })
    }

    pub(super) fn input(&self, ctx: &egui::Context, input: &mut egui::RawInput) {
        let pending = std::mem::take(&mut *self.pending.borrow_mut());
        let pointer_button = input
            .events
            .iter()
            .any(|event| matches!(event, egui::Event::PointerButton { .. }));
        // A canvas click can switch panels before queued DOM activation runs.
        let focused = if pointer_button {
            None
        } else {
            self.dom.focused_widget()
        };
        if focused.is_some() {
            input.focused = true;
            input
                .events
                .retain(|event| !matches!(event, egui::Event::WindowFocused(_)));
        }
        let focus = pending
            .focus
            .filter(|id| Some(*id) == focused)
            .or_else(|| focused.filter(|id| pending.keys.iter().any(|(source, _)| source == id)));
        if let Some(id) = focus {
            let action = request(id, Action::Focus, None);
            if self.dom.accepts(ctx, &action) {
                input
                    .events
                    .push(egui::Event::AccessKitActionRequest(action));
                if self.dom.is_clipped(id) {
                    input
                        .events
                        .push(egui::Event::AccessKitActionRequest(request(
                            id,
                            Action::ScrollIntoView,
                            None,
                        )));
                }
                for (_, key) in pending
                    .keys
                    .into_iter()
                    .filter(|(id, _)| Some(*id) == focused)
                {
                    for pressed in [true, false] {
                        input.events.push(egui::Event::Key {
                            key,
                            physical_key: None,
                            pressed,
                            repeat: false,
                            modifiers: egui::Modifiers::NONE,
                        });
                    }
                }
            }
        }
        let click = pending
            .click
            .filter(|_| !pointer_button)
            .map(|id| request(id, Action::Click, None));
        input.events.extend(
            pending
                .edits
                .into_iter()
                // Blurring a number input commits its value during a canvas click.
                .filter(|edit| {
                    !pointer_button || matches!(edit.data, Some(ActionData::NumericValue(_)))
                })
                .chain(click)
                .filter(|action| self.dom.accepts(ctx, action))
                .map(egui::Event::AccessKitActionRequest),
        );
    }

    pub(super) fn output(&mut self, ctx: &egui::Context, output: &mut egui::FullOutput) {
        if let Some(update) = output.platform_output.accesskit_update.take()
            && let Err(error) = self.dom.update(ctx, update)
        {
            web_sys::console::error_1(&error);
        }
    }
}

fn event_element(event: &Event) -> Option<Element> {
    event.target()?.dyn_into().ok()
}

fn request(target_node: NodeId, action: Action, data: Option<ActionData>) -> ActionRequest {
    ActionRequest {
        action,
        target_tree: TreeId::ROOT,
        target_node,
        data,
    }
}

struct Listener {
    target: EventTarget,
    name: &'static str,
    capture: bool,
    callback: Closure<dyn FnMut(Event)>,
}

impl Listener {
    fn install(
        target: &EventTarget,
        name: &'static str,
        capture: bool,
        mut handle: impl FnMut(Event) + 'static,
    ) -> Result<Self, JsValue> {
        let callback = Closure::new(move |event: Event| {
            if event.is_trusted() {
                handle(event);
            }
        });
        target.add_event_listener_with_callback_and_bool(
            name,
            callback.as_ref().unchecked_ref(),
            capture,
        )?;
        Ok(Self {
            target: target.clone(),
            name,
            capture,
            callback,
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self.target.remove_event_listener_with_callback_and_bool(
            self.name,
            self.callback.as_ref().unchecked_ref(),
            self.capture,
        );
    }
}
