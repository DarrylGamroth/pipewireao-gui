//! Appearance controls shared by native and browser Settings menus.

pub fn show(ui: &mut egui::Ui) {
    egui::CollapsingHeader::new("Appearance")
        .id_salt("settings-appearance")
        .default_open(true)
        .show(ui, |ui| {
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
        });
}
