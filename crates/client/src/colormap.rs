//! Shared scalar color sampling and palette selection for image and DM views.

use crate::operator_view::{ColormapCatalog, ScalarColormap};

impl ScalarColormap {
    pub fn rgb(&self, level: u8) -> [u8; 3] {
        let [r, g, b, _] = sample(level, self).to_array();
        [r, g, b]
    }
}

pub(crate) fn sample(level: u8, colormap: &ScalarColormap) -> egui::Color32 {
    match colormap {
        ScalarColormap::Grayscale => egui::Color32::from_gray(level),
        ScalarColormap::Named(palette) => interpolate_stops(level, &palette.colors),
        ScalarColormap::Viridis => interpolate_stops(
            level,
            &[
                [68, 1, 84],
                [59, 82, 139],
                [33, 145, 140],
                [94, 201, 98],
                [253, 231, 37],
            ],
        ),
    }
}

fn interpolate_stops(level: u8, stops: &[[u8; 3]]) -> egui::Color32 {
    if stops.len() < 2 {
        return egui::Color32::from_gray(level);
    }
    let position = usize::from(level) * (stops.len() - 1);
    let left = (position / 256).min(stops.len() - 2);
    let fraction = if level == u8::MAX {
        255
    } else {
        (position % 256) as u16
    };
    let interpolate = |start: u8, end: u8| {
        ((u16::from(start) * (255 - fraction) + u16::from(end) * fraction) / 255) as u8
    };
    egui::Color32::from_rgb(
        interpolate(stops[left][0], stops[left + 1][0]),
        interpolate(stops[left][1], stops[left + 1][1]),
        interpolate(stops[left][2], stops[left + 1][2]),
    )
}

pub(crate) fn matches_settings(ui: &egui::Ui, catalog: &ColormapCatalog) -> bool {
    crate::settings_search::query(ui).is_some_and(|query| {
        !query.is_empty()
            && catalog.choices().any(|palette| {
                crate::settings_search::matches(query, palette.name())
                    || crate::settings_search::matches(query, palette.id())
            })
    })
}

pub(crate) fn show_choices(
    ui: &mut egui::Ui,
    selected: &mut ScalarColormap,
    catalog: &ColormapCatalog,
) {
    for colormap in catalog.choices() {
        if ui
            .selectable_value(selected, colormap.clone(), colormap.name())
            .clicked()
            && ui.stack().contained_in(egui::UiKind::Menu)
        {
            ui.close_kind(egui::UiKind::Menu);
        }
    }
}

pub(crate) fn show_selector(
    ui: &mut egui::Ui,
    id: impl egui::AsIdSalt,
    selected: &mut ScalarColormap,
    catalog: &ColormapCatalog,
) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(selected.name())
        .show_ui(ui, |ui| show_choices(ui, selected, catalog));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_diverging_stops_and_explicit_yaml_override_share_sampling() {
        let mut catalog = ColormapCatalog::default();
        let palette = catalog.resolve("blue-white-red").unwrap();
        assert_eq!(sample(0, &palette), egui::Color32::from_rgb(45, 105, 210));
        assert_eq!(
            sample(128, &palette),
            egui::Color32::from_rgb(232, 232, 228)
        );
        assert_eq!(sample(255, &palette), egui::Color32::from_rgb(220, 70, 45));
        catalog.append_yaml("schema_version: 1\ncolormap:\n- id: blue-white-red\n  name: Owner colors\n  colors: [[0,0,0],[0,255,0]]\n").unwrap();
        assert_eq!(
            catalog
                .choices()
                .filter(|palette| palette.id() == "blue-white-red")
                .count(),
            1
        );
        assert_eq!(
            sample(255, &catalog.resolve("blue-white-red").unwrap()),
            egui::Color32::GREEN
        );
    }
}
