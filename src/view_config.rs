//! Native loading of the GUI-owned, strictly typed operator-view configuration.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use pipewireao_gui::operator_view::{
    ConfigLimits, OperatorViewDocument, load_and_validate, parse_and_validate,
};

const EMPTY_CONFIG: &str = "schema_version: 11\nview: []\n";

#[derive(Clone)]
pub(crate) struct ViewConfig {
    pub(crate) document: OperatorViewDocument,
    pub(crate) source: String,
    pub(crate) error: Option<String>,
}

pub(crate) enum Startup {
    Run {
        config: Box<ViewConfig>,
        pipewire_remote: Option<String>,
        profile: bool,
    },
    Help,
}

#[derive(Debug, Eq, PartialEq)]
struct StartupOptions {
    path: Option<PathBuf>,
    pipewire_remote: Option<String>,
    profile: bool,
    session_label: Option<String>,
}

pub(crate) fn load(arguments: impl IntoIterator<Item = OsString>) -> Startup {
    match parse_arguments(arguments) {
        Ok(options) => {
            let mut config = options
                .path
                .as_deref()
                .map_or_else(|| empty_configuration(None), load_path);
            if let Some(label) = options.session_label
                && config.error.is_none()
            {
                match config
                    .document
                    .with_session_label(label, ConfigLimits::DEFAULT)
                {
                    Ok(document) => config.document = document,
                    Err(error) => {
                        return Startup::Run {
                            config: Box::new(empty_configuration(Some(error.to_string()))),
                            pipewire_remote: None,
                            profile: false,
                        };
                    }
                }
            }
            Startup::Run {
                config: Box::new(config),
                pipewire_remote: options.pipewire_remote,
                profile: options.profile,
            }
        }
        Err(ParseOutcome::Help) => {
            print_help();
            Startup::Help
        }
        Err(ParseOutcome::Error(error)) => Startup::Run {
            config: Box::new(empty_configuration(Some(error))),
            pipewire_remote: None,
            profile: false,
        },
    }
}

fn parse_arguments(
    arguments: impl IntoIterator<Item = OsString>,
) -> Result<StartupOptions, ParseOutcome> {
    let mut arguments = arguments.into_iter();
    let _program = arguments.next();
    let mut path = None;
    let mut pipewire_remote = None;
    let mut profile = false;
    let mut session_label = None;
    while let Some(argument) = arguments.next() {
        if argument == "--help" || argument == "-h" {
            return Err(ParseOutcome::Help);
        }
        if argument == "--view-config" {
            let value = arguments
                .next()
                .ok_or_else(|| ParseOutcome::Error("--view-config requires a path".to_owned()))?;
            if path.replace(PathBuf::from(value)).is_some() {
                return Err(ParseOutcome::Error(
                    "--view-config may be specified only once".to_owned(),
                ));
            }
        } else if argument == "--session-label" {
            let value = arguments.next().ok_or_else(|| {
                ParseOutcome::Error("--session-label requires a label".to_owned())
            })?;
            let value = value.into_string().map_err(|_| {
                ParseOutcome::Error("--session-label must be valid UTF-8".to_owned())
            })?;
            if value.starts_with("--") || value == "-h" {
                return Err(ParseOutcome::Error(
                    "--session-label requires a label".to_owned(),
                ));
            }
            if session_label.replace(value).is_some() {
                return Err(ParseOutcome::Error(
                    "--session-label may be specified only once".to_owned(),
                ));
            }
        } else if argument == "--profile" {
            if std::mem::replace(&mut profile, true) {
                return Err(ParseOutcome::Error(
                    "--profile may be specified only once".into(),
                ));
            }
        } else if argument == "--pipewire-remote" {
            let value = arguments.next().ok_or_else(|| {
                ParseOutcome::Error("--pipewire-remote requires a remote name".to_owned())
            })?;
            let value = value.into_string().map_err(|_| {
                ParseOutcome::Error("--pipewire-remote must be valid UTF-8".to_owned())
            })?;
            if value.starts_with("--") || value == "-h" {
                return Err(ParseOutcome::Error(
                    "--pipewire-remote requires a remote name".to_owned(),
                ));
            }
            if value.is_empty() || value.trim().is_empty() {
                return Err(ParseOutcome::Error(
                    "--pipewire-remote must not be empty".to_owned(),
                ));
            }
            if value.len() > 4096 {
                return Err(ParseOutcome::Error(
                    "--pipewire-remote must be at most 4096 bytes".to_owned(),
                ));
            }
            if pipewire_remote.replace(value).is_some() {
                return Err(ParseOutcome::Error(
                    "--pipewire-remote may be specified only once".to_owned(),
                ));
            }
        } else {
            return Err(ParseOutcome::Error(format!(
                "unknown argument {}",
                argument.to_string_lossy()
            )));
        }
    }
    if profile && pipewire_remote.is_none() {
        return Err(ParseOutcome::Error(
            "--profile requires --pipewire-remote".into(),
        ));
    }
    Ok(StartupOptions {
        profile,
        path,
        pipewire_remote,
        session_label,
    })
}

fn load_path(path: &Path) -> ViewConfig {
    match load_file(path) {
        Ok(config) => config,
        Err(error) => empty_configuration(Some(error)),
    }
}

pub(crate) fn load_file(path: &Path) -> Result<ViewConfig, String> {
    let source = path.display().to_string();
    let document = load_and_validate(path, ConfigLimits::DEFAULT)
        .map_err(|error| format!("{source}: {error}"))?;
    Ok(ViewConfig {
        document,
        source,
        error: None,
    })
}

fn empty_configuration(error: Option<String>) -> ViewConfig {
    ViewConfig {
        document: parse_and_validate(EMPTY_CONFIG, ConfigLimits::DEFAULT)
            .expect("embedded empty operator-view configuration must be valid"),
        source: "no operator-view file".into(),
        error,
    }
}

fn print_help() {
    println!(
        "PipeWireAO GUI\n\nUsage: pipewireao-gui [--view-config PATH] [--session-label LABEL] [--pipewire-remote REMOTE [--profile]]\n\nConnect to a running RTC session. --view-config loads its operator views. --session-label overrides the authored session discovery label for this startup. Native session verification remains required. --pipewire-remote connects directly to the named PipeWire remote for read-only observation. --profile opens the live latency heatmap on that remote. Data sources are supplied by the RTC session; the tiled workspace uses the same panels for recorded and live data."
    );
}

#[derive(Debug)]
enum ParseOutcome {
    Help,
    Error(String),
}

#[cfg(test)]
#[path = "../tests/fixtures/operator_view_limits.rs"]
mod limit_fixture;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_configuration_enforces_operator_view_limits() {
        let file = tempfile::NamedTempFile::new().unwrap();
        limit_fixture::assert_operator_view_limits(|text| {
            std::fs::write(file.path(), text).unwrap();
            load_file(file.path())
        });
    }

    fn arguments(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn profile_is_opt_in_for_a_named_remote() {
        assert!(parse_arguments(arguments(&["gui", "--profile"])).is_err());
        assert!(
            parse_arguments(arguments(&[
                "gui",
                "--pipewire-remote",
                "sim",
                "--profile",
                "--profile"
            ]))
            .is_err()
        );
        assert!(
            matches!(load(arguments(&["gui", "--profile", "--pipewire-remote", "sim"])),
            Startup::Run { profile: true, pipewire_remote: Some(remote), .. } if remote == "sim")
        );
    }

    #[test]
    fn accepts_one_operator_view_path() {
        assert_eq!(
            parse_arguments(arguments(&[
                "pipewireao-gui",
                "--view-config",
                "views.yaml"
            ]))
            .unwrap(),
            StartupOptions {
                path: Some(PathBuf::from("views.yaml")),
                pipewire_remote: None,
                profile: false,
                session_label: None,
            }
        );
    }

    #[test]
    fn accepts_an_explicit_pipewire_remote_and_exposes_it_at_startup() {
        assert_eq!(
            parse_arguments(arguments(&[
                "pipewireao-gui",
                "--pipewire-remote",
                "camera-test",
            ]))
            .unwrap(),
            StartupOptions {
                path: None,
                pipewire_remote: Some("camera-test".into()),
                profile: false,
                session_label: None,
            }
        );
        let Startup::Run {
            pipewire_remote, ..
        } = load(arguments(&[
            "pipewireao-gui",
            "--pipewire-remote",
            "camera-test",
        ]))
        else {
            panic!("explicit remote startup must run the GUI");
        };
        assert_eq!(pipewire_remote.as_deref(), Some("camera-test"));
    }

    #[test]
    fn startup_without_a_view_file_uses_an_empty_view_collection() {
        let Startup::Run {
            config,
            pipewire_remote,
            ..
        } = load(arguments(&["pipewireao-gui"]))
        else {
            panic!("ordinary startup must run the GUI");
        };

        assert!(config.document.views().is_empty());
        assert!(config.error.is_none());
        assert_eq!(config.source, "no operator-view file");
        assert_eq!(pipewire_remote, None);
    }

    #[test]
    fn startup_overrides_only_the_authored_session_label() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(
            file.path(),
            "schema_version: 11\nsession:\n  label: Optical bench\n  instrument: bench\n  graphs: [controller]\nview: []\n",
        )
        .unwrap();
        let Startup::Run {
            config,
            pipewire_remote,
            ..
        } = load([
            OsString::from("gui"),
            OsString::from("--session-label"),
            OsString::from("bench-session"),
            OsString::from("--view-config"),
            file.path().as_os_str().to_owned(),
        ])
        else {
            panic!("label override must load the configured views");
        };
        assert!(config.error.is_none());
        assert!(pipewire_remote.is_none());
        let session = config.document.session().unwrap();
        assert_eq!(session.label, "bench-session");
        assert_eq!(session.instrument.as_deref(), Some("bench"));
        assert_eq!(session.graphs, ["controller"]);
        assert_eq!(config.source, file.path().display().to_string());
        assert!(
            std::fs::read_to_string(file.path())
                .unwrap()
                .contains("label: Optical bench")
        );
    }

    #[test]
    fn session_label_override_requires_an_authored_binding() {
        let Startup::Run {
            config,
            pipewire_remote,
            ..
        } = load(arguments(&["gui", "--session-label", "bench-session"]))
        else {
            panic!("startup errors must remain visible in the GUI");
        };
        assert!(
            config
                .error
                .as_deref()
                .unwrap()
                .contains("authored session binding")
        );
        assert!(config.document.session().is_none());
        assert!(pipewire_remote.is_none());
    }

    #[test]
    fn session_label_override_uses_the_existing_label_limits() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(
            file.path(),
            "schema_version: 11\nsession:\n  label: Bench\n  graphs: [controller]\nview: []\n",
        )
        .unwrap();
        for label in [
            String::new(),
            "   ".into(),
            "bench\nother".into(),
            "x".repeat(161),
        ] {
            let Startup::Run {
                config,
                pipewire_remote,
                ..
            } = load([
                OsString::from("gui"),
                OsString::from("--view-config"),
                file.path().as_os_str().to_owned(),
                OsString::from("--session-label"),
                OsString::from(label),
            ])
            else {
                panic!("invalid labels must report a startup error");
            };
            assert!(
                config
                    .error
                    .as_deref()
                    .unwrap()
                    .contains("invalid session discovery label")
            );
            assert!(config.document.session().is_none());
            assert!(pipewire_remote.is_none());
        }
    }

    #[test]
    fn rejects_missing_duplicate_and_option_valued_session_labels() {
        for values in [
            vec!["gui", "--session-label"],
            vec!["gui", "--session-label", "--view-config", "views.yaml"],
            vec!["gui", "--session-label", "-h"],
            vec![
                "gui",
                "--session-label",
                "first",
                "--session-label",
                "second",
            ],
        ] {
            assert!(matches!(
                parse_arguments(arguments(&values)),
                Err(ParseOutcome::Error(_))
            ));
        }
    }

    #[cfg(unix)]
    #[test]
    fn rejects_non_utf8_session_labels() {
        use std::os::unix::ffi::OsStringExt;
        assert!(matches!(
            parse_arguments([
                OsString::from("gui"),
                OsString::from("--session-label"),
                OsString::from_vec(vec![0xff]),
            ]),
            Err(ParseOutcome::Error(_))
        ));
    }

    #[test]
    fn synthetic_renderer_options_are_not_product_startup_modes() {
        for option in ["--panel-preview", "--tiles-preview"] {
            assert!(matches!(
                parse_arguments(arguments(&["gui", option])),
                Err(ParseOutcome::Error(_))
            ));
        }
    }

    #[test]
    fn rejects_an_unknown_argument() {
        for option in ["--panels", "--remote"] {
            assert!(matches!(
                parse_arguments(arguments(&["pipewireao-gui", option, "views.yaml"])),
                Err(ParseOutcome::Error(_))
            ));
        }
    }

    #[test]
    fn rejects_missing_duplicate_empty_and_overlong_remote_names() {
        for values in [
            vec!["pipewireao-gui", "--pipewire-remote"],
            vec![
                "pipewireao-gui",
                "--pipewire-remote",
                "--view-config",
                "views.yaml",
            ],
            vec!["pipewireao-gui", "--pipewire-remote", "--panel-preview"],
            vec![
                "pipewireao-gui",
                "--pipewire-remote",
                "camera",
                "--pipewire-remote",
                "other",
            ],
            vec!["pipewireao-gui", "--pipewire-remote", ""],
            vec!["pipewireao-gui", "--pipewire-remote", "   "],
        ] {
            assert!(matches!(
                parse_arguments(arguments(&values)),
                Err(ParseOutcome::Error(_))
            ));
        }
        let long_name = "x".repeat(4097);
        assert!(matches!(
            parse_arguments([
                OsString::from("gui"),
                OsString::from("--pipewire-remote"),
                OsString::from(long_name)
            ]),
            Err(ParseOutcome::Error(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_non_utf8_remote_names() {
        use std::os::unix::ffi::OsStringExt;
        assert!(matches!(
            parse_arguments([
                OsString::from("gui"),
                OsString::from("--pipewire-remote"),
                OsString::from_vec(vec![0xff]),
            ]),
            Err(ParseOutcome::Error(_))
        ));
    }

    #[test]
    fn example_uses_the_gui_owned_closed_view_registry() {
        let document = parse_and_validate(
            include_str!("../config/operator-views.example.yaml"),
            ConfigLimits::DEFAULT,
        )
        .unwrap();
        assert_eq!(document.views().len(), 6);
    }

    #[test]
    fn distinct_view_ids_can_share_one_configured_source() {
        let document = parse_and_validate(
            r#"
schema_version: 11

view:
- id: "science-image"
  kind: "video_source"
  title: "Science Image"

  source:
    node_name: "science-source"
    media_name: "science-image"

  egui:
    open_on_start: true
    colormap: "grayscale"
    preserve_square_pixels: true

- id: "science-image-detail"
  kind: "video_source"
  title: "Science Image Detail"

  source:
    node_name: "science-source"
    media_name: "science-image"

  egui:
    open_on_start: true
    colormap: "viridis"
    preserve_square_pixels: true
"#,
            ConfigLimits::DEFAULT,
        )
        .unwrap();

        assert_eq!(document.views().len(), 2);
        assert_eq!(document.views()[0].id(), "science-image");
        assert_eq!(document.views()[1].id(), "science-image-detail");
    }

    #[test]
    fn interactive_load_reports_a_missing_file() {
        let path = Path::new("config/operator-views-does-not-exist.yaml");
        assert!(load_file(path).is_err());
    }
}
