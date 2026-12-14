//! Host-owned panel update phases, independent of widget painting.

use std::collections::HashSet;

use crate::{
    client::ClientIntent,
    rtc::RtcSnapshot,
    view_panel::{DeformableMirrorValues, PanelContent, RtcPanelAction, ViewPanel},
};

use super::{
    PanelTab,
    panel_routing::{PanelRoute, ViewRole},
};

pub struct PanelUpdate<'a> {
    pub rtc: &'a RtcSnapshot,
    pub session_matches: bool,
    pub now: f64,
    pub preview: bool,
}

struct Presentation {
    view_id: String,
    role: ViewRole,
    content: PanelContent,
    intent_end: usize,
    action_end: usize,
}

/// One region's presentation order and positions in its ordinary action vectors.
/// Consuming completion prevents an accidental second admission of the same batch.
#[derive(Default)]
pub struct PanelFrame {
    displayed: HashSet<PanelTab>,
    presentations: Vec<Presentation>,
}

impl PanelFrame {
    pub fn record(
        &mut self,
        tab: &PanelTab,
        content: PanelContent,
        intents: &[ClientIntent],
        actions: &[RtcPanelAction],
    ) {
        if content != PanelContent::Settings {
            self.displayed.insert(tab.clone());
        }
        if let PanelRoute::View(id, role) = tab.route() {
            self.presentations.push(Presentation {
                view_id: id.to_owned(),
                role,
                content,
                intent_end: intents.len(),
                action_end: actions.len(),
            });
        }
    }

    pub(super) fn displayed_tabs(&self) -> HashSet<PanelTab> {
        self.displayed.clone()
    }

    /// Insert automatic work at its original position among deliberate widget actions.
    /// The host still applies hide/cancel/admission and dispatches the resulting vectors.
    pub fn complete(
        self,
        views: &mut [ViewPanel],
        update: PanelUpdate<'_>,
        intents: &mut Vec<ClientIntent>,
        actions: &mut Vec<RtcPanelAction>,
    ) -> bool {
        let mut ordinary_intents = std::mem::take(intents).into_iter();
        let mut ordinary_actions = std::mem::take(actions).into_iter();
        let mut intent_position = 0;
        let mut action_position = 0;
        let mut repaint = false;
        for presented in self.presentations {
            intents.extend(
                ordinary_intents
                    .by_ref()
                    .take(presented.intent_end - intent_position),
            );
            actions.extend(
                ordinary_actions
                    .by_ref()
                    .take(presented.action_end - action_position),
            );
            intent_position = presented.intent_end;
            action_position = presented.action_end;
            if update.preview {
                continue;
            }
            let Some(view) = views.iter_mut().find(|view| view.id() == presented.view_id) else {
                continue;
            };
            let role = presented.role;
            if let ViewRole::ShapeControl = role {
                actions.extend(view.take_dm_control_action(
                    update.rtc,
                    update.session_matches,
                    update.now,
                ));
                repaint |= view.dm_control_needs_update();
            }
            if presented.content != PanelContent::Settings
                && (view.copy_count() == 0 || role == ViewRole::ShapeControl)
            {
                match role {
                    ViewRole::Primary if super::wfs_products(view.overlay_spec()).is_none() => {
                        view.request_primary_observations(intents)
                    }
                    ViewRole::Values(values) => view.request_dm_observation(values, intents),
                    ViewRole::ShapeControl if view.dm_shape_control_binding().is_some() => {
                        view.request_dm_observation(
                            DeformableMirrorValues::EngineeringOffset,
                            intents,
                        );
                    }
                    // Linked views share observations, reconciled across all
                    // windows in release_undisplayed_observations.
                    ViewRole::Primary | ViewRole::Instance(_) | ViewRole::ShapeControl => {}
                }
            }
        }
        intents.extend(ordinary_intents);
        actions.extend(ordinary_actions);
        repaint
    }
}

pub fn reconcile_controls(views: &mut [ViewPanel], rtc: &RtcSnapshot, now: f64) {
    for view in views {
        view.update_dm_control_at(rtc, now);
    }
}

#[cfg(test)]
#[path = "panel_lifecycle/tests.rs"]
mod tests;
