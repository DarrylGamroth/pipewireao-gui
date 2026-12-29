//! Admission of typed control payloads before native handlers receive them.
//! Transport framing limits remain the responsibility of each codec consumer.

use pipewireao_gui::{
    artifact::ParameterBinding,
    file_transfer,
    management::{self, Action as ManagementAction},
    rtc::{RtcCommand, RtcRequest, RtcScalar},
    rtc_bridge::{self, Action, Profile},
    session_bridge,
    simulator_settings::{self, SessionFence},
};

/// Bound logical payload size and traversal independently of serialization.
struct Budget(usize);
impl Budget {
    fn take(&mut self, bytes: usize) -> Result<(), String> {
        self.0 = self
            .0
            .checked_sub(bytes)
            .ok_or("Control request exceeds payload limit")?;
        Ok(())
    }

    fn text(&mut self, text: &str) -> Result<(), String> {
        self.take(text.len())?;
        self.take(1)
    }

    fn rtc_text(&mut self, text: &str) -> Result<(), String> {
        if text.len() > 4096 || text.contains('\0') {
            return Err("Expected bounded RTC text without embedded NUL".into());
        }
        self.text(text)
    }
}

pub(super) fn rtc(profile: Profile, request: &rtc_bridge::Request) -> Result<(), String> {
    let mut budget = Budget(rtc_bridge::MAX_MESSAGE);
    match &request.action {
        Action::Enable(_) => Ok(()),
        Action::Command(request) => {
            if matches!(
                request.command,
                RtcCommand::PropertiesSet { guard: Some(_), .. }
            ) {
                return Err("Guarded Close requires a full-profile loop intent".into());
            }
            if profile == Profile::Restricted && rtc_bridge::lifecycle(&request.command) {
                return Err("Lifecycle requires the full RTC profile".into());
            }
            if matches!(request.command, RtcCommand::Parameter { .. }) {
                return Err("parameter requires a DM binding".into());
            }
            rtc_request(request, &mut budget)
        }
        Action::PreparedParameter { request, .. } => {
            if profile != Profile::Full {
                return Err("Prepared artifacts require full profile".into());
            }
            if !matches!(request.command, RtcCommand::Parameter { .. }) {
                return Err("Prepared artifact requires parameter command".into());
            }
            rtc_request(request, &mut budget)
        }
        Action::Loop {
            request,
            loop_id,
            intent,
            ..
        } => {
            if profile != Profile::Full {
                return Err("Loop intent requires the full RTC profile".into());
            }
            let guard = match &request.command {
                RtcCommand::PropertiesSet { guard, .. } => guard.as_ref(),
                _ => None,
            };
            let expected = match intent {
                rtc_bridge::LoopIntent::GuardedClose(proof) => Some(proof),
                _ => None,
            };
            if guard != expected {
                return Err("Guarded Close evidence differs from the loop command".into());
            }
            budget.rtc_text(loop_id)?;
            rtc_request(request, &mut budget)
        }
        Action::DmOffset {
            request,
            view_id,
            values,
            settings,
            source,
        } => {
            if let Some(settings) = settings {
                if !request
                    .session_id
                    .as_deref()
                    .is_some_and(|session| settings.targets(session, source.object_serial))
                {
                    return Err("Shape settings identity changed".into());
                }
                budget.take(settings.encode().ok_or("Excess shape settings")?.len())?;
            }
            if !matches!(request.command, RtcCommand::Parameter { .. }) {
                return Err("DM offset requires a parameter request".into());
            }
            if values.len() > rtc_bridge::MAX_VALUES {
                return Err("RTC vector limit exceeded".into());
            }
            if values.iter().any(|value| !value.is_finite()) {
                return Err("nonfinite RTC vector".into());
            }
            budget.take(values.len() * size_of::<f32>())?;
            budget.rtc_text(view_id)?;
            rtc_request(request, &mut budget)
        }
    }
}

fn rtc_request(request: &RtcRequest, budget: &mut Budget) -> Result<(), String> {
    budget.rtc_text(&request.id)?;
    if let Some(session) = &request.session_id {
        budget.rtc_text(session)?;
    }
    match &request.command {
        RtcCommand::Status
        | RtcCommand::Groups
        | RtcCommand::SessionStart
        | RtcCommand::SessionStop
        | RtcCommand::Reset => Ok(()),
        RtcCommand::StartGroup { group } | RtcCommand::StopGroup { group } => {
            budget.rtc_text(group)
        }
        RtcCommand::Properties { graph } => budget.rtc_text(graph),
        RtcCommand::PropertyGeneration { graph, node }
        | RtcCommand::ParameterGeneration { graph, node } => {
            budget.rtc_text(graph)?;
            budget.rtc_text(node)
        }
        RtcCommand::PropertiesSet {
            graph,
            values,
            guard,
        } => {
            if let Some(proof) = guard {
                proof.validate()?;
                // The loop intent and the resolved command each carry the proof.
                for _ in 0..2 {
                    budget.take(4 * size_of::<i64>())?;
                    for (name, _) in &proof.controllers {
                        budget.rtc_text(name)?;
                        budget.take(size_of::<i64>())?;
                    }
                }
            }
            budget.rtc_text(graph)?;
            if values.len() > 1024 {
                return Err("RTC map limit exceeded".into());
            }
            for (name, value) in values {
                budget.rtc_text(name)?;
                budget.take(size_of::<u64>())?;
                match value {
                    RtcScalar::String(text) => budget.rtc_text(text)?,
                    RtcScalar::Float(value) if !value.is_finite() => {
                        return Err("invalid RTC scalar".into());
                    }
                    RtcScalar::Double(value) if !value.is_finite() => {
                        return Err("invalid RTC scalar".into());
                    }
                    _ => {}
                }
            }
            Ok(())
        }
        RtcCommand::Parameter {
            graph,
            parameter,
            element_type,
            dimensions,
            schema,
            path,
        } => {
            if !path.is_empty() {
                return Err("host paths are forbidden".into());
            }
            if dimensions.len() > 32 {
                return Err("dimension limit exceeded".into());
            }
            for text in [graph, parameter, element_type, schema] {
                budget.rtc_text(text)?;
            }
            budget.take(dimensions.len() * size_of::<u32>())
        }
    }
}

pub(super) fn management(request: &management::Request) -> Result<(), String> {
    let mut budget = Budget(management::MAX_REQUEST);
    match &request.action {
        ManagementAction::BindRtc { fence, capability } => {
            fence_payload(fence, &mut budget)?;
            budget.text(capability)
        }
        ManagementAction::Reconnect { handle, fence } => {
            fence_payload(fence, &mut budget)?;
            budget.text(handle)
        }
        ManagementAction::File { request } => file_transfer::validate_request(request),
        ManagementAction::Catalog { .. } => Ok(()),
        ManagementAction::Prepare { selection, fence } => {
            fence_payload(fence, &mut budget)?;
            budget.text(&selection.id)?;
            binding_payload(&selection.binding, &mut budget)
        }
        ManagementAction::Import { binding, .. } => binding_payload(binding, &mut budget),
        ManagementAction::Simulator { request } => match request {
            simulator_settings::Request::Describe(fence) => fence_payload(fence, &mut budget),
            simulator_settings::Request::Job(id) => budget.text(id),
            simulator_settings::Request::Rebuild {
                fence,
                configuration_sha256,
                settings,
            } => {
                fence_payload(fence, &mut budget)?;
                budget.text(configuration_sha256)?;
                json_payload(settings, &mut budget, 0)
            }
        },
    }
}

fn fence_payload(fence: &SessionFence, budget: &mut Budget) -> Result<(), String> {
    budget.text(&fence.session_id)
}

fn binding_payload(binding: &ParameterBinding, budget: &mut Budget) -> Result<(), String> {
    binding.validate()?;
    for text in [
        &binding.title,
        &binding.graph,
        &binding.parameter,
        &binding.schema,
    ] {
        budget.text(text)?;
    }
    if let Some(units) = &binding.units {
        budget.text(units)?;
    }
    budget.take(binding.shape.len() * size_of::<u32>())
}

fn json_payload(
    value: &serde_json::Value,
    budget: &mut Budget,
    depth: usize,
) -> Result<(), String> {
    if depth >= 128 {
        return Err("Management settings exceed nesting limit".into());
    }
    budget.take(1)?;
    match value {
        serde_json::Value::String(text) => budget.text(text),
        serde_json::Value::Array(values) => {
            for value in values {
                json_payload(value, budget, depth + 1)?;
            }
            Ok(())
        }
        serde_json::Value::Object(values) => {
            for (name, value) in values {
                budget.text(name)?;
                json_payload(value, budget, depth + 1)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

pub(super) fn sessions(request: &session_bridge::Request) -> Result<(), String> {
    use session_bridge::Action;
    match &request.action {
        Action::Refresh
        | Action::Select {
            current_attachment: None,
            ..
        } => Ok(()),
        Action::Select {
            current_attachment: Some(attachment),
            ..
        }
        | Action::Release { attachment } => session_bridge::validate_attachment(attachment),
        Action::Configure {
            attachment,
            text,
            catalogs,
        } => {
            session_bridge::validate_attachment(attachment)?;
            session_bridge::validate_configuration(text, catalogs)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pipewireao_gui::client::{ConnectionGeneration, NodeIdentity};
    use std::collections::BTreeMap;

    fn request(command: RtcCommand) -> RtcRequest {
        RtcRequest {
            id: "gui-7-1".into(),
            generation: 7,
            session_id: Some("selected-session".into()),
            command,
        }
    }

    fn parameter() -> RtcRequest {
        request(RtcCommand::Parameter {
            graph: "graph".into(),
            parameter: "dm:offset".into(),
            element_type: "F32_LE".into(),
            dimensions: vec![2],
            schema: String::new(),
            path: String::new(),
        })
    }

    fn validate(profile: Profile, action: Action) -> Result<(), String> {
        rtc(
            profile,
            &rtc_bridge::Request {
                generation: 7,
                id: 1,
                action,
            },
        )
    }

    #[test]
    fn typed_rtc_requests_cannot_bypass_profile_or_host_path_restrictions() {
        assert!(
            validate(
                Profile::Restricted,
                Action::Command(request(RtcCommand::Status)),
            )
            .is_ok()
        );
        assert!(
            validate(
                Profile::Restricted,
                Action::Command(request(RtcCommand::SessionStart)),
            )
            .is_err()
        );
        assert!(
            validate(
                Profile::Full,
                Action::Command(request(RtcCommand::SessionStart)),
            )
            .is_ok()
        );
        assert!(validate(Profile::Full, Action::Command(parameter())).is_err());
        let mut native = parameter();
        let prepared = |request| Action::PreparedParameter { request, token: 1 };
        assert!(validate(Profile::Restricted, prepared(native.clone())).is_err());
        assert!(validate(Profile::Full, prepared(native.clone())).is_ok());
        let RtcCommand::Parameter { path, .. } = &mut native.command else {
            unreachable!()
        };
        *path = "/tmp/foreign-artifact".into();
        assert!(validate(Profile::Full, prepared(native)).is_err());
    }

    #[test]
    fn typed_rtc_requests_bound_text_maps_vectors_and_dimensions() {
        let scalar = |values| {
            Action::Command(request(RtcCommand::PropertiesSet {
                guard: None,
                graph: "graph".into(),
                values,
            }))
        };
        for value in [
            RtcScalar::Float(f32::NAN),
            RtcScalar::Double(f64::INFINITY),
            RtcScalar::String("a\0b".into()),
            RtcScalar::String("a".repeat(4097)),
        ] {
            assert!(
                validate(
                    Profile::Full,
                    scalar(BTreeMap::from([("value".into(), value)])),
                )
                .is_err()
            );
        }
        assert!(
            validate(
                Profile::Full,
                scalar(
                    (0..1025)
                        .map(|index| (format!("value-{index}"), RtcScalar::Bool(false)))
                        .collect(),
                ),
            )
            .is_err()
        );
        let dm = |values| Action::DmOffset {
            settings: None,
            request: parameter(),
            view_id: "dm".into(),
            source: NodeIdentity::with_object_serial(ConnectionGeneration(7), 3, Some(9)),
            values,
        };
        assert!(validate(Profile::Restricted, dm(vec![0.0, 1.0])).is_ok());
        assert!(validate(Profile::Restricted, dm(vec![f32::NAN])).is_err());
        let mut peer = dm(vec![0.0, 1.0]);
        let json = r#"{"session":"selected-session","serial":9,"binding":"test","manual":[0,1],"coefficients":[],"fourier":[]}"#;
        if let Action::DmOffset { settings, .. } = &mut peer {
            *settings = Some(Box::new(
                pipewireao_gui::dm_control::ShapeSettings::decode(json).unwrap(),
            ));
        }
        assert!(validate(Profile::Restricted, peer.clone()).is_ok());
        if let Action::DmOffset { source, .. } = &mut peer {
            source.object_serial = Some(10);
        }
        assert!(validate(Profile::Restricted, peer).is_err());
        assert!(
            validate(
                Profile::Restricted,
                dm(vec![0.0; rtc_bridge::MAX_VALUES + 1]),
            )
            .is_err()
        );
        let mut native = parameter();
        let RtcCommand::Parameter { dimensions, .. } = &mut native.command else {
            unreachable!()
        };
        *dimensions = vec![1; 33];
        assert!(
            validate(
                Profile::Full,
                Action::PreparedParameter {
                    request: native,
                    token: 1,
                },
            )
            .is_err()
        );
    }

    #[test]
    fn guarded_close_requires_matching_full_loop_intent() {
        let proof = Box::new(pipewireao_gui::rtc::RecoveryClose {
            owner_instance: 17,
            request_token: 7,
            recovery_generation: 3,
            release_generation: 5,
            controllers: vec![("loop1".into(), 6)],
        });
        let command = request(RtcCommand::PropertiesSet {
            guard: Some(proof.clone()),
            graph: "g".into(),
            values: [("loop1:closed".into(), RtcScalar::Bool(true))].into(),
        });
        let action = |intent| Action::Loop {
            request: command.clone(),
            intent,
            graph_serial: 12,
            loop_id: "loop1".into(),
        };
        let close = action(rtc_bridge::LoopIntent::GuardedClose(proof));
        assert!(validate(Profile::Full, close.clone()).is_ok());
        assert!(validate(Profile::Restricted, close).is_err());
        assert!(validate(Profile::Full, action(rtc_bridge::LoopIntent::Set(true))).is_err());
        assert!(validate(Profile::Full, Action::Command(command)).is_err());
    }

    #[test]
    fn typed_loop_intent_and_scalar_inputs_obey_the_same_wire_limits() {
        let intent = |name: &str| Action::Loop {
            request: request(RtcCommand::PropertiesSet {
                guard: None,
                graph: "science".into(),
                values: [("control:closed".into(), RtcScalar::Bool(true))].into(),
            }),
            intent: rtc_bridge::LoopIntent::Set(true),
            graph_serial: 12,
            loop_id: name.into(),
        };
        assert!(validate(Profile::Full, intent("correction")).is_ok());
        assert!(validate(Profile::Restricted, intent("correction")).is_err());
        assert!(validate(Profile::Full, intent("correction\0other")).is_err());
        assert!(
            validate(
                Profile::Full,
                Action::PreparedParameter {
                    request: request(RtcCommand::Status),
                    token: 7
                }
            )
            .is_err()
        );
        for value in [
            RtcScalar::Double(f64::NEG_INFINITY),
            RtcScalar::Float(f32::NAN),
            RtcScalar::String("a".repeat(4097)),
        ] {
            let action = Action::Command(request(RtcCommand::PropertiesSet {
                guard: None,
                graph: "science".into(),
                values: [("control:value".into(), value)].into(),
            }));
            assert!(validate(Profile::Full, action).is_err());
        }
    }

    #[test]
    fn typed_catalog_preparation_and_nested_simulator_settings_share_the_request_budget() {
        use pipewireao_gui::artifact::{ArrayLayout, CatalogSelection};
        let fence = SessionFence {
            generation: 7,
            session_id: "owner".into(),
        };
        let validate = |action| {
            management(&management::Request {
                generation: 1,
                id: 1,
                action,
            })
        };
        let prepare = |shape| ManagementAction::Prepare {
            selection: CatalogSelection {
                id: "stored".into(),
                binding: ParameterBinding {
                    title: "Matrix".into(),
                    graph: "science".into(),
                    parameter: "node:matrix".into(),
                    shape,
                    layout: ArrayLayout::RowMajor,
                    schema: "matrix/1".into(),
                    units: Some("m".into()),
                },
            },
            fence: fence.clone(),
        };
        assert!(validate(prepare(vec![2, 3])).is_ok());
        assert!(validate(prepare(vec![2, 0])).is_err());
        let rebuild = |values| ManagementAction::Simulator {
            request: simulator_settings::Request::Rebuild {
                fence: fence.clone(),
                configuration_sha256: "a".repeat(64),
                settings: serde_json::json!({"simulation": {"values":values,"enabled":true}}),
            },
        };
        assert!(validate(rebuild(vec!["a".to_owned(), "b".to_owned()])).is_ok());
        assert!(validate(rebuild(vec!["a".repeat(management::MAX_REQUEST / 2); 2])).is_err());
    }

    #[test]
    fn typed_management_and_selection_bound_resources_before_dispatch() {
        let fence = SessionFence {
            generation: 7,
            session_id: "selected-session".into(),
        };
        let mut settings = serde_json::Value::Null;
        for _ in 0..129 {
            settings = serde_json::Value::Array(vec![settings]);
        }
        let mut request = management::Request {
            generation: 1,
            id: 1,
            action: ManagementAction::Simulator {
                request: simulator_settings::Request::Rebuild {
                    fence: fence.clone(),
                    configuration_sha256: "a".repeat(64),
                    settings,
                },
            },
        };
        assert!(management(&request).is_err());
        request.action = ManagementAction::Simulator {
            request: simulator_settings::Request::Rebuild {
                fence,
                configuration_sha256: "a".repeat(64),
                settings: serde_json::Value::String("a".repeat(management::MAX_REQUEST + 1)),
            },
        };
        assert!(management(&request).is_err());
        request.action = ManagementAction::File {
            request: file_transfer::FileRequest::Chunk {
                file_id: 1,
                offset: 0,
                payload: vec![0; file_transfer::MAX_CHUNK_BYTES + 1],
            },
        };
        assert!(management(&request).is_err());
        let mut selection = session_bridge::Request {
            generation: 1,
            id: 1,
            action: session_bridge::Action::Release {
                attachment: "not-issued".into(),
            },
        };
        assert!(sessions(&selection).is_err());
        selection.action = session_bridge::Action::Configure {
            attachment: "a".repeat(48),
            text: "schema_version: 11\nview: []\n".into(),
            catalogs: vec![String::new(); session_bridge::MAX_CATALOGS + 1],
        };
        assert!(sessions(&selection).is_err());
    }
}
