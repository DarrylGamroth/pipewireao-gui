//! Shared File, Settings and connection controls for the workstation.

use std::time::Duration;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    OpenFits,
    OpenViewConfiguration,
    Connection,
    Quit,
}

pub struct Menu<'a> {
    pub connection: &'a str,
    pub fits: Result<(), &'a str>,
    pub view_configuration: Result<(), &'a str>,
    pub can_quit: bool,
}

pub struct Settings<'a> {
    pub show_source_control_tooltips: &'a mut bool,
    pub display_period: &'a mut Duration,
    pub can_change_rate: bool,
}

pub fn show(ui: &mut egui::Ui, menu: Menu<'_>, settings: Settings<'_>) -> Option<Action> {
    let mut action = None;
    egui::MenuBar::new().ui(ui, |ui| {
        ui.menu_button("File", |ui| {
            for (label, available, intent) in [
                ("Open FITS…", menu.fits, Action::OpenFits),
                (
                    "Open view configuration…",
                    menu.view_configuration,
                    Action::OpenViewConfiguration,
                ),
            ] {
                let button = ui.add_enabled(available.is_ok(), egui::Button::new(label));
                if let Err(reason) = available {
                    button.on_disabled_hover_text(reason);
                } else if button.clicked() {
                    action = Some(intent);
                    ui.close();
                }
            }
            if menu.can_quit {
                ui.separator();
                if ui.button("Quit").clicked() {
                    action = Some(Action::Quit);
                    ui.close();
                }
            }
        });
        ui.menu_button("Settings", |ui| show_settings(ui, settings));
        ui.separator();
        if ui
            .button(menu.connection)
            .on_hover_text("Connection")
            .clicked()
        {
            action = Some(Action::Connection);
        }
    });
    ui.separator();
    action
}

pub fn show_settings(ui: &mut egui::Ui, settings: Settings<'_>) {
    use crate::workspace::{MAXIMUM_UPDATE_RATE_MILLIS, MINIMUM_UPDATE_RATE_MILLIS};

    ui.set_min_width(250.0);
    crate::appearance::show(ui);
    ui.separator();
    ui.checkbox(
        settings.show_source_control_tooltips,
        "Show source control help",
    );
    ui.label("Display rate")
        .on_hover_text("The display rate does not change acquisition.");
    let period = settings.display_period;
    let presets = [
        ("10 Hz", Duration::from_millis(100)),
        ("15 Hz", Duration::from_millis(67)),
        ("30 Hz", crate::client::DEFAULT_OBSERVATION_UPDATE_RATE),
    ];
    let label = presets
        .iter()
        .find(|(_, value)| value == period)
        .map_or_else(
            || format!("{} ms", period.as_millis()),
            |(label, _)| (*label).to_owned(),
        );
    ui.add_enabled_ui(settings.can_change_rate, |ui| {
        ui.menu_button(label, |ui| {
            for (label, value) in presets {
                if ui.selectable_value(period, value, label).clicked() {
                    ui.close();
                }
            }
            let mut millis = period.as_millis() as u64;
            if ui
                .add(
                    egui::DragValue::new(&mut millis)
                        .range(MINIMUM_UPDATE_RATE_MILLIS..=MAXIMUM_UPDATE_RATE_MILLIS)
                        .suffix(" ms"),
                )
                .changed()
            {
                *period = Duration::from_millis(millis);
            }
        });
    })
    .response
    .on_disabled_hover_text("Reconnect to change the display rate.");
}

pub fn show_status_bar(
    ui: &mut egui::Ui,
    notice: Option<&str>,
    errors: [Option<&str>; 3],
    summary: impl FnOnce(&mut egui::Ui),
) {
    let mut messages = [notice, errors[0], errors[1], errors[2]];
    for index in 1..messages.len() {
        if messages[..index].contains(&messages[index]) {
            messages[index] = None;
        }
    }
    let present = messages.iter().flatten().count();
    let size = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(
        size,
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            let label = if present == 0 {
                egui::RichText::new("Messages")
            } else {
                egui::RichText::new(format!("Messages ({present})"))
            };
            let label = if errors.iter().any(Option::is_some) {
                label.color(ui.visuals().error_fg_color)
            } else {
                label
            };
            let button = ui
                .add_enabled_ui(present > 0, |ui| {
                    ui.add_sized(
                        [size.x.min(100.0), size.y],
                        egui::Button::new(label).truncate(),
                    )
                })
                .inner;
            egui::Popup::menu(&button)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    let viewport = ui.ctx().content_rect();
                    ui.set_width((viewport.width() - 24.0).clamp(1.0, 480.0));
                    egui::ScrollArea::vertical()
                        .max_height((viewport.height() * 0.5).min(240.0))
                        .show(ui, |ui| {
                            for (index, message) in messages.into_iter().enumerate() {
                                if let Some(message) = message {
                                    let text = egui::RichText::new(message);
                                    let text = if index == 0 {
                                        text
                                    } else {
                                        text.color(ui.visuals().error_fg_color)
                                    };
                                    ui.add(egui::Label::new(text).wrap().selectable(true));
                                }
                            }
                        });
                });
            if ui.available_width() > 0.0 {
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.set_clip_rect(ui.clip_rect().intersect(ui.max_rect()));
                    summary(ui);
                });
            }
        },
    );
}

/// Name the action independently of the session shown in the status row.
pub fn connection_label(connected: bool, reconnect: bool) -> &'static str {
    if reconnect {
        "Reconnect…"
    } else if connected {
        "Connection…"
    } else {
        "Connect…"
    }
}

/// Both hosts put their connection-specific fields and the shared picker in this modal.
pub fn connection_dialog<T>(
    context: &egui::Context,
    contents: impl FnOnce(&mut egui::Ui) -> T,
) -> Option<T> {
    let response =
        egui::Modal::new(egui::Id::unique("workstation-connection")).show(context, |ui| {
            ui.set_width(420.0);
            ui.heading("Connection");
            let action = contents(ui);
            ui.separator();
            (action, ui.button("Cancel").clicked())
        });
    (!response.should_close() && !response.inner.1).then_some(response.inner.0)
}
