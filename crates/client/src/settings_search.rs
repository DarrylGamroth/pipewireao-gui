//! Search the shared panel Settings tree without changing its expansion state.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

const TAG: &str = "pipewireao-settings-search";

struct Search {
    query: String,
    found: Arc<AtomicBool>,
}

pub fn show(ui: &mut egui::Ui, panel: impl egui::AsIdSalt, body: impl FnOnce(&mut egui::Ui)) {
    let id = ui.make_persistent_id(("settings-search", panel));
    let mut input = ui.data_mut(|data| data.get_temp::<String>(id).unwrap_or_default());
    if ui
        .add(
            egui::TextEdit::singleline(&mut input)
                .id(id)
                .hint_text("Search settings")
                .desired_width(ui.available_width()),
        )
        .accessible_name("Search settings")
        .changed()
    {
        ui.data_mut(|data| data.insert_temp(id, input.clone()));
    }
    let query = input.trim().to_lowercase();
    let searching = !query.is_empty();
    let found = Arc::new(AtomicBool::new(false));
    let scope = id.with(("results", searching));
    ui.scope_builder(
        egui::UiBuilder::new().scope_id(scope).ui_stack_info(
            egui::UiStackInfo::default().with_tag_value(
                TAG,
                Search {
                    query,
                    found: Arc::clone(&found),
                },
            ),
        ),
        body,
    );
    if searching && !found.load(Ordering::Relaxed) {
        ui.weak("No matching settings");
    }
}

fn search(ui: &egui::Ui) -> Option<&Search> {
    ui.stack()
        .iter()
        .find_map(|parent| parent.tags().get_downcast::<Search>(TAG))
}

pub(crate) fn query(ui: &egui::Ui) -> Option<&str> {
    search(ui).map(|search| search.query.as_str())
}

pub(crate) fn searching(ui: &egui::Ui) -> bool {
    query(ui).is_some_and(|query| !query.is_empty())
}

/// Match all terms of a lowercased settings query against a label.
pub fn matches(query: &str, text: &str) -> bool {
    let text = text.to_lowercase();
    query.split_whitespace().all(|term| text.contains(term))
}

pub(crate) fn matches_any(
    ui: &egui::Ui,
    labels: impl IntoIterator<Item = impl AsRef<str>>,
) -> bool {
    query(ui).is_some_and(|query| {
        !query.is_empty()
            && labels
                .into_iter()
                .any(|label| matches(query, label.as_ref()))
    })
}

pub(crate) fn found(ui: &egui::Ui) {
    if let Some(search) = search(ui) {
        search.found.store(true, Ordering::Relaxed);
    }
}

pub(crate) struct Section<'a> {
    label: &'a str,
    keywords: &'a str,
    matching_child: bool,
    header: egui::CollapsingHeader<'a>,
}

impl<'a> Section<'a> {
    pub(crate) fn new(label: &'a str) -> Self {
        Self {
            label,
            keywords: "",
            matching_child: false,
            header: egui::CollapsingHeader::new(label),
        }
    }

    pub(crate) fn keywords(mut self, keywords: &'a str) -> Self {
        self.keywords = keywords;
        self
    }

    pub(crate) fn id_salt(mut self, id: impl egui::AsIdSalt) -> Self {
        self.header = self.header.id_salt(id);
        self
    }

    pub(crate) fn default_open(mut self, open: bool) -> Self {
        self.header = self.header.default_open(open);
        self
    }

    pub(crate) fn matching_child(mut self, matches: bool) -> Self {
        self.matching_child = matches;
        self
    }

    pub(crate) fn show<R>(
        self,
        ui: &mut egui::Ui,
        body: impl FnOnce(&mut egui::Ui) -> R,
    ) -> Option<egui::collapsing_header::CollapsingResponse<R>> {
        if !searching(ui) {
            return Some(self.header.show(ui, body));
        }
        let query = query(ui).unwrap_or_default();
        let label_matches = matches(query, self.label);
        if !self.matching_child && !label_matches && !matches(query, self.keywords) {
            return None;
        }
        let search = search(ui).expect("active search");
        search.found.store(true, Ordering::Relaxed);
        let found = Arc::clone(&search.found);
        Some(self.header.open(Some(true)).show(ui, |ui| {
            if label_matches {
                ui.scope_builder(
                    egui::UiBuilder::new().ui_stack_info(
                        egui::UiStackInfo::default().with_tag_value(
                            TAG,
                            Search {
                                query: String::new(),
                                found,
                            },
                        ),
                    ),
                    body,
                )
                .inner
            } else {
                body(ui)
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui::HeadlessContext as _;

    #[test]
    fn search_opens_only_matching_sections_and_clear_restores_the_tree() {
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        let mut search_id = None;
        let mut frame = |input: Option<&str>| {
            let mut shown = Vec::new();
            if let Some(input) = input {
                context.data_mut(|data| {
                    data.insert_temp(search_id.expect("search field rendered"), input.to_owned());
                });
            }
            let output = context.run_test_ui(egui::RawInput::default(), |ui| {
                search_id = Some(ui.make_persistent_id(("settings-search", "mirror")));
                show(ui, "mirror", |ui| {
                    if Section::new("Display")
                        .keywords("Smooth Remove piston")
                        .show(ui, |_| shown.push("Display controls"))
                        .is_some()
                    {
                        shown.push("Display");
                    }
                    if Section::new("Measurements")
                        .keywords("RMS Minimum Maximum")
                        .default_open(true)
                        .show(ui, |_| shown.push("Measurement controls"))
                        .is_some()
                    {
                        shown.push("Measurements");
                    }
                });
            });
            let no_matches = output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "No matching settings")
            });
            (shown, no_matches)
        };

        let original = frame(None);
        assert_eq!(
            original,
            (
                vec!["Display", "Measurement controls", "Measurements"],
                false
            )
        );
        assert_eq!(
            frame(Some("  PISTON  ")),
            (vec!["Display controls", "Display"], false)
        );
        assert_eq!(frame(Some("not a mirror setting")), (vec![], true));
        assert_eq!(frame(Some("")), original);
    }
}
