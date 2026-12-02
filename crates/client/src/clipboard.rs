//! Host-declared clipboard availability shared by all panel actions.

fn key() -> egui::Id {
    egui::Id::unique("clipboard-available")
}

pub fn set_available(context: &egui::Context, available: bool) {
    context.data_mut(|data| data.insert_temp(key(), available));
}

pub fn available(context: &egui::Context) -> bool {
    context.data(|data| data.get_temp::<bool>(key()).unwrap_or(true))
}

pub fn button(ui: &mut egui::Ui, label: &str, has_value: bool) -> egui::Response {
    let available = available(ui.ctx());
    let response = ui.add_enabled(available && has_value, egui::Button::new(label));
    if available {
        response
    } else {
        response.on_disabled_hover_text("Clipboard unavailable in this browser context. Use HTTPS or export the data to a file.")
    }
}
