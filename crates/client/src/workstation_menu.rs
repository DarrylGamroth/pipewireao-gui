//! Shared workstation menus, connection controls and panel help.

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
    show_with_file_actions(ui, menu, settings, |_| {})
}

/// Native hosts may offer local file viewers without granting browser file access.
pub fn show_with_file_actions(
    ui: &mut egui::Ui,
    menu: Menu<'_>,
    settings: Settings<'_>,
    files: impl FnOnce(&mut egui::Ui),
) -> Option<Action> {
    let mut action = None;
    egui::MenuBar::new().ui(ui, |ui| {
        ui.ctx().accesskit_node_builder(ui.unique_id(), |node| {
            node.set_role(egui::Role::Group);
            node.set_label("Workstation controls");
        });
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
            files(ui);
            if menu.can_quit {
                ui.separator();
                if ui.button("Quit").clicked() {
                    action = Some(Action::Quit);
                    ui.close();
                }
            }
        });
        ui.menu_button("Preferences", |ui| show_settings(ui, settings));
        ui.menu_button("Help", |ui| {
            if ui.button("Panel help…").clicked() {
                ui.ctx().data_mut(|data| data.insert_temp(help_id(), true));
                ui.close();
            }
        });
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

fn help_id() -> egui::Id {
    egui::Id::unique("workstation-help")
}

/// The menu and F1 share the focused panel's help on both graphical hosts.
pub(crate) fn show_help(context: &egui::Context, contents: impl FnOnce(&mut egui::Ui)) {
    let id = help_id();
    let mut open = context
        .data(|data| data.get_temp::<bool>(id))
        .unwrap_or(false);
    let modal = context.memory(|m| m.top_modal_layer());
    if (modal.is_none() || open)
        && context.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F1))
    {
        open = !open;
    }
    if open {
        let dialog = egui::Modal::new(id)
            .area(egui::Modal::default_area(id).accessible_name("Panel help"))
            .show(context, |ui| {
                ui.heading("Panel help");
                egui::ScrollArea::vertical()
                    .max_height(context.content_rect().height() * 0.7)
                    .show(ui, contents);
                ui.separator();
                ui.button("Close").clicked()
            });
        open = !dialog.inner && !dialog.should_close();
    }
    context.data_mut(|data| data.insert_temp(id, open));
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

pub fn show_status_bar(ui: &mut egui::Ui, summary: impl FnOnce(&mut egui::Ui)) {
    let size = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(
        size,
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_clip_rect(ui.clip_rect().intersect(ui.max_rect()));
            summary(ui);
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
    let response = egui::Modal::new(egui::Id::unique("workstation-connection"))
        .area(
            egui::Modal::default_area(egui::Id::unique("workstation-connection"))
                .accessible_name("Connection"),
        )
        .show(context, |ui| {
            ui.set_width(420.0);
            ui.heading("Connection");
            let action = contents(ui);
            ui.separator();
            (action, ui.button("Cancel").clicked())
        });
    (!response.should_close() && !response.inner.1).then_some(response.inner.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable as _};

    #[test]
    fn help_menu_and_f1_open_and_close_the_current_panel_help() {
        let mut harness = Harness::builder().build_ui(|ui| {
            let mut period = Duration::from_millis(100);
            let mut tooltips = true;
            show(
                ui,
                Menu {
                    can_quit: false,
                    fits: Ok(()),
                    view_configuration: Ok(()),
                    connection: "Connect…",
                },
                Settings {
                    can_change_rate: false,
                    display_period: &mut period,
                    show_source_control_tooltips: &mut tooltips,
                },
            );
            show_help(ui.ctx(), |ui| {
                ui.label("Help for the selected panel");
            });
        });
        harness.get_by_label("Help").click();
        harness.run_steps(3);
        harness.get_by_label("Panel help…").click();
        harness.run_steps(3);
        harness.get_by_label("Help for the selected panel");
        harness.get_by_label("Close").click();
        harness.run_steps(3);
        assert!(
            harness
                .query_by_label("Help for the selected panel")
                .is_none()
        );
        harness.key_press(egui::Key::F1);
        harness.run_steps(3);
        harness.get_by_label("Help for the selected panel");
        harness.key_press(egui::Key::Escape);
        harness.run_steps(3);
        assert!(
            harness
                .query_by_label("Help for the selected panel")
                .is_none()
        );
    }
}
