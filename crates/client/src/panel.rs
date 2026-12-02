//! Internal contracts for compiled panels. The host owns identity, admission,
//! subscriptions, and dispatch; each family defines its own borrowed input.

use std::convert::Infallible;

use serde::{Serialize, de::DeserializeOwned};

use crate::view_panel::PanelContent;

pub(crate) trait Panel {
    type Input<'a>;
    type Action;

    fn show(
        &mut self,
        ui: &mut egui::Ui,
        input: Self::Input<'_>,
        content: PanelContent,
    ) -> Vec<Self::Action>;

    fn show_help(&self, ui: &mut egui::Ui);
}

/// Display state remains typed; the workspace owns its versioned encoding.
pub(crate) trait PanelPresentation {
    type Presentation: Clone + Serialize + DeserializeOwned;

    fn presentation(&self) -> Self::Presentation;
    fn restore_presentation(&mut self, saved: &Self::Presentation) -> bool;
}

/// Adding an action to a read-only module requires explicit host wiring.
pub(crate) fn show_read_only<P: Panel<Action = Infallible>>(
    panel: &mut P,
    ui: &mut egui::Ui,
    input: P::Input<'_>,
    content: PanelContent,
) {
    // Infallible has no values, so the typed output cannot contain actions.
    drop(panel.show(ui, input, content));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui::HeadlessContext as _;

    #[derive(Default)]
    struct TogglePanel {
        selected: bool,
    }

    #[derive(Debug, PartialEq)]
    enum ToggleAction {
        Selected(bool),
    }

    impl Panel for TogglePanel {
        type Input<'a> = &'a str;
        type Action = ToggleAction;

        fn show(
            &mut self,
            ui: &mut egui::Ui,
            label: Self::Input<'_>,
            _content: PanelContent,
        ) -> Vec<Self::Action> {
            if ui.button(label).clicked() {
                self.selected = !self.selected;
                vec![ToggleAction::Selected(self.selected)]
            } else {
                Vec::new()
            }
        }

        fn show_help(&self, ui: &mut egui::Ui) {
            ui.label("Select the test item");
        }
    }

    impl PanelPresentation for TogglePanel {
        type Presentation = bool;

        fn presentation(&self) -> Self::Presentation {
            self.selected
        }

        fn restore_presentation(&mut self, saved: &Self::Presentation) -> bool {
            self.selected = *saved;
            true
        }
    }

    #[test]
    fn module_actions_remain_typed_and_are_delivered_only_after_interaction() {
        fn render<'a, P: Panel>(
            panel: &mut P,
            context: &egui::Context,
            input: P::Input<'a>,
            events: Vec<egui::Event>,
        ) -> (egui::FullOutput, Vec<P::Action>)
        where
            P::Input<'a>: Copy,
        {
            let mut actions = Vec::new();
            let output = context.run_test_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| actions = panel.show(ui, input, PanelContent::Settings),
            );
            (output, actions)
        }

        let context = egui::Context::default();
        let mut panel = TogglePanel::default();
        let (output, actions) = render(&mut panel, &context, "Test item", Vec::new());
        assert!(actions.is_empty());
        let button = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "Test item" => {
                    Some(text.pos + text.galley.rect.center().to_vec2())
                }
                _ => None,
            })
            .unwrap();
        let mut events = vec![egui::Event::PointerMoved(button)];
        events.extend([true, false].map(|pressed| egui::Event::PointerButton {
            pos: button,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }));
        let (_, actions) = render(&mut panel, &context, "Test item", events);
        assert_eq!(actions, [ToggleAction::Selected(true)]);
        let saved = serde_json::to_string(&panel.presentation()).unwrap();
        let restored = serde_json::from_str(&saved).unwrap();
        let mut other = TogglePanel::default();
        assert!(other.restore_presentation(&restored));
        assert_eq!(other.presentation(), panel.presentation());
    }
}
