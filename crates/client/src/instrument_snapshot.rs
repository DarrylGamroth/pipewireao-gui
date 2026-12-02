//! Read-only projection of metadata from one freshly verified native RTC client.
//!
//! The primary graph connection must independently observe the exact retained
//! endpoint and publication before a browser may resolve scientific views.
use serde::{Deserialize, Serialize};

use crate::{
    client::{ConnectionGeneration, GraphSnapshot},
    operator_view::instrument::{
        INSTRUMENT_PROPERTY, INSTRUMENT_SHA256_PROPERTY, InstrumentDefinition,
    },
};

/// Native identity proved by the retained client's fresh Status query.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InstrumentSession {
    pub label: String,
    pub session_id: String,
    pub owner_pid: u32,
    pub incarnation: i64,
    pub remote: String,
    pub node_name: String,
    pub global_id: u32,
    pub object_serial: u64,
    pub query_token: i64,
    pub profile: String,
}

/// Bounded owner publication, or an unavailable/retired native binding.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InstrumentSnapshot {
    /// Native attempt generation; distinct from the primary graph generation.
    pub generation: u64,
    pub session: Option<InstrumentSession>,
    pub json: Option<String>,
    pub sha256: Option<String>,
    pub error: Option<String>,
}

impl InstrumentSnapshot {
    /// Recheck exact endpoint and bytes against the current primary graph.
    ///
    /// Call this again after every graph change, and discard resolved views if
    /// it fails. The HTTP request must also be fenced by the caller's connection
    /// generation so an old response cannot attach to a new connection.
    pub fn definition(
        &self,
        graph: &GraphSnapshot,
        connection_generation: ConnectionGeneration,
        configured_label: &str,
    ) -> Result<InstrumentDefinition, String> {
        if self.generation == 0 || self.error.is_some() {
            return Err(self
                .error
                .clone()
                .unwrap_or_else(|| "Instrument session is unavailable".into()));
        }
        let session = self
            .session
            .as_ref()
            .ok_or("No verified instrument session")?;
        if session.profile != "pipewireao.rtc.session/1" {
            return Err("Instrument session does not match the configured native session".into());
        }
        let record = crate::rtc::RtcSessionRecord {
            label: session.label.clone(),
            session_id: session.session_id.clone(),
            owner_pid: session.owner_pid,
            incarnation: session.incarnation,
            remote: session.remote.clone(),
            node_name: session.node_name.clone(),
        };
        let node = record.graph_endpoint(
            graph,
            connection_generation,
            configured_label,
            session.global_id,
            session.object_serial,
            session.query_token,
        )?;
        let json = self
            .json
            .as_deref()
            .ok_or("No native instrument definition")?;
        let sha256 = self
            .sha256
            .as_deref()
            .ok_or("No native instrument SHA-256")?;
        let properties = &node.info_properties;
        for (key, value) in [
            (INSTRUMENT_PROPERTY, json),
            (INSTRUMENT_SHA256_PROPERTY, sha256),
        ] {
            if properties.get(key).map(String::as_str) != Some(value) {
                return Err(format!(
                    "Verified instrument endpoint metadata differs: {key}"
                ));
            }
        }
        InstrumentDefinition::parse(json, sha256)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{ConnectionStatus, NodeIdentity, NodeSnapshot};
    use sha2::{Digest, Sha256};
    use std::{collections::BTreeMap, sync::Arc};

    fn fixture() -> (InstrumentSnapshot, GraphSnapshot) {
        let json = serde_json::json!({
            "schema_version": 2,
            "id": "owner",
            "calibration_identity": format!("sha256:{}", "a".repeat(64)),
            "scientific_identity": format!("sha256:{}", "b".repeat(64)),
            "deformable_mirrors": {}, "wavefront_sensors": {}
        })
        .to_string();
        let sha256 = format!("{:x}", Sha256::digest(json.as_bytes()));
        let session = InstrumentSession {
            label: "Configured session".into(),
            session_id: "f01e93dc-89ab-4d72-a4c8-cb534bd70214".into(),
            owner_pid: 123,
            incarnation: 5,
            remote: "/run/user/1000/pipewire-ao-0".into(),
            node_name: "session".into(),
            global_id: 42,
            object_serial: u64::MAX - 1,
            query_token: 9,
            profile: "pipewireao.rtc.session/1".into(),
        };
        let info_properties = Arc::new(BTreeMap::from([
            ("node.name".into(), session.node_name.clone()),
            ("object.serial".into(), session.object_serial.to_string()),
            (
                "pipewireao.rtc-control.protocol".into(),
                "pipewireao.rtc-control/1".into(),
            ),
            (
                "pipewireao.rtc-control.profile".into(),
                session.profile.clone(),
            ),
            (
                "pipewireao.rtc-control.owner-pid".into(),
                session.owner_pid.to_string(),
            ),
            (
                "pipewireao.rtc-control.instance".into(),
                session.incarnation.to_string(),
            ),
            (
                "pipewireao.rtc.session.session-uuid".into(),
                session.session_id.clone(),
            ),
            (INSTRUMENT_PROPERTY.into(), json.clone()),
            (INSTRUMENT_SHA256_PROPERTY.into(), sha256.clone()),
        ]));
        let graph = GraphSnapshot {
            connection_status: ConnectionStatus::Connected,
            nodes: vec![NodeSnapshot {
                identity: Some(NodeIdentity::with_object_serial(
                    ConnectionGeneration(7),
                    42,
                    Some(session.object_serial),
                )),
                name: session.node_name.clone(),
                info_properties,
                ..Default::default()
            }],
            ..Default::default()
        };
        (
            InstrumentSnapshot {
                generation: 1,
                session: Some(session),
                json: Some(json),
                sha256: Some(sha256),
                error: None,
            },
            graph,
        )
    }

    fn checked(
        snapshot: &InstrumentSnapshot,
        graph: &GraphSnapshot,
    ) -> Result<InstrumentDefinition, String> {
        snapshot.definition(graph, ConnectionGeneration(7), "Configured session")
    }

    #[test]
    fn exact_publication_round_trips_without_reserializing_owner_bytes() {
        let (snapshot, graph) = fixture();
        let wire = serde_json::to_string(&snapshot).unwrap();
        let snapshot: InstrumentSnapshot = serde_json::from_str(&wire).unwrap();
        let definition = checked(&snapshot, &graph).unwrap();
        assert_eq!(Some(definition.exact_json()), snapshot.json.as_deref());
        assert_eq!(Some(definition.sha256()), snapshot.sha256.as_deref());
    }

    #[test]
    fn disconnect_replacement_ambiguity_and_old_graph_generation_revoke_definition() {
        let (snapshot, graph) = fixture();
        let mut disconnected = graph.clone();
        disconnected.connection_status = ConnectionStatus::Disconnected;
        assert!(checked(&snapshot, &disconnected).is_err());
        let mut missing = graph.clone();
        missing.nodes.clear();
        assert!(checked(&snapshot, &missing).is_err());
        let mut duplicate = graph.clone();
        duplicate.nodes.push(duplicate.nodes[0].clone());
        assert!(checked(&snapshot, &duplicate).is_err());
        let mut replaced = graph.clone();
        replaced.nodes[0].identity.as_mut().unwrap().object_serial = Some(1);
        assert!(checked(&snapshot, &replaced).is_err());
        assert!(
            snapshot
                .definition(&graph, ConnectionGeneration(8), "Configured session")
                .is_err()
        );
        assert!(
            snapshot
                .definition(&graph, ConnectionGeneration(7), "Other session")
                .is_err()
        );
    }

    #[test]
    fn every_identity_and_metadata_property_is_required_and_exact() {
        let (snapshot, graph) = fixture();
        for key in graph.nodes[0].info_properties.keys() {
            let mut changed = graph.clone();
            Arc::make_mut(&mut changed.nodes[0].info_properties).remove(key);
            assert!(checked(&snapshot, &changed).is_err(), "missing {key}");
            Arc::make_mut(&mut changed.nodes[0].info_properties)
                .insert(key.clone(), "changed".into());
            assert!(checked(&snapshot, &changed).is_err(), "changed {key}");
        }
    }

    #[test]
    fn retired_native_snapshot_and_matching_but_invalid_digest_are_rejected() {
        let (mut snapshot, mut graph) = fixture();
        snapshot.error = Some("Native instrument metadata changed".into());
        assert!(checked(&snapshot, &graph).is_err());
        snapshot.error = None;
        snapshot.sha256 = Some("0".repeat(64));
        Arc::make_mut(&mut graph.nodes[0].info_properties)
            .insert(INSTRUMENT_SHA256_PROPERTY.into(), "0".repeat(64));
        assert!(checked(&snapshot, &graph).is_err());
    }
}
