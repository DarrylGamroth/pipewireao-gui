use std::collections::BTreeMap;

use super::{NodeIdentity, SourceCommand};

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum PropertyKey {
    Id(u32),
    Name(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum PropertyValue {
    Boolean(bool),
    Integer(i64),
    Float(f64),
    Enumeration(i32),
    String(String),
}

impl PropertyValue {
    pub fn matches_shape(&self, shape: &PropertyShape) -> bool {
        matches!(
            (self, shape),
            (Self::Boolean(_), PropertyShape::Boolean { .. })
                | (Self::Integer(_), PropertyShape::Integer { .. })
                | (Self::Float(_), PropertyShape::Float { .. })
                | (Self::Enumeration(_), PropertyShape::Enumeration { .. })
                | (Self::String(_), PropertyShape::String { .. })
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IntegerStorage {
    Int,
    Long,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FloatStorage {
    Float,
    Double,
}

#[derive(Clone, Debug, PartialEq)]
pub struct IntegerConstraint {
    pub default: i64,
    pub minimum: Option<i64>,
    pub maximum: Option<i64>,
    pub step: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct FloatConstraint {
    pub default: f64,
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
    pub step: Option<f64>,
}

impl PartialEq for FloatConstraint {
    fn eq(&self, other: &Self) -> bool {
        // Read-only measurements can advertise an unavailable default.
        (self.default == other.default || (self.default.is_nan() && other.default.is_nan()))
            && self.minimum == other.minimum
            && self.maximum == other.maximum
            && self.step == other.step
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EnumerationChoice {
    pub value: i32,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PropertyShape {
    Boolean {
        default: bool,
    },
    Integer {
        storage: IntegerStorage,
        constraint: IntegerConstraint,
    },
    Float {
        storage: FloatStorage,
        constraint: FloatConstraint,
    },
    Enumeration {
        default: i32,
        choices: Vec<EnumerationChoice>,
    },
    String {
        default: String,
    },
}

impl PropertyShape {
    pub fn default_value(&self) -> PropertyValue {
        match self {
            Self::Boolean { default } => PropertyValue::Boolean(*default),
            Self::Integer { constraint, .. } => PropertyValue::Integer(constraint.default),
            Self::Float { constraint, .. } => PropertyValue::Float(constraint.default),
            Self::Enumeration { default, .. } => PropertyValue::Enumeration(*default),
            Self::String { default } => PropertyValue::String(default.clone()),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub enum PropertyVisibility {
    #[default]
    Beginner,
    Expert,
    Guru,
    Invisible,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PropertyRole {
    Value,
    MomentaryCommand,
}

/// Client-owned projection of advertised SPA `PropInfo`.
///
/// It contains no borrowed POD data or native proxy.
#[derive(Clone, Debug, PartialEq)]
pub struct PropInfoSnapshot {
    pub key: PropertyKey,
    /// Advertised name, or stable hexadecimal ID text for an unnamed numeric property.
    pub name: String,
    /// Optional presentation label; `name` and `key` retain the advertised identity.
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub group: Option<Vec<String>>,
    pub visibility: Option<PropertyVisibility>,
    pub shape: PropertyShape,
    pub writable: bool,
    pub role: PropertyRole,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PropsObservationKind {
    SparseUpdate,
    CompleteSnapshot,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PropsObservation {
    /// Adapter-local revision of observed published `Props`.
    pub revision: u64,
    pub kind: PropsObservationKind,
    pub values: BTreeMap<PropertyKey, PropertyValue>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SourceControlObservation {
    pub source: NodeIdentity,
    pub prop_info_revision: u64,
    pub properties: Vec<PropInfoSnapshot>,
    pub props: Option<PropsObservation>,
    pub diagnostic: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ObservedPropertyValue {
    Unknown,
    Unavailable,
    Value(PropertyValue),
}

/// Whether a local property draft may be submitted against current observations.
///
/// This does not describe source-side acceptance or an applied value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DraftSubmissionState {
    ReadyToSubmit,
    NeedsValidation,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PropertyDraft {
    pub value: PropertyValue,
    pub submission_state: DraftSubmissionState,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct LocalRequestId(pub u64);

#[derive(Clone, Debug, PartialEq)]
pub enum RequestStage {
    Requested,
    Submitted,
    /// Submitted through an adapter that also owes an explicit terminal result.
    /// A local Props observation alone cannot settle this request.
    AwaitingReceipt,
    ObservedAfterSubmission {
        matches_requested: bool,
    },
    Rejected {
        reason: String,
    },
    Indeterminate {
        reason: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct PropertyRequestSnapshot {
    pub request_id: LocalRequestId,
    pub source: NodeIdentity,
    pub key: PropertyKey,
    pub value: PropertyValue,
    pub prop_info_revision: u64,
    pub base_props_revision: u64,
    pub stage: RequestStage,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PropertySnapshot {
    pub info: PropInfoSnapshot,
    pub observed: ObservedPropertyValue,
    pub draft: Option<PropertyDraft>,
    pub in_flight: Option<PropertyRequestSnapshot>,
    pub last_result: Option<PropertyRequestSnapshot>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SourceControlSnapshot {
    pub source: NodeIdentity,
    pub prop_info_revision: u64,
    pub props_revision: u64,
    pub properties: Vec<PropertySnapshot>,
    pub diagnostic: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SourceCommandRequestSnapshot {
    pub request_id: LocalRequestId,
    pub source: NodeIdentity,
    pub command: SourceCommand,
    pub stage: RequestStage,
}
