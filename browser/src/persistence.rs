//! Browser-origin storage for the existing presentation-only workspace schema.
//!
//! eframe's WebRunner supplies Storage and calls App::save independently of
//! its persistence feature. Using Storage directly avoids serializing all egui
//! memory, including unrelated text-editor state. No connection or mutation state
//! is saved.

use eframe::{Storage, egui};
use pipewireao_gui::{appearance::Fonts, view_panel::ShelfLayout};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use super::{
    PipeWireAoApp,
    workspace::{self, WorkspaceState},
};

const GRAPH_ONLY_STORAGE_KEY: &str = "pipewireao-gui-workspace-graph-only";
const APPEARANCE_STORAGE_KEY: &str = "pipewireao-gui-appearance";
const NAVIGATION_LAYOUT_STORAGE_KEY: &str = "pipewireao-gui-navigation-layout";
// Keep individual records bounded before parsing or writing browser storage.
const MAX_STORED_BYTES: usize = 4 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Appearance {
    theme: egui::ThemePreference,
    zoom_factor: f32,
    #[serde(default)]
    fonts: Fonts,
}

/// Keep startup restoration until asynchronous operator-view admission finishes.
pub(super) struct PendingWorkspace {
    workspace: Option<WorkspaceState>,
    graph_only: Option<WorkspaceState>,
    navigation_layout: Option<ShelfLayout>,
    arranged: Option<workspace::arrange::SavedLayouts>,
}

/// Restore appearance immediately; workspace preferences await configured views.
/// The supplied browser Storage is already isolated by the page's origin.
pub(super) fn read(storage: Option<&dyn Storage>, context: &egui::Context) -> PendingWorkspace {
    if let Some(appearance) = read_value::<Appearance>(storage, APPEARANCE_STORAGE_KEY) {
        context.set_theme(appearance.theme);
        appearance.fonts.apply(context);
        // These are egui's own global zoom shortcut bounds (gui_zoom.rs).
        if appearance.zoom_factor.is_finite() && (0.2..=5.0).contains(&appearance.zoom_factor) {
            context.set_zoom_factor(appearance.zoom_factor);
        }
    }
    PendingWorkspace {
        workspace: read_value::<WorkspaceState>(storage, workspace::WORKSPACE_STORAGE_KEY)
            .filter(WorkspaceState::is_supported),
        graph_only: read_value::<WorkspaceState>(storage, GRAPH_ONLY_STORAGE_KEY)
            .filter(WorkspaceState::is_supported),
        navigation_layout: read_value(storage, NAVIGATION_LAYOUT_STORAGE_KEY),
        arranged: storage
            .and_then(|storage| storage.get_string(workspace::arrange::STORAGE_KEY))
            .and_then(|serialized| workspace::arrange::SavedLayouts::decode(&serialized).ok()),
    }
}

/// Apply after configuration completes, including a successful graph-only result.
/// Return the pending value unchanged if asynchronous configuration is not ready.
pub(super) fn apply(
    app: &mut PipeWireAoApp,
    mut pending: PendingWorkspace,
) -> Option<PendingWorkspace> {
    if !app.configuration_ready || app.tiles_workspace.is_none() {
        return Some(pending);
    }
    if let Some(saved) = pending.arranged.take() {
        app.arrange_ui.saved = saved;
    }
    if let Some(layout) = pending.navigation_layout.take() {
        // The shared shelf renderer validates dimensions against its navigation
        // bounds; Settings normalization uses a different width range.
        app.workspace_layout = layout;
    }
    let workspace = if app.view_document.is_some() {
        pending.workspace.take()
    } else {
        pending.graph_only.take()
    };
    let remaining =
        (pending.workspace.is_some() || pending.graph_only.is_some()).then_some(pending);
    let Some(workspace) = workspace else {
        return remaining;
    };
    app.graph_panel.restore_profiles(&workspace.profiles);
    app.workspace_notice = workspace.layout_notice();
    let (period, tooltips, settings) =
        workspace::restore_workspace(&mut app.views, &mut app.fits_inspection, Some(&workspace));
    app.display_period = period;
    app.show_source_control_tooltips = tooltips;
    app.settings_layout = settings;
    if let Some(saved) = workspace.tiles {
        let tiles = app
            .tiles_workspace
            .as_mut()
            .expect("admitted workspace tiles");
        workspace::restore_tiles(tiles, saved, &app.views, &workspace.view_kinds);
        if let Some(target) = tiles.selected_target() {
            app.navigation.select(target);
        }
    }
    remaining
}

/// Capture only existing workspace presentations, shelves and explicit appearance.
/// Authentication, native identities, session selection and pending work are absent.
pub(super) fn save(
    app: &mut PipeWireAoApp,
    context: &egui::Context,
    storage: &mut dyn Storage,
) -> Result<(), String> {
    write_value(
        storage,
        APPEARANCE_STORAGE_KEY,
        &Appearance {
            theme: context.options(|options| options.theme_preference),
            zoom_factor: context.zoom_factor(),
            fonts: Fonts::current(context),
        },
    )?;
    // Startup must preserve stored preferences. After admission, presentation
    // edits remain saveable while disconnected or awaiting another configuration.
    if !app.workspace_initialized {
        return Ok(());
    }
    write_value(
        storage,
        NAVIGATION_LAYOUT_STORAGE_KEY,
        &app.workspace_layout,
    )?;
    let Some(tiles) = app.tiles_workspace.as_ref() else {
        return Ok(());
    };
    let mut workspace = WorkspaceState::capture(
        &app.views,
        tiles,
        app.display_period,
        app.show_source_control_tooltips,
        &app.settings_layout,
    );
    workspace.profiles = app.graph_panel.profile_preferences();
    workspace.fits_presentation = Some(app.fits_inspection.presentation());
    let key = if app.view_document.is_some() {
        workspace::WORKSPACE_STORAGE_KEY
    } else {
        GRAPH_ONLY_STORAGE_KEY
    };
    let layout_key = workspace::arrange::STORAGE_KEY;
    let existing = storage.get_string(layout_key);
    if let Some(merged) = app.arrange_ui.prepare_save(existing.as_deref())? {
        write_value(storage, layout_key, &merged)?;
        app.arrange_ui.storage_succeeded(merged);
    }
    write_value(storage, key, &workspace)
}

fn read_value<T: DeserializeOwned>(storage: Option<&dyn Storage>, key: &str) -> Option<T> {
    let serialized = storage?.get_string(key)?;
    if serialized.len() > MAX_STORED_BYTES {
        return None;
    }
    serde_json::from_str(&serialized).ok()
}

fn write_value<T: Serialize>(
    storage: &mut dyn Storage,
    key: &str,
    value: &T,
) -> Result<(), String> {
    let serialized = serde_json::to_string(value)
        .map_err(|error| format!("Cannot save workspace preferences: {error}"))?;
    if serialized.len() > MAX_STORED_BYTES {
        return Err("Workspace preferences exceed the 4 MiB browser storage limit".into());
    }
    storage.set_string(key, serialized.clone());
    // Storage's writer has no Result; verify localStorage accepted the record
    // so browser quota/privacy failures do not look like successful saves.
    if storage.get_string(key).as_deref() != Some(serialized.as_str()) {
        return Err("Browser storage did not retain workspace preferences".into());
    }
    Ok(())
}
