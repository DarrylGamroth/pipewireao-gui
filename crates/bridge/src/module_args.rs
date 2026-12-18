//! PipeWire module arguments accepted by the bridge loader and module.
use std::{ffi::CString, fs::File, io::Read};

/// Maximum size of the module property string, excluding the trailing NUL.
pub const MAX_ARGUMENT_BYTES: usize = 64 * 1024;

/// Help text for the standalone launcher.
pub const HELP: &str = "Usage: pipewireao-bridge (--token-file FILE | --no-auth) [--listen 127.0.0.1:8080] [--allow-insecure-network] [--remote NAME] [--origin http://127.0.0.1:8080] [--assets DIR] [--view-config FILE] [--retain-chart-history [--history-seconds S]] [--allow-rtc-controls]\n       pipewireao-bridge --config FILE\nObservation bridge; loopback by default. --allow-insecure-network permits plain HTTP on a trusted network; tokens and samples are unencrypted. Binary /events and /samples WebSockets; RTC controls require --allow-rtc-controls. --config reads PipeWire module arguments from a file. No compression. Token file: 64 hexadecimal characters, readable only by its owner.";

/// CLI spelling and its corresponding module property, shared in both directions.
const VALUES: &[(&str, &str)] = &[
    ("--listen", "server.address"),
    ("--remote", "remote.name"),
    ("--token-file", "auth.token-file"),
    ("--assets", "assets.path"),
    ("--view-config", "view.config"),
    ("--history-seconds", "history.seconds"),
    ("--origin", "server.origin"),
];
const FLAGS: &[(&str, &str)] = &[
    ("--allow-insecure-network", "server.allow-insecure-network"),
    ("--retain-chart-history", "history.retain-charts"),
    ("--allow-rtc-controls", "rtc.allow-controls"),
];

/// Check whether the bridge module recognizes a property name.
pub fn is_property(key: &str) -> bool {
    matches!(key, "auth.mode" | "engineering.allow-controls")
        || VALUES.iter().chain(FLAGS).any(|(_, name)| *name == key)
}

/// Encode launcher flags, or read an argument file. Help returns `None`.
pub fn module_arguments(args: impl Iterator<Item = String>) -> Result<Option<CString>, String> {
    let mut args = args.peekable();
    if args.next_if(|arg| arg == "--config").is_some() {
        let path = args.next().ok_or("missing value for --config")?;
        if args.next().is_some() {
            return Err("--config must be used on its own".into());
        }
        let mut bytes = Vec::new();
        File::open(&path)
            .and_then(|file| {
                file.take((MAX_ARGUMENT_BYTES + 1) as u64)
                    .read_to_end(&mut bytes)
            })
            .map_err(|error| format!("cannot read module configuration {path}: {error}"))?;
        return bounded_arguments(bytes).map(Some);
    }
    let mut properties = serde_json::Map::new();
    while let Some(arg) = args.next() {
        if arg == "--help" || arg == "-h" {
            return Ok(None);
        }
        if arg == "--no-auth" {
            properties.insert("auth.mode".into(), serde_json::json!("none"));
        } else if let Some((_, key)) = FLAGS.iter().find(|(flag, _)| *flag == arg) {
            properties.insert((*key).into(), serde_json::json!(true));
        } else if let Some((_, key)) = VALUES.iter().find(|(flag, _)| *flag == arg) {
            let value = args
                .next()
                .ok_or_else(|| format!("missing value for {arg}"))?;
            let value = if *key == "server.address" {
                serde_json::json!([format!("tcp:{value}")])
            } else {
                serde_json::json!(value)
            };
            properties.insert((*key).into(), value);
        } else {
            return Err(format!("unknown argument {arg}"));
        }
    }
    let bytes = serde_json::to_vec(&properties).map_err(|e| e.to_string())?;
    bounded_arguments(bytes).map(Some)
}

fn bounded_arguments(bytes: Vec<u8>) -> Result<CString, String> {
    if bytes.len() > MAX_ARGUMENT_BYTES {
        return Err("Module arguments exceed 64 KiB".into());
    }
    CString::new(bytes).map_err(|_| "Arguments contain NUL".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn args(values: &[&str]) -> Result<Option<CString>, String> {
        module_arguments(values.iter().map(|value| (*value).into()))
    }
    #[test]
    fn cli_options_map_without_interpreting_paths_or_changing_profile() {
        let encoded = args(&[
            "--no-auth",
            "--listen",
            "[::1]:0",
            "--remote",
            "remote",
            "--assets",
            "some \"quoted\" path",
            "--view-config",
            "views.yaml",
            "--origin",
            "http://localhost:8080",
            "--allow-insecure-network",
            "--allow-rtc-controls",
            "--retain-chart-history",
            "--history-seconds",
            "12.5",
        ])
        .unwrap()
        .unwrap();
        let value: serde_json::Value = serde_json::from_slice(encoded.as_bytes()).unwrap();
        assert_eq!(
            value,
            serde_json::json!({"auth.mode":"none", "server.address":["tcp:[::1]:0"], "remote.name":"remote", "assets.path":"some \"quoted\" path", "view.config":"views.yaml", "server.origin":"http://localhost:8080", "server.allow-insecure-network":true, "rtc.allow-controls":true,"history.retain-charts":true,"history.seconds":"12.5"})
        );
        assert_eq!(args(&[]).unwrap().unwrap().to_str().unwrap(), "{}");
        assert!(args(&["--help"]).unwrap().is_none());
        assert!(args(&["-h"]).unwrap().is_none());
        assert!(args(&["--unknown"]).is_err());
        assert!(args(&["--native-parity"]).is_err());
        assert!(!HELP.contains("--native-parity"));
        assert!(args(&["--config"]).is_err());
        assert!(args(&["--config", "views.conf", "--no-auth"]).is_err());
        assert!(args(&["--remote"]).is_err());
    }
    #[test]
    fn values_remain_data_and_last_value_wins() {
        let encoded = args(&[
            "--token-file",
            "secret",
            "--remote",
            "first",
            "--remote",
            "second",
        ])
        .unwrap()
        .unwrap();
        let value: serde_json::Value = serde_json::from_slice(encoded.as_bytes()).unwrap();
        assert_eq!(
            value,
            serde_json::json!({"auth.token-file":"secret", "remote.name":"second"})
        );
    }
}
