//! Shared responsive layout for visualization panels with settings trees.

use std::hash::Hash;

use egui::{self, Vec2};
use serde::{Deserialize, Serialize};

use super::finite_panel_extent;

const SIDE_BY_SIDE_MINIMUM_WIDTH: f32 = 680.0;
const SETTINGS_WIDTH_FRACTION: f32 = 0.32;
const MINIMUM_SETTINGS_WIDTH: f32 = 240.0;
const MAXIMUM_DEFAULT_SETTINGS_WIDTH: f32 = 360.0;
const MAXIMUM_SETTINGS_WIDTH: f32 = 900.0;
const MINIMUM_DISPLAY_WIDTH: f32 = 200.0;
const SHELF_HANDLE_SIZE: f32 = 28.0;
const STACKED_SETTINGS_HEIGHT_FRACTION: f32 = 0.38;
const MINIMUM_STACKED_SETTINGS_HEIGHT: f32 = 120.0;
const MAXIMUM_STACKED_SETTINGS_HEIGHT: f32 = 260.0;
const READOUT_CONTENT_WIDTH: f32 = 104.0;

pub const AWAITING_DATA: &str = "Awaiting data";
pub const DATA_UNAVAILABLE: &str = "Data unavailable";
pub(crate) const DATA_AVAILABLE: &str = "Data available";
pub const DATA_STALE: &str = "Data stale";
pub(crate) const DATA_INCOMPATIBLE: &str = "Incompatible data";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PanelArea {
    Display,
    Settings,
}

/// Render the existing panel together, or move its controls beside the workspace.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PanelContent {
    Combined,
    Display,
    Settings,
}

/// Which edge owns a shelf, relative to its orientation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShelfSide {
    /// Left for vertical shelves; top for horizontal shelves.
    Leading,
    /// Right for vertical shelves; bottom for horizontal shelves.
    Trailing,
}

/// Axis of a shelf's divider and resize interaction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShelfOrientation {
    /// A vertical divider, resized horizontally.
    Vertical,
    /// A horizontal divider, resized vertically.
    Horizontal,
}

/// Content visited by the shared shelf layout.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShelfArea {
    /// The remaining display or workspace.
    Content,
    /// The collapsible shelf's contents.
    Shelf,
}

/// Placement and size limits, independent of the shelf's saved state.
pub struct ShelfOptions {
    /// Stable identity for this shelf's controls and child contents.
    pub id: egui::Id,
    /// Optional existing identity for the remaining content.
    pub content_id: Option<egui::Id>,
    /// Optional existing identity for the shelf contents.
    pub shelf_content_id: Option<egui::Id>,
    /// Short name used by Show and Hide tooltips.
    pub name: &'static str,
    /// Fixed edge of the shelf.
    pub side: ShelfSide,
    /// Divider and resize orientation.
    pub orientation: ShelfOrientation,
    /// Allowed expanded width or height.
    pub extent_range: std::ops::RangeInclusive<f32>,
    /// Space reserved for the remaining content along the resize axis.
    pub minimum_content_extent: f32,
}

/// Independent presentation state for a shelf, without source or control state.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ShelfLayout {
    // Preserve the existing Settings serialization fields.
    preferred_width: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preferred_height: Option<f32>,
    #[serde(default)]
    collapsed: bool,
}

/// Compatibility name for the existing Settings API and saved workspace state.
pub type SettingsLayout = ShelfLayout;

impl Default for ShelfLayout {
    fn default() -> Self {
        Self::new(320.0)
    }
}

impl ShelfLayout {
    /// Create an open shelf with an independent preferred width.
    pub fn new(preferred_width: f32) -> Self {
        Self {
            preferred_width,
            preferred_height: None,
            collapsed: false,
        }
    }

    /// Whether the shelf's contents are shown.
    pub fn is_open(&self) -> bool {
        !self.collapsed
    }

    /// Change this shelf's visibility without changing its saved dimensions.
    pub fn set_open(&mut self, open: bool) {
        self.collapsed = !open;
    }

    pub fn preferred_width(&self) -> f32 {
        self.preferred_width
    }

    /// Normalize the legacy Settings dimensions when restoring workspace state.
    pub fn normalize(&mut self) {
        self.normalize_axis(
            ShelfOrientation::Vertical,
            MINIMUM_SETTINGS_WIDTH,
            MAXIMUM_SETTINGS_WIDTH,
        );
        self.normalize_axis(
            ShelfOrientation::Horizontal,
            MINIMUM_STACKED_SETTINGS_HEIGHT,
            MAXIMUM_STACKED_SETTINGS_HEIGHT,
        );
    }

    fn normalize_axis(&mut self, orientation: ShelfOrientation, minimum: f32, maximum: f32) {
        if orientation == ShelfOrientation::Horizontal {
            self.preferred_height = self
                .preferred_height
                .filter(|height| height.is_finite())
                .map(|height| height.clamp(minimum, maximum));
            return;
        }
        self.preferred_width = if self.preferred_width.is_finite() {
            self.preferred_width.clamp(minimum, maximum)
        } else {
            320.0_f32.clamp(minimum, maximum)
        };
    }

    /// Show the responsive Settings shelf through the shared layout.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        fallback_size: Vec2,
        show_area: impl FnMut(PanelArea, &mut egui::Ui),
    ) {
        self.normalize();
        show_settings_layout(ui, fallback_size, self, show_area);
    }

    /// Lay out, resize and toggle this shelf using egui's built-in panel resizer.
    pub fn show_shelf(
        &mut self,
        ui: &mut egui::Ui,
        fallback_size: Vec2,
        options: ShelfOptions,
        mut show_area: impl FnMut(ShelfArea, &mut egui::Ui),
    ) {
        let available = ui.available_size_before_wrap();
        let size = egui::vec2(
            finite_panel_extent(available.x, fallback_size.x),
            finite_panel_extent(available.y, fallback_size.y),
        );
        let horizontal = options.orientation == ShelfOrientation::Horizontal;
        let total = if horizontal { size.y } else { size.x };
        let rail_extent = (SHELF_HANDLE_SIZE
            + if self.collapsed {
                0.0
            } else {
                // Leave the complete centered button outside the native resize grip.
                2.0 * ui.style().interaction.resize_grab_radius_side
            })
        .min(total);
        let requested_min = options.extent_range.start().max(0.0);
        let requested_max = options.extent_range.end().max(requested_min);
        self.normalize_axis(options.orientation, requested_min, requested_max);
        let maximum = (total - rail_extent - options.minimum_content_extent.max(0.0))
            .max(0.0)
            .min(requested_max);
        let minimum = requested_min.min(maximum);
        let preferred = if horizontal {
            self.preferred_height
                .unwrap_or(total * STACKED_SETTINGS_HEIGHT_FRACTION)
        } else {
            self.preferred_width
        };
        if !self.collapsed {
            let extent = preferred.clamp(minimum, maximum);
            let panel_salt = options.id.with("shelf-panel").with(horizontal);
            let panel_id = ui.scope_id().with(panel_salt);
            // ShelfLayout owns the preference. Seed the public widget geometry
            // so a temporary window-size constraint cannot replace that preference.
            let seed = egui::containers::PanelState {
                outer_rect: egui::Rect::from_min_size(
                    ui.available_rect_before_wrap().min,
                    if horizontal {
                        egui::vec2(size.x, extent)
                    } else {
                        egui::vec2(extent, size.y)
                    },
                ),
            };
            ui.data_mut(|data| *data.get_persisted_mut_or(panel_id, seed) = seed);
            let response = shelf_panel(panel_salt, options.side, options.orientation)
                .default_size(extent)
                .size_range(minimum..=maximum)
                .resizable(true)
                // Keep shelf extents in usable pixels; egui 0.37 otherwise reserves
                // separator margin outside the content. Paint the idle line inside;
                // the native resizer paints its hover/drag highlight afterwards.
                .show_separator_line(false)
                .frame(egui::Frame::NONE)
                .show(ui, |ui| {
                    let rect = ui.available_rect_before_wrap();
                    let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
                    match (options.orientation, options.side) {
                        (ShelfOrientation::Vertical, ShelfSide::Leading) => {
                            ui.painter().vline(rect.right(), rect.y_range(), stroke)
                        }
                        (ShelfOrientation::Vertical, ShelfSide::Trailing) => {
                            ui.painter().vline(rect.left(), rect.y_range(), stroke)
                        }
                        (ShelfOrientation::Horizontal, ShelfSide::Leading) => {
                            ui.painter().hline(rect.x_range(), rect.bottom(), stroke)
                        }
                        (ShelfOrientation::Horizontal, ShelfSide::Trailing) => {
                            ui.painter().hline(rect.x_range(), rect.top(), stroke)
                        }
                    };
                    show_in_rect(
                        ui,
                        rect,
                        options
                            .shelf_content_id
                            .unwrap_or_else(|| options.id.with(ShelfArea::Shelf as u8)),
                        |ui| show_area(ShelfArea::Shelf, ui),
                    );
                    // Fixed child bounds prevent long controls from expanding the shelf.
                    ui.allocate_rect(rect, egui::Sense::hover());
                });
            let actual = if horizontal {
                response.response.rect.height()
            } else {
                response.response.rect.width()
            };
            // Retain a larger preference while the window clips it. A drag back
            // inside the visible limit still updates the preference normally.
            if preferred <= maximum || actual < maximum - 0.5 {
                let actual = actual.clamp(requested_min, requested_max);
                if horizontal {
                    self.preferred_height = Some(actual);
                } else {
                    self.preferred_width = actual;
                }
            }
        }
        let mut rail = egui::Rect::NOTHING;
        shelf_panel(
            options.id.with("shelf-rail").with(horizontal),
            options.side,
            options.orientation,
        )
        .exact_size(rail_extent)
        .resizable(false)
        .show_separator_line(false)
        .frame(egui::Frame::NONE)
        .show(ui, |ui| {
            rail = ui.available_rect_before_wrap();
            ui.allocate_rect(rail, egui::Sense::hover());
        });
        let rect = ui.available_rect_before_wrap();
        show_in_rect(
            ui,
            rect,
            options
                .content_id
                .unwrap_or_else(|| options.id.with(ShelfArea::Content as u8)),
            |ui| show_area(ShelfArea::Content, ui),
        );
        ui.allocate_rect(rect, egui::Sense::hover());
        let outward = if options.side == ShelfSide::Leading {
            -1.0
        } else {
            1.0
        };
        let label = format!(
            "{} {}",
            if self.collapsed { "Show" } else { "Hide" },
            options.name
        );
        if paint_shelf_handle(
            ui,
            rail,
            options.id.with(format!("{}-shelf", options.name)),
            horizontal,
            if self.collapsed { -outward } else { outward },
            &label,
        )
        .clicked()
        {
            self.collapsed = !self.collapsed;
            ui.ctx().request_repaint();
        }
    }
}

fn shelf_panel(id: egui::Id, side: ShelfSide, orientation: ShelfOrientation) -> egui::Panel {
    match (side, orientation) {
        (ShelfSide::Leading, ShelfOrientation::Vertical) => egui::Panel::left(id),
        (ShelfSide::Trailing, ShelfOrientation::Vertical) => egui::Panel::right(id),
        (ShelfSide::Leading, ShelfOrientation::Horizontal) => egui::Panel::top(id),
        (ShelfSide::Trailing, ShelfOrientation::Horizontal) => egui::Panel::bottom(id),
    }
}

pub(crate) fn show_panel_content(
    ui: &mut egui::Ui,
    fallback_size: Vec2,
    content: PanelContent,
    panel_id: egui::Id,
    mut show_area: impl FnMut(PanelArea, &mut egui::Ui),
) {
    // A panel's drawer and popup share model state but are separate widget trees.
    let panel_id = panel_id.with(ui.layer_id());
    match content {
        PanelContent::Combined => show_display_and_settings(ui, fallback_size, |area, ui| {
            let id = panel_id.with("content-area").with(area as u8);
            ui.scope_builder(egui::UiBuilder::new().scope_id(id), |ui| {
                show_area(area, ui)
            });
        }),
        PanelContent::Display | PanelContent::Settings => {
            let area = if content == PanelContent::Display {
                PanelArea::Display
            } else {
                PanelArea::Settings
            };
            let id = panel_id.with("content-area").with(area as u8);
            ui.scope_builder(egui::UiBuilder::new().scope_id(id), |ui| {
                show_area(area, ui)
            });
        }
    }
}

/// Missing data is an empty state. Retained stale or incompatible data needs attention.
pub(super) fn data_status_color(ui: &egui::Ui, status: &str) -> egui::Color32 {
    match status {
        DATA_STALE | DATA_INCOMPATIBLE => ui.visuals().warn_fg_color,
        AWAITING_DATA | DATA_UNAVAILABLE | "Disconnected" => ui.visuals().weak_text_color(),
        _ => ui.visuals().strong_text_color(),
    }
}

/// Compact body-style status row, independent of dock title and settings visibility.
pub(crate) fn show_panel_header(
    ui: &mut egui::Ui,
    status: &str,
    show_authority: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    ui.horizontal(|ui| {
        // Status changes must not move the display below this row. Full labels
        // remain available through the callers' status and authority tooltips.
        ui.set_min_height(ui.text_style_height(&egui::TextStyle::Body));
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
        ui.add(
            egui::Label::new(egui::RichText::new(status).color(data_status_color(ui, status)))
                .truncate(),
        );
        show_authority(ui);
    })
    .response
}

/// Paint a data status inside a caller-owned canvas.
pub(crate) fn paint_data_status(
    ui: &egui::Ui,
    canvas: egui::Rect,
    corner_radius: f32,
    status: &str,
) {
    ui.painter()
        .rect_filled(canvas, corner_radius, ui.visuals().extreme_bg_color);
    ui.painter().text(
        canvas.center(),
        egui::Align2::CENTER_CENTER,
        status,
        egui::TextStyle::Body.resolve(ui.style()),
        data_status_color(ui, status),
    );
}

/// Shows a display and resizable settings tree, placing settings below when narrow.
/// The preferred width belongs to the panel's stable egui identity, not a data source.
pub(super) fn show_display_and_settings(
    ui: &mut egui::Ui,
    fallback_size: Vec2,
    show_area: impl FnMut(PanelArea, &mut egui::Ui),
) {
    let width_id = ui.scope_id().with("panel-areas").with("settings-layout");
    let mut layout = ui
        .data(|data| data.get_temp::<SettingsLayout>(width_id))
        .unwrap_or_else(|| SettingsLayout {
            preferred_width: (finite_panel_extent(ui.available_width(), fallback_size.x)
                * SETTINGS_WIDTH_FRACTION)
                .clamp(MINIMUM_SETTINGS_WIDTH, MAXIMUM_DEFAULT_SETTINGS_WIDTH),
            ..Default::default()
        });
    show_settings_layout(ui, fallback_size, &mut layout, show_area);
    ui.data_mut(|data| data.insert_temp(width_id, layout));
}

fn show_settings_layout(
    ui: &mut egui::Ui,
    fallback_size: Vec2,
    layout: &mut SettingsLayout,
    mut show_area: impl FnMut(PanelArea, &mut egui::Ui),
) {
    let stacked =
        finite_panel_extent(ui.available_width(), fallback_size.x) < SIDE_BY_SIDE_MINIMUM_WIDTH;
    layout.show_shelf(
        ui,
        fallback_size,
        ShelfOptions {
            id: ui.scope_id().with("panel-areas"),
            content_id: None,
            shelf_content_id: None,
            name: "settings",
            side: ShelfSide::Trailing,
            orientation: if stacked {
                ShelfOrientation::Horizontal
            } else {
                ShelfOrientation::Vertical
            },
            extent_range: if stacked {
                MINIMUM_STACKED_SETTINGS_HEIGHT..=MAXIMUM_STACKED_SETTINGS_HEIGHT
            } else {
                MINIMUM_SETTINGS_WIDTH..=MAXIMUM_SETTINGS_WIDTH
            },
            minimum_content_extent: if stacked { 0.0 } else { MINIMUM_DISPLAY_WIDTH },
        },
        |area, ui| {
            show_area(
                match area {
                    ShelfArea::Content => PanelArea::Display,
                    ShelfArea::Shelf => PanelArea::Settings,
                },
                ui,
            )
        },
    );
}

fn show_in_rect(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    id: egui::Id,
    show: impl FnOnce(&mut egui::Ui),
) {
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .scope_id(id)
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.set_clip_rect(ui.clip_rect().intersect(rect));
    show(&mut child);
}

fn shelf_handle_rect(rail: egui::Rect) -> egui::Rect {
    egui::Rect::from_center_size(
        rail.center(),
        egui::vec2(
            SHELF_HANDLE_SIZE.min(rail.width()),
            SHELF_HANDLE_SIZE.min(rail.height()),
        ),
    )
}

fn paint_shelf_handle(
    ui: &mut egui::Ui,
    rail: egui::Rect,
    id: egui::Id,
    stacked: bool,
    direction: f32,
    label: &str,
) -> egui::Response {
    let handle = shelf_handle_rect(rail);
    let size = handle.size();
    let response = ui.interact(handle, id, egui::Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, response.enabled(), label));
    let visuals = ui.style().interact(&response);
    let painter = ui.painter();
    let stroke = egui::Stroke::new(1.5_f32, ui.visuals().widgets.noninteractive.fg_stroke.color);
    if stacked {
        painter.hline(rail.x_range(), rail.center().y, stroke);
    } else {
        painter.vline(rail.center().x, rail.y_range(), stroke);
    }
    painter.rect_filled(
        handle.shrink(2.0_f32.min(size.x.min(size.y) * 0.25)),
        4.0,
        visuals.bg_fill,
    );
    let radius = (size.x.min(size.y) * 0.18).min(5.0);
    let center = handle.center();
    let points = if stacked {
        vec![
            center + egui::vec2(-radius, -direction * radius * 0.5),
            center + egui::vec2(0.0, direction * radius * 0.5),
            center + egui::vec2(radius, -direction * radius * 0.5),
        ]
    } else {
        vec![
            center + egui::vec2(-direction * radius * 0.5, -radius),
            center + egui::vec2(direction * radius * 0.5, 0.0),
            center + egui::vec2(-direction * radius * 0.5, radius),
        ]
    };
    painter.add(egui::Shape::line(
        points,
        egui::Stroke::new(2.0_f32, visuals.fg_stroke.color),
    ));
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label)
}

/// Keep a Settings combobox menu above its parent popup.
pub(crate) fn settings_combo(
    ui: &mut egui::Ui,
    combo: egui::ComboBox<'_>,
    choices: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    let parent = ui.layer_id();
    combo
        .show_ui(ui, |ui| {
            let menu = ui.layer_id();
            if parent.order == menu.order {
                // Settings and its dropdown share the foreground order in the popup.
                ui.ctx().set_sublayer(parent, menu);
            }
            choices(ui);
        })
        .response
}

/// Compact, striped label/control rows with shared left alignment and sizing.
pub(crate) fn show_settings_grid<R>(
    ui: &mut egui::Ui,
    id_salt: impl Hash + std::fmt::Debug,
    show_controls: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let width = ui.available_width();
    let label_width = settings_label_width(width);
    let spacing = ui.spacing().item_spacing.x;
    let value_width = egui::WidgetText::from("-0.0000")
        .into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            ui.style().drag_value_text_style.clone(),
        )
        .size()
        .x
        + 2.0 * ui.spacing().button_padding.x;
    ui.scope(|ui| {
        let control_width = (width - label_width - spacing).max(1.0);
        ui.spacing_mut().slider_width =
            (control_width - value_width.max(ui.spacing().interact_size.x) - spacing).max(1.0);
        ui.spacing_mut().combo_width = control_width;
        egui::Grid::new(id_salt)
            .num_columns(2)
            .min_col_width(label_width)
            .striped(true)
            .show(ui, show_controls)
            .inner
    })
    .inner
}

/// Shared width for labels in settings grids and generic property editors.
pub(crate) fn settings_label_width(width: f32) -> f32 {
    (width * 0.42).clamp(64.0, 180.0).min(width.max(1.0))
}

/// Keep immutable values compact; hover and Copy value retain the complete text.
pub(crate) fn settings_value(ui: &mut egui::Ui, value: &str) -> egui::Response {
    let response = settings_text(
        ui,
        egui::vec2(
            ui.available_width(),
            ui.text_style_height(&egui::TextStyle::Body),
        ),
        egui::Label::new(value).truncate().selectable(true),
    );
    response.context_menu(|ui| {
        if crate::clipboard::button(ui, "Copy value", true).clicked() {
            ui.ctx().copy_text(value.to_owned());
            ui.close();
        }
    });
    response
}

/// Reserve a bounded label column while retaining the shared text placement.
pub(crate) fn settings_label(ui: &mut egui::Ui, text: &str, width: f32) -> egui::Response {
    settings_text(
        ui,
        egui::vec2(width, ui.spacing().interact_size.y),
        egui::Label::new(text).truncate(),
    )
}

fn settings_text(ui: &mut egui::Ui, size: egui::Vec2, label: egui::Label) -> egui::Response {
    let response = ui.allocate_ui_with_layout(
        size,
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_width(ui.available_width());
            ui.add(label)
        },
    );
    response.inner.union(response.response)
}

/// One settings-grid row with a labelled checkbox; either column can toggle it.
pub(crate) fn settings_checkbox(ui: &mut egui::Ui, value: &mut bool, text: &str) -> egui::Response {
    settings_checkbox_enabled(ui, true, value, text)
}

/// Preserve both grid columns when disabling a row; nested child UIs collapse them.
pub(crate) fn settings_checkbox_enabled(
    ui: &mut egui::Ui,
    enabled: bool,
    value: &mut bool,
    text: &str,
) -> egui::Response {
    let label = ui.add_enabled(enabled, egui::Label::new(text).sense(egui::Sense::click()));
    let mut checkbox = ui
        .add_enabled(enabled, egui::Checkbox::without_text(value))
        .labelled_by(label.id);
    if label.clicked() {
        *value = !*value;
        checkbox.mark_changed();
    }
    checkbox.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::CheckBox,
            enabled && ui.is_enabled(),
            *value,
            text,
        )
    });
    ui.end_row();
    checkbox.union(label)
}

/// Measurement selection rows inside a shared settings grid.
pub(crate) fn measurement_checkboxes<M: Copy + PartialEq>(
    ui: &mut egui::Ui,
    selected: &mut Vec<M>,
    choices: impl IntoIterator<Item = (M, &'static str, &'static str)>,
) {
    for (measurement, label, description) in choices {
        let mut enabled = selected.contains(&measurement);
        let response = settings_checkbox(ui, &mut enabled, label);
        let changed = response.changed();
        if !description.is_empty() {
            response.on_hover_text(description);
        }
        if changed {
            if enabled {
                selected.push(measurement);
            } else {
                selected.retain(|value| *value != measurement);
            }
        }
    }
}

/// Returns the vertical space occupied by a fixed-cell readout grid.
#[cfg(test)]
pub(crate) fn readout_block_height<'a>(
    ui: &egui::Ui,
    available_width: f32,
    labels: impl IntoIterator<Item = &'a str>,
) -> f32 {
    readout_block_height_with_lines(ui, available_width, labels, 1)
}

/// Returns the grid height with an explicit number of numeric lines per card.
pub(crate) fn readout_block_height_with_lines<'a>(
    ui: &egui::Ui,
    available_width: f32,
    labels: impl IntoIterator<Item = &'a str>,
    value_lines: usize,
) -> f32 {
    let content_width = readout_content_width(ui);
    let heights: Vec<_> = labels
        .into_iter()
        .map(|label| readout_content_height(ui, label, content_width, value_lines))
        .collect();
    if heights.is_empty() {
        return 0.0;
    }

    let margin = readout_frame(ui).total_margin();
    let outer_width = content_width + margin.left + margin.right;
    let columns = readout_column_count(
        available_width,
        heights.len(),
        outer_width,
        ui.spacing().item_spacing.x,
    );
    let rows = heights.len().div_ceil(columns);
    heights
        .chunks(columns)
        .map(|row| row.iter().copied().fold(0.0, f32::max) + margin.top + margin.bottom)
        .sum::<f32>()
        + rows.saturating_sub(1) as f32 * ui.spacing().item_spacing.y
}

pub(crate) fn readout_width(ui: &egui::Ui) -> f32 {
    let margin = readout_frame(ui).total_margin();
    readout_content_width(ui) + margin.left + margin.right
}

fn readout_frame(ui: &egui::Ui) -> egui::Frame {
    egui::Frame::group(ui.style()).inner_margin(egui::Margin::symmetric(4, 1))
}

fn readout_content_width(ui: &egui::Ui) -> f32 {
    // Keep signed scientific values on one line at enlarged font sizes.
    let numeric_width = egui::WidgetText::from(egui::RichText::new("-1.0000e-308").monospace())
        .into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Monospace,
        )
        .size()
        .x;
    READOUT_CONTENT_WIDTH.max(numeric_width.ceil())
}

fn readout_content_height(
    ui: &egui::Ui,
    label: &str,
    content_width: f32,
    value_lines: usize,
) -> f32 {
    let label_height = egui::WidgetText::from(egui::RichText::new(label))
        .into_galley(
            ui,
            Some(egui::TextWrapMode::Wrap),
            content_width,
            egui::TextStyle::Body,
        )
        .size()
        .y;
    label_height + value_lines as f32 * ui.text_style_height(&egui::TextStyle::Monospace)
}

/// Shows compact readouts in a deterministic fixed-cell grid.
#[cfg(test)]
pub(crate) fn show_readouts<'a>(
    ui: &mut egui::Ui,
    id_salt: impl Hash + std::fmt::Debug,
    readouts: impl IntoIterator<Item = (&'a str, String)>,
) -> egui::Response {
    show_readouts_with_lines(ui, id_salt, readouts, 1)
}

/// Shows fixed-height readout cards with multiple numeric lines.
pub(crate) fn show_readouts_with_lines<'a>(
    ui: &mut egui::Ui,
    id_salt: impl Hash + std::fmt::Debug,
    readouts: impl IntoIterator<Item = (&'a str, String)>,
    value_lines: usize,
) -> egui::Response {
    let readouts: Vec<_> = readouts.into_iter().collect();
    if readouts.is_empty() {
        return ui.allocate_response(Vec2::ZERO, egui::Sense::hover());
    }

    let content_width = readout_content_width(ui);
    let frame = readout_frame(ui);
    let margin = frame.total_margin();
    let outer_width = content_width + margin.left + margin.right;
    let columns = readout_column_count(
        ui.available_width(),
        readouts.len(),
        outer_width,
        ui.spacing().item_spacing.x,
    );
    egui::Grid::new(id_salt)
        .num_columns(columns)
        .spacing(ui.spacing().item_spacing)
        .show(ui, |ui| {
            for (index, (label, value)) in readouts.into_iter().enumerate() {
                let content_height = readout_content_height(ui, label, content_width, value_lines);
                frame.show(ui, |ui| {
                    ui.set_width(content_width);
                    ui.set_height(content_height);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.add(egui::Label::new(label).wrap());
                        if value_lines == 1 {
                            ui.monospace(value);
                        } else {
                            for line in value.lines() {
                                ui.monospace(line);
                            }
                        }
                    });
                });
                if (index + 1) % columns == 0 {
                    ui.end_row();
                }
            }
        })
        .response
}

fn readout_column_count(
    available_width: f32,
    readout_count: usize,
    cell_width: f32,
    spacing: f32,
) -> usize {
    if readout_count == 0 {
        return 0;
    }

    let available_width = if available_width.is_finite() && available_width > 0.0 {
        available_width
    } else {
        cell_width
    };
    let cell_stride = (cell_width + spacing).max(1.0);
    (((available_width + spacing) / cell_stride).floor() as usize).clamp(1, readout_count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui::HeadlessContext as _;

    #[test]
    fn live_readout_labels_and_connection_state_use_normal_text_in_both_themes() {
        for visuals in [egui::Visuals::dark(), egui::Visuals::light()] {
            let context = egui::Context::default();
            let expected = visuals.text_color();
            let bg = visuals.panel_fill;
            context.set_visuals(visuals);
            let output = context.run_test_ui(Default::default(), |ui| {
                super::super::meters::show(
                    ui,
                    None,
                    std::iter::once(("Actuators", "97".into(), None, None)),
                );
                super::super::RtcPanel::default().show_content(
                    ui,
                    &crate::rtc::RtcSnapshot {
                        connected: true,
                        fresh_status: true,
                        ..Default::default()
                    },
                    PanelContent::Display,
                    &mut Vec::new(),
                );
            });
            for label in ["Actuators", "97", "Connected"] {
                let text = output
                    .shapes
                    .iter()
                    .find_map(|s| match &s.shape {
                        egui::Shape::Text(t) if t.galley.text() == label => Some(t),
                        _ => None,
                    })
                    .unwrap();
                let color = text.galley.job.sections[0].format.color;
                let color =
                    text.override_text_color
                        .unwrap_or(if color == egui::Color32::PLACEHOLDER {
                            text.fallback_color
                        } else {
                            color
                        });
                assert_eq!(color, expected, "{label}");
                let light = |c| {
                    let c = egui::Rgba::from(c);
                    0.2126 * c.r() + 0.7152 * c.g() + 0.0722 * c.b()
                };
                let (a, b) = (light(color), light(bg));
                assert!((a.max(b) + 0.05) / (a.min(b) + 0.05) >= 4.5, "{label}");
            }
        }
    }

    fn split_frame(
        context: &egui::Context,
        panel: &str,
        size: Vec2,
        events: Vec<egui::Event>,
    ) -> [egui::Rect; 2] {
        let mut areas = [egui::Rect::NOTHING; 2];
        let _ = context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                events,
                ..Default::default()
            },
            |ui| {
                ui.push_id(panel, |ui| {
                    show_display_and_settings(ui, size, |area, ui| {
                        areas[area as usize] = ui
                            .allocate_exact_size(
                                ui.available_size_before_wrap(),
                                egui::Sense::hover(),
                            )
                            .0;
                    });
                });
            },
        );
        areas
    }

    fn shelf_options(
        id: egui::Id,
        name: &'static str,
        side: ShelfSide,
        orientation: ShelfOrientation,
    ) -> ShelfOptions {
        ShelfOptions {
            id,
            content_id: None,
            shelf_content_id: None,
            name,
            side,
            orientation,
            extent_range: 160.0..=360.0,
            minimum_content_extent: 200.0,
        }
    }

    fn shelf_frame(
        context: &egui::Context,
        layout: &mut ShelfLayout,
        size: Vec2,
        options: impl Fn() -> ShelfOptions,
        events: Vec<egui::Event>,
    ) -> ([egui::Rect; 2], egui::FullOutput) {
        let mut areas = [egui::Rect::NOTHING; 2];
        let output = context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                events,
                ..Default::default()
            },
            |ui| {
                layout.show_shelf(ui, size, options(), |area, ui| {
                    areas[area as usize] = ui.available_rect_before_wrap();
                });
            },
        );
        (areas, output)
    }

    fn pointer_button(position: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn shelf_layout_instances_keep_independent_resized_and_collapsed_state() {
        let context = egui::Context::default();
        let size = egui::vec2(1100.0, 800.0);
        let left_id = egui::Id::unique("independent-left-shelf");
        let right_id = egui::Id::unique("independent-right-shelf");
        let left_options = || {
            shelf_options(
                left_id,
                "left test shelf",
                ShelfSide::Leading,
                ShelfOrientation::Vertical,
            )
        };
        let right_options = || {
            shelf_options(
                right_id,
                "right test shelf",
                ShelfSide::Trailing,
                ShelfOrientation::Vertical,
            )
        };
        let mut left = ShelfLayout::new(260.0);
        let mut right = ShelfLayout::new(310.0);

        shelf_frame(&context, &mut left, size, left_options, vec![]);
        shelf_frame(&context, &mut right, size, right_options, vec![]);
        shelf_frame(&context, &mut left, size, left_options, vec![]);
        let panel_id = context
            .viewport_id()
            .root_ui_id()
            .with(left_id.with("shelf-panel").with(false));
        let edge = egui::containers::PanelState::load(&context, panel_id)
            .expect("left shelf panel state")
            .outer_rect
            .right();
        let start = egui::pos2(edge, size.y * 0.5);
        shelf_frame(
            &context,
            &mut left,
            size,
            left_options,
            vec![
                egui::Event::PointerMoved(start),
                pointer_button(start, true),
            ],
        );
        let moved = start + egui::vec2(45.0, 0.0);
        shelf_frame(
            &context,
            &mut left,
            size,
            left_options,
            vec![egui::Event::PointerMoved(moved)],
        );
        shelf_frame(
            &context,
            &mut left,
            size,
            left_options,
            vec![pointer_button(moved, false)],
        );
        let left_width = left.preferred_width();
        assert!(left_width > 300.0, "native resize updates saved extent");
        assert_eq!(right.preferred_width(), 310.0);
        shelf_frame(&context, &mut right, size, right_options, vec![]);
        assert_eq!(right.preferred_width(), 310.0);

        let _ = shelf_frame(&context, &mut left, size, left_options, vec![]);
        let handle_id = left_id.with("left test shelf-shelf");
        let handle = context
            .read_response(handle_id)
            .expect("left shelf handle response")
            .rect
            .center();
        shelf_frame(
            &context,
            &mut left,
            size,
            left_options,
            vec![
                egui::Event::PointerMoved(handle),
                pointer_button(handle, true),
            ],
        );
        shelf_frame(
            &context,
            &mut left,
            size,
            left_options,
            vec![pointer_button(handle, false)],
        );
        assert!(!left.is_open());
        shelf_frame(&context, &mut right, size, right_options, vec![]);
        assert!(right.is_open());

        let restored_left: ShelfLayout =
            serde_yaml_ng::from_str(&serde_yaml_ng::to_string(&left).unwrap()).unwrap();
        let restored_right: ShelfLayout =
            serde_yaml_ng::from_str(&serde_yaml_ng::to_string(&right).unwrap()).unwrap();
        assert_eq!(restored_left.preferred_width(), left_width);
        assert!(!restored_left.is_open());
        assert_eq!(restored_right.preferred_width(), 310.0);
        assert!(restored_right.is_open());
    }

    #[test]
    fn shelf_options_place_each_side_on_the_requested_axis() {
        let size = egui::vec2(1100.0, 800.0);
        for (index, (side, orientation)) in [
            (ShelfSide::Leading, ShelfOrientation::Vertical),
            (ShelfSide::Trailing, ShelfOrientation::Vertical),
            (ShelfSide::Leading, ShelfOrientation::Horizontal),
            (ShelfSide::Trailing, ShelfOrientation::Horizontal),
        ]
        .into_iter()
        .enumerate()
        {
            let context = egui::Context::default();
            let mut layout = ShelfLayout::new(260.0);
            let id = egui::Id::unique(("placement-test", index));
            let (areas, _) = shelf_frame(
                &context,
                &mut layout,
                size,
                || shelf_options(id, "placement test", side, orientation),
                vec![],
            );
            let shelf = areas[ShelfArea::Shelf as usize];
            let content = areas[ShelfArea::Content as usize];
            match (side, orientation) {
                (ShelfSide::Leading, ShelfOrientation::Vertical) => {
                    assert_eq!(shelf.left(), 0.0);
                    assert!(shelf.right() < content.left());
                }
                (ShelfSide::Trailing, ShelfOrientation::Vertical) => {
                    assert_eq!(shelf.right(), size.x);
                    assert!(content.right() < shelf.left());
                }
                (ShelfSide::Leading, ShelfOrientation::Horizontal) => {
                    assert_eq!(shelf.top(), 0.0);
                    assert!(shelf.bottom() < content.top());
                }
                (ShelfSide::Trailing, ShelfOrientation::Horizontal) => {
                    assert_eq!(shelf.bottom(), size.y);
                    assert!(content.bottom() < shelf.top());
                }
            }
        }
    }

    #[test]
    fn native_shelf_resize_cursor_matches_egui_for_both_vertical_sides() {
        let size = egui::vec2(1100.0, 800.0);
        for (index, side) in [ShelfSide::Leading, ShelfSide::Trailing]
            .into_iter()
            .enumerate()
        {
            let context = egui::Context::default();
            context.global_style_mut(|style| {
                // Inspect the completed hover highlight in a single test frame.
                style.hover_highlight.delay = 0.0;
                style.animation_time = 0.0;
            });
            let mut layout = ShelfLayout::new(260.0);
            let id = egui::Id::unique(("resize-cursor-test", index));
            let options = || shelf_options(id, "cursor test", side, ShelfOrientation::Vertical);
            shelf_frame(&context, &mut layout, size, options, vec![]);
            let panel = egui::containers::PanelState::load(
                &context,
                context
                    .viewport_id()
                    .root_ui_id()
                    .with(id.with("shelf-panel").with(false)),
            )
            .expect("native shelf panel");
            let x = match side {
                ShelfSide::Leading => panel.outer_rect.right(),
                ShelfSide::Trailing => panel.outer_rect.left(),
            };
            let hover = egui::pos2(x, panel.outer_rect.center().y);
            let expected_highlight = context.global_style().visuals.widgets.hovered.fg_stroke;
            let (_, output) = shelf_frame(
                &context,
                &mut layout,
                size,
                options,
                vec![egui::Event::PointerMoved(hover)],
            );
            assert_eq!(
                output.platform_output.cursor_icon,
                egui::CursorIcon::ResizeHorizontal,
                "native panel cursor for {side:?} shelf"
            );
            assert!(
                output.shapes.iter().any(|clipped| match &clipped.shape {
                    egui::Shape::LineSegment { points, stroke } => {
                        *stroke == expected_highlight
                            && (points[0].x - hover.x).abs() < 1.0
                            && (points[1].x - hover.x).abs() < 1.0
                    }
                    _ => false,
                }),
                "native divider uses egui's hovered highlight for {side:?} shelf"
            );
        }
    }

    #[test]
    fn horizontal_shelf_native_resize_is_serialized() {
        let context = egui::Context::default();
        let size = egui::vec2(1100.0, 800.0);
        let id = egui::Id::unique("horizontal-resize-test");
        let options = || {
            shelf_options(
                id,
                "horizontal test shelf",
                ShelfSide::Leading,
                ShelfOrientation::Horizontal,
            )
        };
        let mut layout = ShelfLayout::new(260.0);
        shelf_frame(&context, &mut layout, size, options, vec![]);
        shelf_frame(&context, &mut layout, size, options, vec![]);
        let panel = egui::containers::PanelState::load(
            &context,
            context
                .viewport_id()
                .root_ui_id()
                .with(id.with("shelf-panel").with(true)),
        )
        .expect("native horizontal shelf panel");
        let start = egui::pos2(panel.outer_rect.center().x, panel.outer_rect.bottom());
        shelf_frame(
            &context,
            &mut layout,
            size,
            options,
            vec![
                egui::Event::PointerMoved(start),
                pointer_button(start, true),
            ],
        );
        let moved = start + egui::vec2(0.0, 35.0);
        shelf_frame(
            &context,
            &mut layout,
            size,
            options,
            vec![egui::Event::PointerMoved(moved)],
        );
        shelf_frame(
            &context,
            &mut layout,
            size,
            options,
            vec![pointer_button(moved, false)],
        );
        let encoded = serde_yaml_ng::to_string(&layout).unwrap();
        let restored: ShelfLayout = serde_yaml_ng::from_str(&encoded).unwrap();
        assert_eq!(restored, layout);
        assert!(
            serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&encoded)
                .unwrap()
                .get("preferred_height")
                .and_then(serde_yaml_ng::Value::as_f64)
                .is_some_and(|height| height > 320.0),
            "horizontal native resize persists the height"
        );
    }

    #[test]
    fn panel_header_height_is_stable_across_statuses_at_narrow_widths() {
        const AUTHORITY: &str = "Direct engineering access · not RTC control";
        for width in [80.0, 140.0, 240.0, 500.0] {
            for font_scale in [1.0, 1.4] {
                for authority in [false, true] {
                    let context = egui::Context::default();
                    context.global_style_mut(|style| {
                        for font in style.text_styles.values_mut() {
                            font.size *= font_scale;
                        }
                    });
                    let mut baseline = None;
                    for status in [
                        "Live",
                        AWAITING_DATA,
                        DATA_INCOMPATIBLE,
                        "PipeWire disconnected",
                    ] {
                        let mut height = 0.0;
                        let output = context.run_test_ui(
                            egui::RawInput {
                                screen_rect: Some(egui::Rect::from_min_size(
                                    egui::Pos2::ZERO,
                                    egui::vec2(width, 600.0),
                                )),
                                ..Default::default()
                            },
                            |ui| {
                                height = show_panel_header(ui, status, |ui| {
                                    if authority {
                                        ui.weak(AUTHORITY).on_hover_text(AUTHORITY);
                                    }
                                })
                                .rect
                                .height();
                            },
                        );
                        if let Some(baseline) = baseline {
                            assert_eq!(
                                height, baseline,
                                "status changes header height at width {width}, scale {font_scale}, authority {authority}: {status}"
                            );
                        } else {
                            baseline = Some(height);
                        }
                        for text in output.shapes.iter().filter_map(|shape| match &shape.shape {
                            egui::Shape::Text(text)
                                if text.galley.text() == status
                                    || (authority && text.galley.text() == AUTHORITY) =>
                            {
                                Some(text)
                            }
                            _ => None,
                        }) {
                            assert_eq!(text.galley.rows.len(), 1, "header text wraps");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn immutable_values_remain_one_row_and_show_the_complete_value_on_hover() {
        let value = "org.pipewireao.owner/a-long-scientific-product-name-with-a-calibration-and-observation-schema-identifier/1";
        for font_scale in [1.0, 1.4] {
            let context = egui::Context::default();
            context.global_style_mut(|style| {
                style.animation_time = 0.0;
                style.interaction.tooltip_delay = 0.0;
                for font in style.text_styles.values_mut() {
                    font.size *= font_scale;
                }
            });
            for width in [240.0, 320.0, 480.0, 700.0, 320.0, 240.0] {
                let frame = |position: Option<egui::Pos2>| {
                    let mut value_rect = egui::Rect::NOTHING;
                    let output = context.run_test_ui(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width, 400.0),
                            )),
                            events: position
                                .map(egui::Event::PointerMoved)
                                .into_iter()
                                .collect(),
                            ..Default::default()
                        },
                        |ui| {
                            show_settings_grid(ui, "immutable-value", |ui| {
                                ui.label("Schema");
                                value_rect = settings_value(ui, value).rect;
                                ui.end_row();
                            });
                        },
                    );
                    (output, value_rect)
                };
                frame(None);
                let (output, rect) = frame(None);
                let text = output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == value => Some(text),
                        _ => None,
                    })
                    .expect("immutable value");
                assert!(text.galley.elided);
                assert_eq!(text.galley.rows.len(), 1);
                assert!(
                    (text.pos.x - rect.left()).abs() < 1.0,
                    "value is not left aligned: {text:?}"
                );
                assert!(rect.right() <= width);
                assert!(
                    width - rect.right() < 16.0,
                    "unused Settings width: {rect:?}"
                );
                if width == 700.0 {
                    assert!(
                        rect.width() > 400.0,
                        "value column did not expand: {rect:?}"
                    );
                }
                let mut output = output;
                for _ in 0..3 {
                    output = frame(Some(rect.center())).0;
                }
                assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
                    egui::Shape::Text(text) if text.galley.text() == value && !text.galley.elided
                )), "full value tooltip missing at width {width}, scale {font_scale}");
            }
        }
    }

    #[test]
    fn short_immutable_values_start_at_the_value_column_left_edge() {
        let context = egui::Context::default();
        for width in [320.0, 700.0, 320.0] {
            for _ in 0..2 {
                let mut value_rect = egui::Rect::NOTHING;
                let output = context.run_test_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 300.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        show_settings_grid(ui, "short-value", |ui| {
                            ui.label("Dimensions");
                            value_rect = settings_value(ui, "277").rect;
                            ui.end_row();
                        });
                    },
                );
                let text = output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == "277" => Some(text),
                        _ => None,
                    })
                    .unwrap();
                assert!(
                    (text.pos.x - value_rect.left()).abs() < 1.0,
                    "centered value at width {width}: {text:?}, {value_rect:?}"
                );
            }
        }
    }

    #[test]
    fn immutable_value_context_menu_copies_the_complete_text() {
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        let value = "org.pipewireao.owner/a-long-scientific-product-name/1";
        let frame = |events| {
            let mut value_rect = egui::Rect::NOTHING;
            let output = context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(320.0, 400.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    show_settings_grid(ui, "copy-value", |ui| {
                        ui.label("Schema");
                        value_rect = settings_value(ui, value).rect;
                        ui.end_row();
                    });
                },
            );
            (output, value_rect)
        };
        frame(vec![]);
        let (_, rect) = frame(vec![]);
        frame(vec![egui::Event::PointerMoved(rect.center())]);
        frame(
            [true, false]
                .map(|pressed| egui::Event::PointerButton {
                    pos: rect.center(),
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                })
                .to_vec(),
        );
        let (output, _) = frame(vec![]);
        let copy = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "Copy value" => {
                    Some(text.pos + text.galley.rect.center().to_vec2())
                }
                _ => None,
            })
            .expect("Copy value action");
        frame(vec![
            egui::Event::PointerMoved(copy),
            pointer_button(copy, true),
        ]);
        let (output, _) = frame(vec![pointer_button(copy, false)]);
        assert!(output.platform_output.commands.iter().any(|command| {
            matches!(command, egui::OutputCommand::CopyText(text) if text == value)
        }));
    }

    #[test]
    fn disabled_boolean_rows_preserve_the_value_column_alignment() {
        let context = egui::Context::default();
        let mut values = [false, true, false];
        let mut rows = [egui::Rect::NOTHING; 3];
        for _ in 0..2 {
            let _ = context.run_test_ui(egui::RawInput::default(), |ui| {
                show_settings_grid(ui, "disabled-alignment", |ui| {
                    for (index, label) in
                        ["Regions", "Statistics", "Vectors"].into_iter().enumerate()
                    {
                        rows[index] =
                            settings_checkbox_enabled(ui, index != 1, &mut values[index], label)
                                .rect;
                    }
                });
            });
        }
        assert_eq!(values, [false, true, false]);
        assert!((rows[0].right() - rows[1].right()).abs() < 1.0);
        assert!((rows[1].right() - rows[2].right()).abs() < 1.0);
        assert!(
            rows.windows(2)
                .all(|rows| rows[0].bottom() <= rows[1].top())
        );
    }

    #[test]
    fn settings_checkbox_toggles_from_either_column_and_respects_disabled_state() {
        let context = egui::Context::default();
        let mut value = false;
        let mut frame = |enabled: bool, position: Option<egui::Pos2>| {
            let mut events = Vec::new();
            if let Some(position) = position {
                events.push(egui::Event::PointerMoved(position));
                events.extend([true, false].map(|pressed| pointer_button(position, pressed)));
            }
            let mut response = None;
            let _ = context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(320.0, 200.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.add_enabled_ui(enabled, |ui| {
                        show_settings_grid(ui, "checkbox-grid", |ui| {
                            response = Some(settings_checkbox(ui, &mut value, "Show region"));
                        });
                    });
                },
            );
            (value, response.unwrap())
        };
        frame(true, None);
        let (_, row) = frame(true, None);
        let label = egui::pos2(row.rect.left() + 8.0, row.rect.center().y);
        let checkbox = egui::pos2(row.rect.right() - 8.0, row.rect.center().y);
        for (position, expected) in [(label, true), (checkbox, false)] {
            frame(true, None);
            let (value, response) = frame(true, Some(position));
            assert_eq!(value, expected);
            assert!(response.changed());
        }
        for position in [label, checkbox] {
            frame(false, None);
            let (value, response) = frame(false, Some(position));
            assert!(!value && !response.changed());
        }
    }

    #[test]
    fn workspace_width_survives_large_drag_release_stacking_and_round_trip() {
        let context = egui::Context::default();
        let mut layout = SettingsLayout::default();
        let mut frame = |size: Vec2, events: Vec<egui::Event>| {
            let mut areas = [egui::Rect::NOTHING; 2];
            let _ = context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    events,
                    ..Default::default()
                },
                |ui| {
                    layout.show(ui, size, |area, ui| {
                        areas[area as usize] = ui
                            .allocate_exact_size(
                                ui.available_size_before_wrap(),
                                egui::Sense::hover(),
                            )
                            .0;
                    });
                },
            );
            areas
        };
        let size = egui::vec2(1900.0, 800.0);
        let before = frame(size, vec![]);
        let divider = egui::pos2(
            before[1].left(),
            before[0].top() + before[0].height() * 0.25,
        );
        frame(
            size,
            vec![
                egui::Event::PointerMoved(divider),
                pointer_button(divider, true),
            ],
        );
        let moved = divider - egui::vec2(1200.0, 0.0);
        let dragged = frame(size, vec![egui::Event::PointerMoved(moved)]);
        assert_eq!(dragged[1].width(), MAXIMUM_SETTINGS_WIDTH);
        frame(size, vec![pointer_button(moved, false)]);
        assert_eq!(frame(size, vec![]), dragged, "released width snapped back");
        frame(egui::vec2(300.0, 350.0), vec![]);
        assert_eq!(
            frame(size, vec![]),
            dragged,
            "stacking discarded preferred width"
        );
        let serialized = serde_yaml_ng::to_string(&layout).unwrap();
        let restored: SettingsLayout = serde_yaml_ng::from_str(&serialized).unwrap();
        assert_eq!(restored, layout);
        assert_eq!(restored.preferred_width(), MAXIMUM_SETTINGS_WIDTH);
    }

    #[test]
    fn settings_handle_collapses_and_restores_without_losing_width() {
        for size in [egui::vec2(1100.0, 600.0), egui::vec2(500.0, 600.0)] {
            let context = egui::Context::default();
            let mut layout = SettingsLayout {
                preferred_width: 475.0,
                ..Default::default()
            };
            let mut frame = |events| {
                let mut areas = [egui::Rect::NOTHING; 2];
                let mut handle = None;
                let _ = context.run_test_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        let id = ui.scope_id().with("panel-areas").with("settings-shelf");
                        layout.show(ui, size, |area, ui| {
                            areas[area as usize] = ui.available_rect_before_wrap();
                        });
                        handle = ui
                            .ctx()
                            .read_response(id)
                            .map(|response| response.rect.center());
                    },
                );
                (areas, handle.expect("settings handle"))
            };
            let (before, hide) = frame(vec![]);
            if size.x >= SIDE_BY_SIDE_MINIMUM_WIDTH {
                assert_eq!(
                    hide.y,
                    before[0].center().y,
                    "expanded vertical handle centered"
                );
            } else {
                assert_eq!(
                    hide.x,
                    before[0].center().x,
                    "expanded horizontal handle centered"
                );
            }
            frame(vec![
                egui::Event::PointerMoved(hide),
                pointer_button(hide, true),
            ]);
            frame(vec![pointer_button(hide, false)]);
            let (hidden, show) = frame(vec![]);
            assert_eq!(hidden[1], egui::Rect::NOTHING);
            if size.x >= SIDE_BY_SIDE_MINIMUM_WIDTH {
                assert!(show.x >= hidden[0].right(), "shelf stays at the right edge");
                assert_eq!(hidden[0].height(), before[0].height());
                assert_eq!(
                    show.y,
                    hidden[0].center().y,
                    "collapsed vertical handle centered"
                );
            } else {
                assert!(
                    show.y >= hidden[0].bottom(),
                    "stacked shelf stays below the display"
                );
                assert_eq!(hidden[0].width(), before[0].width());
                assert_eq!(
                    show.x,
                    hidden[0].center().x,
                    "collapsed horizontal handle centered"
                );
            }
            assert!(
                hidden[0].width() > before[0].width() + 400.0
                    || hidden[0].height() > before[0].height() + 100.0
            );
            frame(vec![
                egui::Event::PointerMoved(show),
                pointer_button(show, true),
            ]);
            frame(vec![pointer_button(show, false)]);
            assert_eq!(frame(vec![]).0, before);
            assert!(!layout.collapsed);
            assert_eq!(layout.preferred_width(), 475.0);
        }
    }

    #[test]
    fn shelf_and_areas_stay_bounded_when_collapsed_or_expanded() {
        for collapsed in [false, true] {
            for size in [
                egui::vec2(1.0, 1.0),
                egui::vec2(300.0, 20.0),
                egui::vec2(1100.0, 20.0),
                egui::vec2(500.0, 600.0),
                egui::vec2(1100.0, 600.0),
            ] {
                let context = egui::Context::default();
                let mut layout = SettingsLayout {
                    collapsed,
                    ..Default::default()
                };
                let _ = context.run_test_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                        ..Default::default()
                    },
                    |ui| {
                        let available = ui.available_size_before_wrap();
                        let bounds = egui::Rect::from_min_size(
                            ui.available_rect_before_wrap().min,
                            egui::vec2(
                                finite_panel_extent(available.x, size.x),
                                finite_panel_extent(available.y, size.y),
                            ),
                        );
                        let id = ui.scope_id().with("panel-areas").with("settings-shelf");
                        layout.show(ui, size, |_, ui| {
                            let area = ui.available_rect_before_wrap();
                            assert!(area.is_finite() && !area.is_negative());
                            assert!(bounds.contains_rect(area));
                        });
                        let handle = ui.ctx().read_response(id).expect("shelf handle").rect;
                        assert!(bounds.contains_rect(handle));
                    },
                );
                assert_eq!(layout.collapsed, collapsed);
            }
        }
    }

    #[test]
    fn divider_clicks_do_not_collapse_the_shelf() {
        let context = egui::Context::default();
        let size = egui::vec2(1100.0, 600.0);
        let before = split_frame(&context, "clicks", size, vec![]);
        let divider = egui::pos2(
            before[1].left(),
            before[0].top() + before[0].height() * 0.25,
        );
        for _ in 0..2 {
            split_frame(
                &context,
                "clicks",
                size,
                vec![
                    egui::Event::PointerMoved(divider),
                    pointer_button(divider, true),
                ],
            );
            split_frame(
                &context,
                "clicks",
                size,
                vec![pointer_button(divider, false)],
            );
        }
        assert_eq!(split_frame(&context, "clicks", size, vec![]), before);
    }

    #[test]
    fn persisted_width_is_finite_and_bounded() {
        for (width, expected) in [
            (f32::NAN, 320.0),
            (f32::INFINITY, 320.0),
            (-1.0, MINIMUM_SETTINGS_WIDTH),
            (f32::MAX, MAXIMUM_SETTINGS_WIDTH),
        ] {
            let mut layout = SettingsLayout {
                preferred_width: width,
                ..Default::default()
            };
            layout.normalize();
            assert_eq!(layout.preferred_width(), expected);
        }
    }

    #[test]
    fn shelf_toggle_and_resize_regions_do_not_overlap() {
        let context = egui::Context::default();
        let size = egui::vec2(1100.0, 600.0);
        let mut layout = SettingsLayout::default();
        let _ = context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            },
            |ui| {
                let areas_id = ui.scope_id().with("panel-areas");
                layout.show(ui, size, |_, _| {});
                let handle = ui
                    .ctx()
                    .read_response(areas_id.with("settings-shelf"))
                    .unwrap()
                    .rect;
                let panel = egui::containers::PanelState::load(
                    ui.ctx(),
                    ui.scope_id().with(areas_id.with("shelf-panel").with(false)),
                )
                .expect("native shelf panel");
                let grab = ui.style().interaction.resize_grab_radius_side;
                assert!(handle.right() <= panel.outer_rect.left() - grab);
                assert_eq!(handle.center().y, panel.outer_rect.center().y);
            },
        );
    }

    #[test]
    fn shelf_is_visible_without_hover_in_both_themes() {
        for visuals in [egui::Visuals::dark(), egui::Visuals::light()] {
            let context = egui::Context::default();
            context.set_visuals(visuals);
            let output = context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1100.0, 600.0),
                    )),
                    ..Default::default()
                },
                |ui| show_display_and_settings(ui, egui::vec2(1100.0, 600.0), |_, _| {}),
            );
            assert!(output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::LineSegment { stroke, .. }
                    if stroke.width >= 1.5 && stroke.color != context.global_style().visuals.panel_fill
                    && stroke.color.a() > 0)
            }));
            assert!(
                output.shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Path(path)
                    if path.points.len() == 3 && path.stroke.width == 2.0)
                }),
                "shelf chevron is visible"
            );
            assert!(
                !output
                    .shapes
                    .iter()
                    .any(|shape| matches!(shape.shape, egui::Shape::Circle(_))),
                "obsolete three-dot divider remains"
            );
        }
    }

    #[test]
    fn divider_drag_resizes_settings_and_preserves_panel_local_width() {
        for height_fraction in [0.25, 0.75] {
            let context = egui::Context::default();
            let size = egui::vec2(1100.0, 600.0);
            let before = split_frame(&context, "shape-control", size, vec![]);
            let divider = egui::pos2(
                before[1].left(),
                before[0].top() + before[0].height() * height_fraction,
            );
            split_frame(
                &context,
                "shape-control",
                size,
                vec![
                    egui::Event::PointerMoved(divider),
                    pointer_button(divider, true),
                ],
            );
            let moved = divider - egui::vec2(150.0, 0.0);
            let dragged = split_frame(
                &context,
                "shape-control",
                size,
                vec![egui::Event::PointerMoved(moved)],
            );
            assert!(dragged[1].width() > before[1].width() + 100.0);
            assert!(dragged[0].width() < before[0].width() - 100.0);
            split_frame(
                &context,
                "shape-control",
                size,
                vec![pointer_button(moved, false)],
            );
            let settled = split_frame(&context, "shape-control", size, vec![]);
            assert_eq!(
                settled, dragged,
                "width changed after releasing the divider"
            );
            let independent = split_frame(&context, "another-panel", size, vec![]);
            assert_eq!(
                independent, before,
                "another panel inherited the dragged width"
            );
            split_frame(&context, "shape-control", egui::vec2(320.0, 300.0), vec![]);
            assert_eq!(
                split_frame(&context, "shape-control", size, vec![]),
                settled,
                "stacked layout erased the preferred width"
            );
        }
    }

    #[test]
    fn divider_press_does_not_jump_and_drag_is_bounded_by_both_areas() {
        let context = egui::Context::default();
        let size = egui::vec2(1100.0, 600.0);
        let before = split_frame(&context, "bounded", size, vec![]);
        let divider = egui::pos2(
            before[1].left(),
            before[0].top() + before[0].height() * 0.25,
        );
        split_frame(
            &context,
            "bounded",
            size,
            vec![egui::Event::PointerMoved(before[0].center())],
        );
        let pressed = split_frame(
            &context,
            "bounded",
            size,
            vec![
                egui::Event::PointerMoved(divider),
                pointer_button(divider, true),
            ],
        );
        assert_eq!(
            pressed, before,
            "pointer motion before pressing changed the width"
        );
        let outside_left = divider - egui::vec2(3000.0, 0.0);
        let widest = split_frame(
            &context,
            "bounded",
            size,
            vec![egui::Event::PointerMoved(outside_left)],
        );
        assert_eq!(widest[0].width(), MINIMUM_DISPLAY_WIDTH);
        assert_eq!(widest[1].right(), before[1].right());
        let minimum = split_frame(
            &context,
            "bounded",
            size,
            vec![egui::Event::PointerMoved(egui::pos2(
                before[1].right(),
                divider.y,
            ))],
        );
        assert_eq!(minimum[1].width(), MINIMUM_SETTINGS_WIDTH);
        let outside_right = divider + egui::vec2(3000.0, 0.0);
        let narrowest = split_frame(
            &context,
            "bounded",
            size,
            vec![egui::Event::PointerMoved(outside_right)],
        );
        // Stock egui uses absolute pointer distance past the fixed outer edge.
        // An out-of-window overshoot can therefore grow the panel again, while
        // the declared shelf and display bounds remain enforced.
        assert!(narrowest[1].width() >= MINIMUM_SETTINGS_WIDTH);
        assert!(narrowest[1].width() <= widest[1].width());
        assert!(narrowest[0].width() >= MINIMUM_DISPLAY_WIDTH);
        split_frame(
            &context,
            "bounded",
            size,
            vec![pointer_button(outside_right, false)],
        );
    }

    #[test]
    fn layout_visits_both_areas() {
        for size in [
            egui::vec2(900.0, 600.0),
            egui::vec2(320.0, 240.0),
            egui::vec2(1.0, 1.0),
        ] {
            let context = egui::Context::default();
            let mut areas = Vec::new();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            };

            let _ = context.run_test_ui(input, |ui| {
                show_display_and_settings(ui, egui::vec2(640.0, 480.0), |area, area_ui| {
                    areas.push((area, area_ui.available_size_before_wrap()));
                });
            });

            assert!(areas.iter().all(|(_, size)| {
                size.x.is_finite() && size.y.is_finite() && size.x >= 0.0 && size.y >= 0.0
            }));
            assert_eq!(
                areas.iter().map(|(area, _)| *area).collect::<Vec<_>>(),
                [PanelArea::Settings, PanelArea::Display]
            );
        }
    }

    #[test]
    fn settings_remain_beside_or_below_the_canvas() {
        for size in [egui::vec2(900.0, 600.0), egui::vec2(320.0, 300.0)] {
            let context = egui::Context::default();
            let mut origin = None;
            let mut canvas = None;
            let mut category = None;
            let output = context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                },
                |ui| {
                    origin = Some(ui.available_rect_before_wrap().min);
                    show_display_and_settings(ui, size, |area, ui| match area {
                        PanelArea::Display => {
                            canvas = Some(
                                ui.allocate_exact_size(
                                    egui::vec2(ui.available_width(), 80.0),
                                    egui::Sense::hover(),
                                )
                                .0,
                            );
                        }
                        PanelArea::Settings => {
                            category = Some(
                                egui::CollapsingHeader::new("Display")
                                    .show(ui, |ui| {
                                        ui.label("Colour scale");
                                    })
                                    .header_response
                                    .rect,
                            );
                        }
                    });
                },
            );

            let canvas = canvas.expect("display canvas is rendered");
            let category = category.expect("settings category is rendered");
            assert_eq!(canvas.min, origin.unwrap(), "canvas starts the layout");
            assert!(category.top() >= canvas.top());
            if size.x < SIDE_BY_SIDE_MINIMUM_WIDTH {
                assert!(category.top() >= canvas.bottom(), "settings follow display");
            } else {
                assert!(category.left() >= canvas.right(), "settings are adjacent");
            }
            assert!(!output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "Settings")
            }));
        }
    }

    #[test]
    fn responsive_layout_preserves_area_identity_and_expansion() {
        let context = egui::Context::default();
        let mut ids = [None, None];
        for size in [
            egui::vec2(900.0, 600.0),
            egui::vec2(320.0, 300.0),
            egui::vec2(900.0, 600.0),
        ] {
            let _ = context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                },
                |ui| {
                    show_display_and_settings(ui, size, |area, ui| {
                        let previous = ids[area as usize];
                        if let Some(id) = previous {
                            assert_eq!(ui.scope_id(), id, "{area:?} identity changed with layout");
                        }
                        let state =
                            egui::collapsing_header::CollapsingState::load_with_default_open(
                                &context,
                                ui.scope_id().with("category-probe"),
                                previous.is_none(),
                            );
                        assert!(state.is_open(), "{area:?} expansion lost with layout");
                        state.store(&context);
                        ids[area as usize] = Some(ui.scope_id());
                    });
                },
            );
        }
        assert_ne!(ids[0], ids[1]);
    }

    #[test]
    fn readouts_survive_narrow_and_changing_values() {
        let context = egui::Context::default();
        for (size, value) in [
            (egui::vec2(600.0, 100.0), "1"),
            (egui::vec2(120.0, 200.0), "123456.7890"),
        ] {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            };
            let output = context.run_test_ui(input, |ui| {
                show_readouts(
                    ui,
                    "changing-readouts",
                    [("Value", value.to_owned()), ("Valid", "63".to_owned())],
                );
            });

            assert!(output.platform_output.num_completed_passes > 0);
        }
    }

    #[test]
    fn pupil_readout_cards_fit_and_stack_at_narrow_width() {
        fn text_rect(output: &egui::FullOutput, text: &str) -> egui::Rect {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(shape) if shape.galley.text() == text => {
                        Some(shape.galley.rect.translate(shape.pos.to_vec2()))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing readout text {text}"))
        }

        for width in [562.0, 320.0] {
            let context = egui::Context::default();
            let mut content_right = 0.0;
            let output = context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 240.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    show_readouts(
                        ui,
                        "pupil-flux",
                        [
                            ("Pupil 1 flux", "604.042".into()),
                            ("Pupil 2 flux", "586.476".into()),
                            ("Pupil 3 flux", "625.767".into()),
                            ("Pupil 4 flux", "597.501".into()),
                        ],
                    );
                    content_right = ui.min_rect().right();
                },
            );
            assert!(
                content_right <= width,
                "readout grid extends beyond width {width}: {content_right}"
            );
            for (label, value) in [
                ("Pupil 1 flux", "604.042"),
                ("Pupil 2 flux", "586.476"),
                ("Pupil 3 flux", "625.767"),
                ("Pupil 4 flux", "597.501"),
            ] {
                let label = text_rect(&output, label);
                let value = text_rect(&output, value);
                assert!(
                    value.top() >= label.bottom(),
                    "readout value must be below its label at width {width}: {label:?} {value:?}"
                );
                assert!(value.right() <= width, "readout value is clipped");
            }
        }
    }

    #[test]
    fn readout_height_matches_wrapped_label_rows() {
        let labels = [
            "Finite samples",
            "Minimum",
            "Maximum",
            "Mean",
            "Population standard deviation",
            "Sum",
            "RMS",
        ];
        for width in [118.0, 240.0, 320.0, 650.0] {
            for font_scale in [1.0, 1.4] {
                for count in [0, 1, 5, 7] {
                    let context = egui::Context::default();
                    context.global_style_mut(|style| {
                        for font in style.text_styles.values_mut() {
                            font.size *= font_scale;
                        }
                    });
                    let mut expected = 0.0;
                    let mut actual = 0.0;
                    let _ = context.run_test_ui(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width, 900.0),
                            )),
                            ..Default::default()
                        },
                        |ui| {
                            expected =
                                readout_block_height(ui, width, labels[..count].iter().copied());
                            actual = show_readouts(
                                ui,
                                "measured-readouts",
                                labels[..count].iter().map(|label| (*label, "—".into())),
                            )
                            .rect
                            .height();
                        },
                    );
                    assert!(
                        (expected - actual).abs() <= 0.0625,
                        "height mismatch at width {width}, font scale {font_scale}, count {count}: expected {expected}, actual {actual}"
                    );
                }
            }
        }
    }

    #[test]
    fn readout_columns_are_stable_at_wrap_boundaries() {
        assert_eq!(readout_column_count(500.0, 4, 116.0, 8.0), 4);
        assert_eq!(readout_column_count(247.0, 4, 116.0, 8.0), 2);
        assert_eq!(readout_column_count(115.0, 4, 116.0, 8.0), 1);
        assert_eq!(readout_column_count(f32::NAN, 4, 116.0, 8.0), 1);
        assert_eq!(readout_column_count(500.0, 0, 116.0, 8.0), 0);
    }
}
