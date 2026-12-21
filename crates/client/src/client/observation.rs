use super::NodeIdentity;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ObservationKind {
    Video,
    NdArray,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ViewBinding {
    Source,
    /// A scalar time or X–Y chart that consumes retained samples.
    Chart,
    Layout,
    Slopes,
    Flux,
    Validity,
    Summary,
    Indicator,
    Spots,
    Registration,
    Demanded,
    Applied,
    EngineeringOffset,
    Residual,
    CorrectionRole,
    ConstraintFeedback,
}

impl ViewBinding {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Source => "source",
            Self::Chart => "chart",
            Self::Layout => "layout",
            Self::Slopes => "slopes",
            Self::Flux => "flux",
            Self::Validity => "validity",
            Self::Summary => "summary",
            Self::Indicator => "indicator",
            Self::Spots => "spots",
            Self::Registration => "registration",
            Self::Demanded => "demanded",
            Self::Applied => "applied",
            Self::EngineeringOffset => "offset",
            Self::Residual => "residual",
            Self::CorrectionRole => "correction role",
            Self::ConstraintFeedback => "constraint feedback",
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ObservationId {
    pub view_id: String,
    pub binding: ViewBinding,
}

impl ObservationId {
    pub fn new(view_id: impl Into<String>, binding: ViewBinding) -> Self {
        Self {
            view_id: view_id.into(),
            binding,
        }
    }
}

/// Independent owner-classified facts requested for a standalone ndarray view.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    Eq,
    Hash,
    Ord,
    PartialEq,
    PartialOrd,
    serde::Deserialize,
    serde::Serialize,
)]
#[serde(deny_unknown_fields)]
pub struct NdArraySelection {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optical_classification: Option<crate::operator_view::OpticalClassification>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_state: Option<crate::operator_view::TriggerState>,
}

impl NdArraySelection {
    pub fn from_binding(binding: &crate::operator_view::SourceBinding) -> Self {
        Self {
            optical_classification: binding.optical_classification,
            trigger_state: binding.trigger_state,
        }
    }

    pub fn validate(self) -> Result<(), &'static str> {
        if self.mask_bit() == 0 {
            Err("ndarray selection requires fringed or unfringed optical classification")
        } else {
            Ok(())
        }
    }

    pub fn matches_frame(self, frame: &super::NdArrayFrameSnapshot) -> bool {
        self.matches(frame.optical_classification, frame.trigger_state())
    }

    pub fn is_raw(self) -> bool {
        self.optical_classification.is_none() && self.trigger_state.is_none()
    }

    /// One of the nine bounded raw, electrical, optical, or paired interests.
    /// Absent and mixed optical facts are not clean selectors.
    pub fn mask_bit(self) -> u16 {
        use crate::operator_view::{OpticalClassification as O, TriggerState as T};
        let index = match (self.optical_classification, self.trigger_state) {
            (None, None) => 0,
            (None, Some(T::Low)) => 1,
            (None, Some(T::High)) => 2,
            (Some(O::Fringed), None) => 3,
            (Some(O::Unfringed), None) => 4,
            (Some(O::Fringed), Some(T::Low)) => 5,
            (Some(O::Fringed), Some(T::High)) => 6,
            (Some(O::Unfringed), Some(T::Low)) => 7,
            (Some(O::Unfringed), Some(T::High)) => 8,
            _ => return 0,
        };
        1 << index
    }

    /// Selectors satisfied by independently validated owner metadata.
    pub fn matching_mask(
        optical: Option<crate::operator_view::OpticalClassification>,
        trigger: Option<crate::operator_view::TriggerState>,
    ) -> u16 {
        let mut mask = 1;
        if trigger.is_some() {
            mask |= Self {
                optical_classification: None,
                trigger_state: trigger,
            }
            .mask_bit();
        }
        if optical.is_some() {
            mask |= Self {
                optical_classification: optical,
                trigger_state: None,
            }
            .mask_bit();
            if trigger.is_some() {
                mask |= Self {
                    optical_classification: optical,
                    trigger_state: trigger,
                }
                .mask_bit();
            }
        }
        mask
    }

    pub fn matches(
        self,
        optical: Option<crate::operator_view::OpticalClassification>,
        trigger: Option<crate::operator_view::TriggerState>,
    ) -> bool {
        self.mask_bit() & Self::matching_mask(optical, trigger) != 0
    }
}

/// Client observation progress for one view binding.
///
/// `Established` means that an owned sample has arrived. It is not an RTC
/// health or lifecycle claim.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ObservationState {
    Requested,
    Established,
    Stale,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ObservationSnapshot {
    pub id: ObservationId,
    pub kind: ObservationKind,
    pub source: NodeIdentity,
    pub state: ObservationState,
}
