//! Appearance controls shared by native and browser Settings menus.

use egui::{Context, FontData, FontDefinitions, FontFamily, Id};
use serde::{Deserialize, Serialize};

/// Independent choices for proportional and monospace fonts.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct Fonts {
    b612: bool,
    b612_mono: bool,
}

impl Fonts {
    fn id() -> Id {
        Id::unique("workstation-fonts")
    }

    pub fn current(ctx: &Context) -> Self {
        ctx.data_mut(|data| data.get_persisted(Self::id()))
            .unwrap_or_default()
    }

    /// Native eframe restores egui memory. The browser stores this preference
    /// explicitly alongside theme and zoom, without serializing other UI state.
    pub fn apply(self, ctx: &Context) {
        let mut fonts = FontDefinitions::default();
        for (enabled, family, name, bytes) in [
            (
                self.b612,
                FontFamily::Proportional,
                "B612",
                include_bytes!("../fonts/B612-Regular.ttf").as_slice(),
            ),
            (
                self.b612_mono,
                FontFamily::Monospace,
                "B612 Mono",
                include_bytes!("../fonts/B612Mono-Regular.ttf").as_slice(),
            ),
        ] {
            if enabled {
                fonts
                    .font_data
                    .insert(name.into(), FontData::from_static(bytes).into());
                // Retain the bundled fallback fonts for mathematical symbols and icons.
                fonts
                    .families
                    .entry(family)
                    .or_default()
                    .insert(0, name.into());
            }
        }
        ctx.data_mut(|data| data.insert_persisted(Self::id(), self));
        ctx.set_fonts(fonts);
    }
}

pub fn show(ui: &mut egui::Ui) {
    // Submenus close their nearest closable parent on selection. Keep
    // Preferences as that parent so choosing one family leaves both visible
    // when the menu is reopened.
    ui.strong("Appearance");
    ui.label("Theme");
    let mut preference = ui.options(|options| options.theme_preference);
    let mut changed = false;
    for (value, label) in [
        (egui::ThemePreference::System, "System"),
        (egui::ThemePreference::Dark, "Dark"),
        (egui::ThemePreference::Light, "Light"),
    ] {
        changed |= ui.radio_value(&mut preference, value, label).changed();
    }
    if changed {
        ui.set_theme(preference);
    }
    ui.separator();
    ui.label("Fonts");
    let previous = Fonts::current(ui.ctx());
    let mut fonts = previous;
    egui::Grid::new("font-choices")
        .num_columns(2)
        .show(ui, |ui| {
            for (family, selected, default, alternate) in [
                ("Proportional", &mut fonts.b612, "Ubuntu Light", "B612"),
                ("Monospace", &mut fonts.b612_mono, "Hack", "B612 Mono"),
            ] {
                let label = ui.label(family);
                // A separate popup would dismiss the parent Preferences menu.
                ui.menu_button(if *selected { alternate } else { default }, |ui| {
                    for (value, name) in [(false, default), (true, alternate)] {
                        if ui.selectable_value(selected, value, name).clicked() {
                            ui.close();
                        }
                    }
                })
                .response
                .labelled_by(label.id);
                ui.end_row();
            }
        });
    if fonts != previous {
        fonts.apply(ui.ctx());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui::HeadlessContext as _;

    #[test]
    fn font_choosers_switch_and_restore_each_family() {
        use egui_kittest::{Harness, kittest::Queryable as _};

        let mut harness = Harness::builder().build_ui(|ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                ui.menu_button("Preferences", show);
            });
        });
        for (family, option, b612, b612_mono) in [
            ("Proportional", "B612", true, false),
            ("Monospace", "B612 Mono", true, true),
            ("Proportional", "Ubuntu Light", false, true),
            ("Monospace", "Hack", false, false),
        ] {
            harness.get_by_label("Preferences").click();
            harness.run_steps(3);
            harness
                .get_by_role_and_label(egui::Role::Button, family)
                .click();
            harness.run_steps(3);
            harness.get_by_label(option).click();
            harness.run_steps(3);
            assert_eq!(Fonts::current(&harness.ctx), Fonts { b612, b612_mono });
        }
    }

    #[test]
    fn font_choices_are_independent_and_keep_symbol_fallbacks() {
        let ctx = Context::default();
        let defaults = FontDefinitions::default();
        assert_eq!(Fonts::current(&ctx), Fonts::default());
        for (b612, b612_mono) in [(true, false), (false, true), (true, true), (false, false)] {
            let choice = Fonts { b612, b612_mono };
            choice.apply(&ctx);
            let _ = ctx.run_test_ui(Default::default(), |ui| {
                show(ui);
                ui.monospace("−0.00001 µm · σ");
            });
            assert_eq!(Fonts::current(&ctx), choice);
            let selected = ctx.fonts(|fonts| fonts.definitions().clone());
            for (family, enabled, name) in [
                (FontFamily::Proportional, b612, "B612"),
                (FontFamily::Monospace, b612_mono, "B612 Mono"),
            ] {
                let chain = &selected.families[&family];
                assert_eq!(chain[0] == name, enabled);
                assert_eq!(&chain[usize::from(enabled)..], &defaults.families[&family]);
            }
        }
    }
}
