//! Observation lifetime for mirror products and engineering-offset readback.

use super::{DeformableMirrorPanel, DeformableMirrorValues, clipping::ClippingEnvelope};
use crate::client::{ClientIntent, ObservationKind};
use crate::view_panel::{request_observation_intent, stop_observation_intent};

impl DeformableMirrorPanel {
    pub(in crate::view_panel) fn request_observation(
        &self,
        view_id: &str,
        product: DeformableMirrorValues,
        intents: &mut Vec<ClientIntent>,
    ) {
        let Some(data) = self.native_product(product) else {
            return;
        };
        if product == DeformableMirrorValues::Demanded
            && let Some(feedback) = &self.native_feedback
        {
            feedback.request(view_id, intents);
        }
        intents.push(match data.source() {
            Some(source) => request_observation_intent(
                view_id,
                product.binding(),
                ObservationKind::NdArray,
                source,
            ),
            None => stop_observation_intent(view_id, product.binding(), ObservationKind::NdArray),
        });
    }

    pub(in crate::view_panel) fn request_observations(
        &self,
        view_id: &str,
        intents: &mut Vec<ClientIntent>,
    ) {
        for product in DeformableMirrorValues::ALL {
            self.request_observation(view_id, product, intents);
        }
    }

    pub(in crate::view_panel) fn hide_observation(
        &mut self,
        view_id: &str,
        product: DeformableMirrorValues,
        intents: &mut Vec<ClientIntent>,
    ) {
        if self.native_product(product).is_none() {
            return;
        }
        self.clear_native_product(product);
        if product == DeformableMirrorValues::Demanded
            && let Some(feedback) = &mut self.native_feedback
        {
            feedback.hide(view_id, intents);
            self.demanded.clipping = ClippingEnvelope::default();
        }
        intents.push(stop_observation_intent(
            view_id,
            product.binding(),
            ObservationKind::NdArray,
        ));
    }

    pub(in crate::view_panel) fn hide_observations(
        &mut self,
        view_id: &str,
        intents: &mut Vec<ClientIntent>,
    ) {
        for product in DeformableMirrorValues::ALL {
            self.hide_observation(view_id, product, intents);
        }
    }

    pub(in crate::view_panel) fn release_observations(
        &mut self,
        view_id: &str,
        displayed: impl Fn(DeformableMirrorValues) -> bool,
        control_displayed: bool,
        intents: &mut Vec<ClientIntent>,
    ) {
        let keep_offset = self.control_awaiting_observation()
            || (control_displayed && self.native_control.is_some());
        for product in DeformableMirrorValues::ALL {
            if !(product == DeformableMirrorValues::EngineeringOffset && keep_offset)
                && !displayed(product)
            {
                self.hide_observation(view_id, product, intents);
            }
        }
    }
}
