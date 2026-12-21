//! Complete parsing and semantic validation of candidate view documents.

use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fmt,
};

use super::model::{
    ConfigLimits, MAX_SESSION_GRAPHS, OPERATOR_VIEW_SCHEMA_VERSION, OperatorViewDocument,
    OperatorViewSpec, PreviewBinding, SourceBinding,
};

/// Deterministic candidate parsing or validation failure.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConfigError {
    /// YAML syntax, type, unknown-key, or unknown-kind failure.
    Decode(String),
    /// Invalid or duplicate instrument parameter declaration.
    InvalidParameter(String),
    /// Invalid, duplicate or excessive correction-loop presentation binding.
    InvalidCorrectionLoop(String),
    /// Unsupported document version.
    UnsupportedSchemaVersion(u16),
    /// Session discovery label is blank, too long, or contains control characters.
    InvalidSessionLabel(String),
    /// A discovery-label override requires an authored session binding.
    MissingSessionBinding,
    /// Exact RTC graph name is blank, too long, or contains control characters.
    InvalidSessionGraph(String),
    /// Session graph query targets are absent or exceed the finite bound.
    InvalidSessionGraphCount {
        /// Observed graph target count.
        actual: usize,
        /// Maximum graph target count.
        maximum: usize,
    },
    /// A session binding repeats the same exact RTC graph name.
    DuplicateSessionGraph(String),
    /// Candidate exceeds the independently configured overlay count.
    TooManyOverlays {
        /// Observed overlay count.
        actual: usize,
        /// Configured maximum.
        maximum: usize,
    },
    /// Two GUI overlay declarations have the same identity.
    DuplicateOverlayId(String),
    /// A pixel view refers to an undeclared overlay.
    UnknownOverlayId(String),
    /// Candidate exceeds the independently configured group count.
    TooManyGroups {
        /// Observed group count.
        actual: usize,
        /// Configured maximum.
        maximum: usize,
    },
    /// Two GUI navigation groups have the same identity.
    DuplicateGroupId(String),
    /// A parent or view refers to an undeclared group.
    UnknownGroupId(String),
    /// Group parents contain a cycle, including a self-parent.
    GroupCycle(String),
    /// Candidate exceeds the configured view count.
    TooManyViews {
        /// Observed view count.
        actual: usize,
        /// Configured maximum.
        maximum: usize,
    },
    /// Two views use the same stable identity.
    DuplicateViewId(String),
    /// Logical identifier is empty, too long, or contains forbidden bytes.
    InvalidIdentifier(String),
    /// Native source name is empty, exceeds its byte bound or contains control characters.
    InvalidSourceName(String),
    /// View title is empty or exceeds the configured bound.
    InvalidTitle(String),
    /// Repeated or excessive raw-statistic display choices.
    InvalidMeasurements(String),
    /// Invalid or unbounded time-series declaration.
    InvalidTimeSeries(String),
    /// Invalid named ndarray plane binding.
    InvalidNdArrayPlane(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidCorrectionLoop(message) => {
                write!(formatter, "invalid correction loop: {message}")
            }
            Self::InvalidNdArrayPlane(message) => {
                write!(formatter, "invalid ndarray plane: {message}")
            }
            Self::InvalidTimeSeries(message) => write!(formatter, "invalid time series: {message}"),
            Self::Decode(message) => write!(formatter, "invalid operator-view YAML: {message}"),
            Self::InvalidParameter(message) => {
                write!(formatter, "invalid parameter binding: {message}")
            }
            Self::UnsupportedSchemaVersion(version) => {
                write!(
                    formatter,
                    "unsupported operator-view schema version {version}"
                )
            }
            Self::InvalidSessionLabel(label) => {
                write!(formatter, "invalid session discovery label {label:?}")
            }
            Self::MissingSessionBinding => {
                write!(
                    formatter,
                    "session label override requires an authored session binding"
                )
            }
            Self::InvalidSessionGraph(graph) => {
                write!(formatter, "invalid session graph name {graph:?}")
            }
            Self::InvalidSessionGraphCount { actual, maximum } => write!(
                formatter,
                "session binding has {actual} graph targets; expected 0 to {maximum}"
            ),
            Self::DuplicateSessionGraph(graph) => {
                write!(formatter, "duplicate session graph name {graph:?}")
            }
            Self::TooManyOverlays { actual, maximum } => write!(
                formatter,
                "{actual} overlays exceed configured maximum {maximum}"
            ),
            Self::DuplicateOverlayId(id) => write!(formatter, "duplicate overlay id {id:?}"),
            Self::UnknownOverlayId(id) => write!(formatter, "unknown overlay id {id:?}"),
            Self::TooManyGroups { actual, maximum } => write!(
                formatter,
                "{actual} groups exceed configured maximum {maximum}"
            ),
            Self::DuplicateGroupId(id) => write!(formatter, "duplicate group id {id:?}"),
            Self::UnknownGroupId(id) => write!(formatter, "unknown group id {id:?}"),
            Self::GroupCycle(id) => write!(formatter, "group parent cycle at {id:?}"),
            Self::TooManyViews { actual, maximum } => {
                write!(
                    formatter,
                    "{actual} views exceed configured maximum {maximum}"
                )
            }
            Self::DuplicateViewId(id) => write!(formatter, "duplicate view id {id:?}"),
            Self::InvalidIdentifier(id) => write!(formatter, "invalid logical identifier {id:?}"),
            Self::InvalidSourceName(name) => {
                write!(formatter, "invalid PipeWire source name {name:?}")
            }
            Self::InvalidTitle(title) => write!(formatter, "invalid view or group title {title:?}"),
            Self::InvalidMeasurements(id) => {
                write!(formatter, "invalid measurement selection for view {id:?}")
            }
        }
    }
}

impl Error for ConfigError {}

/// Parses and completely validates a candidate without changing active state.
pub fn parse_and_validate(
    source: &str,
    limits: ConfigLimits,
) -> Result<OperatorViewDocument, ConfigError> {
    let mut document: OperatorViewDocument =
        serde_yaml_ng::from_str(source).map_err(|error| ConfigError::Decode(error.to_string()))?;
    if !document.colormap_files().is_empty() {
        return Err(ConfigError::Decode(
            "colormap_files require loading with a configuration base directory".into(),
        ));
    }
    document
        .resolve_colormaps(super::ColormapCatalog::default())
        .map_err(ConfigError::Decode)?;
    validate(&document, limits)?;
    Ok(document)
}

/// Parse a complete candidate using exactly its declared palette catalog contents.
/// Resource fetching belongs to the host; this path performs shared validation.
pub fn parse_and_validate_with_colormaps(
    source: &str,
    catalogs: &[String],
    limits: ConfigLimits,
) -> Result<OperatorViewDocument, ConfigError> {
    let mut document: OperatorViewDocument =
        serde_yaml_ng::from_str(source).map_err(|error| ConfigError::Decode(error.to_string()))?;
    if catalogs.len() > 16 || document.colormap_files().len() != catalogs.len() {
        return Err(ConfigError::Decode(
            "Declared colormap catalog count differs from loaded resources".into(),
        ));
    }
    let mut catalog = super::ColormapCatalog::default();
    for contents in catalogs {
        if contents.len() > 1024 * 1024 {
            return Err(ConfigError::Decode("Colormap catalog exceeds 1 MiB".into()));
        }
        catalog.append_yaml(contents).map_err(ConfigError::Decode)?;
    }
    document
        .resolve_colormaps(catalog)
        .map_err(ConfigError::Decode)?;
    validate(&document, limits)?;
    Ok(document)
}

/// Validates an already decoded candidate against finite caller limits.
pub fn validate(document: &OperatorViewDocument, limits: ConfigLimits) -> Result<(), ConfigError> {
    if document.schema_version() != OPERATOR_VIEW_SCHEMA_VERSION {
        return Err(ConfigError::UnsupportedSchemaVersion(
            document.schema_version(),
        ));
    }
    if document.views().len() > limits.max_views.get() {
        return Err(ConfigError::TooManyViews {
            actual: document.views().len(),
            maximum: limits.max_views.get(),
        });
    }

    validate_session(document, limits)?;
    if let Some(instrument) = document.session().and_then(|s| s.instrument.as_deref()) {
        validate_identifier(instrument, limits.max_identifier_bytes.get())?;
    }
    validate_parameters(document)?;
    validate_groups(document, limits)?;
    validate_overlays(document, limits)?;

    let mut ids = BTreeSet::new();
    for view in document.views() {
        validate_identifier(view.id(), limits.max_identifier_bytes.get())?;
        validate_title(view.title(), limits.max_title_bytes.get())?;
        if !ids.insert(view.id()) {
            return Err(ConfigError::DuplicateViewId(view.id().to_owned()));
        }
        validate_view_bindings(view, limits.max_identifier_bytes.get())?;
        if let OperatorViewSpec::NdArray(image) = view
            && let Some(indicator) = image
                .egui
                .as_ref()
                .and_then(|egui| egui.metadata_indicator.as_deref())
        {
            validate_source_binding(&indicator.source, limits.max_identifier_bytes.get())?;
            validate_native_text(
                "indicator schema",
                &indicator.expected_schema,
                limits.max_identifier_bytes.get(),
            )?;
            for label in [&indicator.label, &indicator.zero, &indicator.one] {
                validate_native_text("indicator label", label, limits.max_title_bytes.get())?;
            }
            if indicator.zero.trim() == indicator.one.trim() {
                return Err(ConfigError::Decode(
                    "Indicator labels must be distinct".into(),
                ));
            }
            if image.overlay.is_some() || image.source == indicator.source {
                return Err(ConfigError::Decode("An image metadata indicator requires a separate source and a standalone ndarray view".into()));
            }
        }
        let colormap = match view {
            OperatorViewSpec::VideoSource(view) => view.egui.as_ref().map(|p| &p.colormap),
            OperatorViewSpec::NdArray(view) => view.egui.as_ref().map(|p| &p.colormap),
            OperatorViewSpec::DeformableMirrorActuatorMap(view) => {
                view.egui.as_ref().map(|p| &p.colormap)
            }
            _ => None,
        };
        if let Some(colormap) = colormap
            && document.colormaps().resolve(colormap.id()).is_none()
        {
            return Err(ConfigError::Decode(format!(
                "Unknown colormap {:?}",
                colormap.id()
            )));
        }
        if let OperatorViewSpec::NdArray(array) = view {
            if array.plane_name.is_some() != array.expected_schema.is_some()
                || array
                    .plane_name
                    .as_ref()
                    .is_some_and(|name| !valid_channel_name(name))
                || array.plane_name.is_some() && array.overlay.is_some()
            {
                return Err(ConfigError::InvalidNdArrayPlane(array.id.clone()));
            }
            if let Some(schema) = &array.expected_schema {
                validate_native_text("expected schema", schema, 4096)?;
            }
        }
        if let OperatorViewSpec::TimeSeries(series) = view {
            let invalid =
                |message: &str| ConfigError::InvalidTimeSeries(format!("{}: {message}", series.id));
            if series.is_spectrum()
                && (series.is_xy()
                    || series.indicator().is_some()
                    || series.named_channels().is_some()
                    || series.sample_period_seconds.is_some())
            {
                return Err(invalid(
                    "Spectra use numeric channel indices and the producer's frequency grid",
                ));
            }
            if !(1..=65536).contains(&series.history_capacity) {
                return Err(invalid("history_capacity must be 1 to 65536"));
            }
            if let Some(indicator) = series.indicator() {
                if series.named_channels().is_some()
                    || series.is_xy()
                    || !matches!(series.channels.as_slice(), [channel] if channel.index == 0)
                {
                    return Err(invalid("an indicator requires only channel 0"));
                }
                for label in [&indicator.zero, &indicator.one] {
                    validate_native_text("indicator label", label, limits.max_title_bytes.get())?;
                }
                if indicator.zero.trim() == indicator.one.trim() {
                    return Err(invalid("indicator labels must be distinct"));
                }
            }
            if series.xy_axes.as_ref().is_some_and(|axes| {
                axes.x_range.is_some() != axes.y_range.is_some()
                    || [axes.x_range, axes.y_range]
                        .into_iter()
                        .flatten()
                        .any(|range| {
                            !range.iter().all(|value| value.is_finite())
                                || range[0] >= range[1]
                                || !(range[1] - range[0]).is_finite()
                        })
            }) {
                return Err(invalid(
                    "X/Y ranges must be two finite ordered min/max pairs",
                ));
            }
            if let Some(names) = series.named_channels() {
                if series.channel_names.is_some() && series.xy_channels.is_some()
                    || !series.channels.is_empty()
                    || series.xy_axes.is_some()
                    || !series.units.is_empty()
                {
                    return Err(invalid(
                        "named channels cannot contain numeric channels, raw axes or units",
                    ));
                }
                if names.is_empty()
                    || names.len() > 64
                    || names.iter().any(|name| !valid_channel_name(name))
                    || names.iter().collect::<BTreeSet<_>>().len() != names.len()
                {
                    return Err(invalid(
                        "declare 1 to 64 distinct valid source channel names",
                    ));
                }
                if series.xy_equal_axes.is_some() && series.xy_channels.is_none() {
                    return Err(invalid("xy_equal_axes requires named xy_channels"));
                }
            } else if series.channels.is_empty() || series.channels.len() > 64 {
                return Err(invalid("declare 1 to 64 channels"));
            } else if series.xy_equal_axes.is_some() {
                return Err(invalid("raw X/Y views declare equal_axes inside xy_axes"));
            }
            let mut indices = BTreeSet::new();
            for channel in &series.channels {
                if channel.index > 65535 || !indices.insert(channel.index) {
                    return Err(invalid(
                        "channel indices must be distinct and at most 65535",
                    ));
                }
                validate_native_text(
                    "channel title",
                    &channel.title,
                    limits.max_title_bytes.get(),
                )?;
            }
            if let Some(axes) = &series.xy_axes {
                if axes.x_index == axes.y_index
                    || !indices.contains(&axes.x_index)
                    || !indices.contains(&axes.y_index)
                {
                    return Err(invalid(
                        "X/Y indices must be distinct declared channel indices",
                    ));
                }
                for text in [
                    &axes.x_axis_title,
                    &axes.y_axis_title,
                    &axes.x_units,
                    &axes.y_units,
                ] {
                    validate_native_text(
                        "X/Y axis label or units",
                        text,
                        limits.max_title_bytes.get(),
                    )?;
                }
            }
            for text in [&series.y_axis_title, &series.time_axis_title]
                .into_iter()
                .chain(
                    (series.named_channels().is_none() && series.indicator().is_none())
                        .then_some(&series.units),
                )
            {
                validate_native_text("axis label or units", text, limits.max_title_bytes.get())?;
            }
            validate_native_text("expected schema", &series.expected_schema, 256)?;
            if series
                .sample_period_seconds
                .is_some_and(|period| !period.is_finite() || period <= 0.0)
            {
                return Err(invalid("sample_period_seconds must be positive and finite"));
            }
        }
        if let OperatorViewSpec::NodeProperties(view) = view {
            for property in view.properties.iter().chain(&view.settings_properties) {
                validate_native_text(
                    "property title",
                    &property.title,
                    limits.max_title_bytes.get(),
                )?;
            }
        }
        let measurements = match view {
            OperatorViewSpec::VideoSource(view) => {
                view.egui.as_ref().map(|defaults| &defaults.measurements)
            }
            OperatorViewSpec::NdArray(view) => {
                view.egui.as_ref().map(|defaults| &defaults.measurements)
            }
            _ => None,
        };
        if let Some(measurements) = measurements {
            let selected = &measurements.selected;
            if selected.len() > crate::array_display::RegionStatistic::ALL.len()
                || selected
                    .iter()
                    .enumerate()
                    .any(|(index, statistic)| selected[..index].contains(statistic))
            {
                return Err(ConfigError::InvalidMeasurements(view.id().into()));
            }
        }
        if let Some(overlay) = view.overlay() {
            validate_identifier(overlay, limits.max_identifier_bytes.get())?;
            if !document
                .overlays()
                .iter()
                .any(|candidate| candidate.id() == overlay)
            {
                return Err(ConfigError::UnknownOverlayId(overlay.to_owned()));
            }
        }
        if let Some(group) = view.group() {
            validate_identifier(group, limits.max_identifier_bytes.get())?;
            if !document
                .groups()
                .iter()
                .any(|candidate| candidate.id == group)
            {
                return Err(ConfigError::UnknownGroupId(group.to_owned()));
            }
        }
    }
    let mut names = BTreeSet::new();
    if document.layout_presets().len() > limits.max_views.get() {
        return Err(ConfigError::Decode("Too many layout presets".into()));
    }
    for preset in document.layout_presets() {
        validate_title(&preset.name, limits.max_title_bytes.get())?;
        if preset.name.trim() != preset.name
            || preset.name.chars().any(char::is_control)
            || !names.insert(&preset.name)
        {
            return Err(ConfigError::Decode(format!(
                "Invalid or duplicate layout preset name {:?}",
                preset.name
            )));
        }
        let mut panels = BTreeSet::new();
        if preset.views.is_empty()
            || preset
                .views
                .iter()
                .any(|view| !ids.contains(view.as_str()) || !panels.insert(view))
        {
            return Err(ConfigError::Decode(format!(
                "Layout preset {:?} requires distinct, declared views",
                preset.name
            )));
        }
    }
    Ok(())
}

fn validate_parameters(document: &OperatorViewDocument) -> Result<(), ConfigError> {
    if document.parameters().len() > 64 {
        return Err(ConfigError::InvalidParameter("More than 64 targets".into()));
    }
    let mut targets = BTreeSet::new();
    for view in document.views() {
        if let OperatorViewSpec::DeformableMirrorActuatorMap(view) = view
            && view.instrument.is_some()
        {
            let Some(session) = document.session() else {
                return Err(ConfigError::InvalidParameter(
                    "Instrument views require a native session".into(),
                ));
            };
            if let Some(binding) = view
                .instrument_bindings
                .as_deref()
                .and_then(|b| b.native_shape_control.as_ref())
                && !session.graphs.contains(&binding.parameter.graph)
            {
                return Err(ConfigError::InvalidParameter(
                    "Target graph is not declared in session.graphs".into(),
                ));
            }
        }
        if let OperatorViewSpec::DeformableMirrorActuatorMap(view) = view
            && let Some(control) = &view.native_shape_control
            && !document
                .session()
                .is_some_and(|session| session.graphs.contains(&control.parameter.graph))
        {
            return Err(ConfigError::InvalidParameter(
                "Target graph is not declared in session.graphs".into(),
            ));
        }
    }
    for parameter in document.parameters() {
        parameter
            .validate()
            .map_err(ConfigError::InvalidParameter)?;
        if !document
            .session()
            .is_some_and(|session| session.graphs.contains(&parameter.graph))
        {
            return Err(ConfigError::InvalidParameter(
                "Target graph is not declared in session.graphs".into(),
            ));
        }
        if !targets.insert((&parameter.graph, &parameter.parameter)) {
            return Err(ConfigError::InvalidParameter("Duplicate target".into()));
        }
    }
    Ok(())
}

fn validate_session(
    document: &OperatorViewDocument,
    limits: ConfigLimits,
) -> Result<(), ConfigError> {
    let Some(session) = document.session() else {
        return Ok(());
    };
    if session.label.trim().is_empty()
        || session.label.len() > limits.max_title_bytes.get()
        || session.label.chars().any(char::is_control)
    {
        return Err(ConfigError::InvalidSessionLabel(session.label.clone()));
    }
    if session.graphs.len() > MAX_SESSION_GRAPHS {
        return Err(ConfigError::InvalidSessionGraphCount {
            actual: session.graphs.len(),
            maximum: MAX_SESSION_GRAPHS,
        });
    }
    let mut graphs = BTreeSet::new();
    for graph in &session.graphs {
        if graph.trim().is_empty()
            || graph.len() > limits.max_identifier_bytes.get()
            || graph.chars().any(char::is_control)
        {
            return Err(ConfigError::InvalidSessionGraph(graph.clone()));
        }
        if !graphs.insert(graph) {
            return Err(ConfigError::DuplicateSessionGraph(graph.clone()));
        }
    }
    if session.correction_loops.len() > limits.max_views.get() {
        return Err(ConfigError::InvalidCorrectionLoop(
            "Too many bindings".into(),
        ));
    }
    let mut ids = BTreeSet::new();
    let mut targets = BTreeSet::new();
    for binding in &session.correction_loops {
        validate_identifier(&binding.id, limits.max_identifier_bytes.get())?;
        validate_title(&binding.title, limits.max_title_bytes.get())?;
        let qualified = binding
            .property
            .split_once(':')
            .is_some_and(|(node, property)| {
                [node, property].iter().all(|part| {
                    !part.trim().is_empty()
                        && !part.contains(':')
                        && !part.chars().any(char::is_control)
                })
            });
        if !ids.insert(&binding.id)
            || !targets.insert((&binding.graph, &binding.property))
            || !graphs.contains(&binding.graph)
            || binding.property.len() > limits.max_identifier_bytes.get()
            || !qualified
        {
            return Err(ConfigError::InvalidCorrectionLoop(binding.id.clone()));
        }
    }
    Ok(())
}

fn validate_overlays(
    document: &OperatorViewDocument,
    limits: ConfigLimits,
) -> Result<(), ConfigError> {
    if document.overlays().len() > limits.max_views.get() {
        return Err(ConfigError::TooManyOverlays {
            actual: document.overlays().len(),
            maximum: limits.max_views.get(),
        });
    }
    let mut ids = BTreeSet::new();
    for overlay in document.overlays() {
        validate_identifier(overlay.id(), limits.max_identifier_bytes.get())?;
        if !ids.insert(overlay.id()) {
            return Err(ConfigError::DuplicateOverlayId(overlay.id().to_owned()));
        }
        if let super::model::OverlaySpec::ShackHartmannWavefrontSensor(spec) = overlay {
            if let Some(instrument) = &spec.instrument {
                validate_identifier(instrument, limits.max_identifier_bytes.get())?;
                if spec.native_layout.is_some() || spec.bindings_present() {
                    return Err(ConfigError::Decode(
                        "Instrument overlay references cannot contain inline or preview geometry"
                            .into(),
                    ));
                }
                if document.session().is_none() {
                    return Err(ConfigError::Decode(
                        "Instrument overlays require a native session binding".into(),
                    ));
                }
            }
            let bindings = [&spec.layout, &spec.slopes, &spec.flux, &spec.validity];
            validate_product_definition(
                spec.native_layout.is_some() || spec.instrument.is_some(),
                bindings.map(Option::is_some),
            )?;
            if let Some(products) = &spec.native_products {
                if products.frame_association
                    != super::model::NativeFrameAssociation::SpaHeaderSequence
                {
                    return Err(ConfigError::Decode(
                        "Native SHWFS products require spa_header_sequence association".into(),
                    ));
                }
                if spec.native_layout.is_none() && spec.instrument.is_none() {
                    return Err(ConfigError::Decode(
                        "Native SHWFS products require native_layout".into(),
                    ));
                }
                validate_identifier(&products.source_group, limits.max_identifier_bytes.get())?;
                validate_native_text("slope_units", &products.slope_units, 4096)?;
                validate_native_text("flux_units", &products.flux_units, 4096)?;
                if products
                    .slope_to_image
                    .iter()
                    .any(|scale| !scale.is_finite() || *scale == 0.0)
                    || !products.flux_display_scale.is_finite()
                    || products.flux_display_scale <= 0.0
                {
                    return Err(ConfigError::Decode("Native SHWFS display conversions must be finite and nonzero (flux positive)".into()));
                }
                if products.summary.as_ref().is_some_and(|summary| {
                    summary.expected_schema != crate::schemas::SHACK_HARTMANN_SUMMARY_V1
                }) {
                    return Err(ConfigError::Decode(format!(
                        "Native SHWFS summary requires {}",
                        crate::schemas::SHACK_HARTMANN_SUMMARY_V1
                    )));
                }
                let mut sources = BTreeSet::new();
                for product in [&products.slopes, &products.flux, &products.validity]
                    .into_iter()
                    .chain(products.summary.as_ref())
                {
                    validate_source_binding(&product.source, limits.max_identifier_bytes.get())?;
                    validate_native_text(
                        "expected_schema",
                        &product.expected_schema,
                        limits.max_identifier_bytes.get(),
                    )?;
                    if !sources.insert((&product.source.node_name, &product.source.media_name)) {
                        return Err(ConfigError::Decode(
                            "Native SHWFS products must select distinct sources".into(),
                        ));
                    }
                }
            }
            if let Some(layout) = &spec.native_layout {
                validate_shack_hartmann_layout(layout, limits.max_identifier_bytes.get())?;
            }
        }
        if let super::model::OverlaySpec::PyramidWavefrontSensor(spec) = overlay {
            if let Some(instrument) = &spec.instrument {
                validate_identifier(instrument, limits.max_identifier_bytes.get())?;
                if spec.native_layout.is_some() || spec.regions.is_some() || spec.flux.is_some() {
                    return Err(ConfigError::Decode(
                        "Instrument overlay references cannot contain inline or preview geometry"
                            .into(),
                    ));
                }
                if document.session().is_none() {
                    return Err(ConfigError::Decode(
                        "Instrument overlays require a native session binding".into(),
                    ));
                }
            }
            validate_product_definition(
                spec.native_layout.is_some() || spec.instrument.is_some(),
                [spec.regions.is_some(), spec.flux.is_some()],
            )?;
            if let Some(layout) = &spec.native_layout {
                validate_pyramid_layout(layout, limits.max_identifier_bytes.get())?;
            }
            if let Some(flux) = &spec.native_flux {
                if (spec.native_layout.is_none() && spec.instrument.is_none())
                    || flux.expected_schema != crate::schemas::PYRAMID_PUPIL_FLUX_ADU_F64_V1
                    || !matches!(
                        flux.units.as_str(),
                        "ADC counts" | crate::units::ADU_PER_EXPOSURE
                    )
                {
                    return Err(ConfigError::Decode("Native pyramid flux requires native geometry, the four-pupil F64 schema and ADU per exposure".into()));
                }
                validate_source_binding(&flux.source, limits.max_identifier_bytes.get())?;
            }
        }
        for binding in overlay.bindings() {
            validate_preview_binding(binding, limits.max_identifier_bytes.get())?;
        }
    }
    Ok(())
}

fn validate_groups(
    document: &OperatorViewDocument,
    limits: ConfigLimits,
) -> Result<(), ConfigError> {
    if document.groups().len() > limits.max_views.get() {
        return Err(ConfigError::TooManyGroups {
            actual: document.groups().len(),
            maximum: limits.max_views.get(),
        });
    }
    let mut groups = BTreeMap::new();
    for group in document.groups() {
        validate_identifier(&group.id, limits.max_identifier_bytes.get())?;
        validate_title(&group.title, limits.max_title_bytes.get())?;
        if let Some(parent) = &group.parent {
            validate_identifier(parent, limits.max_identifier_bytes.get())?;
        }
        if groups.insert(group.id.as_str(), group).is_some() {
            return Err(ConfigError::DuplicateGroupId(group.id.clone()));
        }
    }
    // Resolve after collecting all declarations so forward parents are valid.
    for group in document.groups() {
        if let Some(parent) = &group.parent
            && !groups.contains_key(parent.as_str())
        {
            return Err(ConfigError::UnknownGroupId(parent.clone()));
        }
    }
    // Iterative walks avoid recursion depth depending on candidate input.
    let mut completed = BTreeSet::new();
    for group in document.groups() {
        let mut path = BTreeSet::new();
        let mut current = Some(group.id.as_str());
        while let Some(id) = current {
            if completed.contains(id) {
                break;
            }
            if !path.insert(id) {
                return Err(ConfigError::GroupCycle(id.to_owned()));
            }
            current = groups[id].parent.as_deref();
        }
        completed.extend(path);
    }
    Ok(())
}

fn validate_view_bindings(
    view: &OperatorViewSpec,
    maximum_identifier_bytes: usize,
) -> Result<(), ConfigError> {
    match view {
        OperatorViewSpec::VideoSource(view) => {
            validate_source_binding(&view.source, maximum_identifier_bytes)
        }
        OperatorViewSpec::NdArray(view) => {
            if (view.source.trigger_state.is_some() || view.source.optical_classification.is_some())
                && view.overlay.is_some()
            {
                return Err(ConfigError::Decode("trigger_state and optical_classification select standalone ndarray exposures; overlays require coherent unfiltered inputs".into()));
            }
            if matches!(
                view.source.optical_classification,
                Some(
                    super::model::OpticalClassification::Absent
                        | super::model::OpticalClassification::Mixed
                )
            ) {
                return Err(ConfigError::Decode(
                    "optical_classification selects only fringed or unfringed exposures".into(),
                ));
            }
            if let Some(spec) = view.egui.as_ref().and_then(|e| e.focal_plane.as_ref()) {
                let [rows, columns] = spec.detector_shape;
                let predictions = &spec.predicted_xy;
                let same = |a: &SourceBinding, b: &SourceBinding| {
                    a.node_name == b.node_name && a.media_name == b.media_name
                };
                validate_native_text(
                    "detector schema",
                    &spec.detector_schema,
                    maximum_identifier_bytes,
                )?;
                validate_source_binding(&spec.spots, maximum_identifier_bytes)?;
                if let Some(fit) = &spec.registration {
                    validate_source_binding(fit, maximum_identifier_bytes)?;
                    if same(fit, &view.source) || same(fit, &spec.spots) {
                        return Err(ConfigError::Decode(
                            "Focal-plane registration needs a separate source".into(),
                        ));
                    }
                }
                if view.overlay.is_some()
                    || view.plane_name.is_some()
                    || same(&view.source, &spec.spots)
                    || rows == 0
                    || columns == 0
                    || predictions.len() > super::FocalPlane::MAX_SPOTS
                    || (spec.kind == super::SpotKind::SatelliteOrders
                        && !predictions.len().is_multiple_of(4))
                    || predictions.iter().any(|&xy| !spec.contains(xy))
                    || spec
                        .aperture_px
                        .is_some_and(|r| !(0.0 < r && r <= f64::from(rows.min(columns)) / 2.0))
                {
                    return Err(ConfigError::Decode(
                        "Invalid focal-plane detector, spot source or aperture geometry".into(),
                    ));
                }
            }
            if let Some(outline) = view
                .egui
                .as_ref()
                .and_then(|egui| egui.pixel_outline.as_ref())
            {
                let [width, height] = outline.dimensions;
                if outline.label.trim().is_empty()
                    || outline.label.len() > 128
                    || width == 0
                    || height == 0
                    || !(3..=2048).contains(&outline.vertices.len())
                    || outline
                        .vertices
                        .iter()
                        .any(|&[x, y]| x > width || y > height)
                    || outline.vertices.windows(2).any(|edge| edge[0] == edge[1])
                    || outline.vertices.first() == outline.vertices.last()
                {
                    return Err(ConfigError::Decode(
                        "Invalid pixel outline dimensions, label or vertices".into(),
                    ));
                }
            }
            validate_source_names(&view.source, maximum_identifier_bytes)
        }
        OperatorViewSpec::TimeSeries(view) => {
            validate_source_binding(&view.source, maximum_identifier_bytes)
        }
        OperatorViewSpec::DeformableMirrorActuatorMap(view) => {
            if let Some(component) = &view.instrument {
                validate_identifier(component, maximum_identifier_bytes)?;
                if view.native_demanded.is_some()
                    || view.native_applied.is_some()
                    || view.native_residual.is_some()
                    || view.native_engineering_offset.is_some()
                    || view.native_shape_control.is_some()
                    || view.native_feedback.is_some()
                    || view.layout.is_some()
                    || view.demanded.is_some()
                    || view.applied.is_some()
                    || view.engineering_offset.is_some()
                {
                    return Err(ConfigError::Decode("Instrument references cannot contain inline scientific metadata or preview products".into()));
                }
                let bindings = view
                    .instrument_bindings
                    .as_deref()
                    .ok_or_else(|| ConfigError::Decode("Instrument bindings are absent".into()))?;
                if bindings.native_demanded.is_none()
                    && bindings.native_applied.is_none()
                    && bindings.native_engineering_offset.is_none()
                    && bindings.native_residual.is_none()
                {
                    return Err(ConfigError::Decode(
                        "Instrument DM view requires a native product".into(),
                    ));
                }
                for product in [
                    &bindings.native_demanded,
                    &bindings.native_applied,
                    &bindings.native_engineering_offset,
                    &bindings.native_residual,
                ]
                .into_iter()
                .flatten()
                {
                    validate_source_binding(&product.source, maximum_identifier_bytes)?;
                    validate_native_text(
                        "expected_schema",
                        &product.expected_schema,
                        maximum_identifier_bytes,
                    )?;
                    validate_native_text("units", &product.units, 128)?;
                }
                if let Some(binding) = &bindings.native_shape_control {
                    binding.parameter.validate().map_err(ConfigError::Decode)?;
                    if bindings.native_demanded.is_none()
                        || bindings.native_engineering_offset.is_none()
                    {
                        return Err(ConfigError::Decode("Instrument shape control requires demanded and engineering offset products".into()));
                    }
                }
                if let Some(feedback) = &bindings.native_feedback {
                    if bindings.native_demanded.is_none() {
                        return Err(ConfigError::Decode(
                            "Native feedback requires demanded".into(),
                        ));
                    }
                    validate_native_text("units", &feedback.units, 128)?;
                    for product in [&feedback.correction_role, &feedback.constraint_feedback] {
                        validate_source_binding(&product.source, maximum_identifier_bytes)?;
                        validate_native_text(
                            "expected_schema",
                            &product.expected_schema,
                            maximum_identifier_bytes,
                        )?;
                    }
                }
                return Ok(());
            }
            let bindings = [
                &view.layout,
                &view.demanded,
                &view.applied,
                &view.engineering_offset,
            ];
            validate_product_definition(
                view.native_demanded.is_some()
                    || view.native_applied.is_some()
                    || view.native_engineering_offset.is_some()
                    || view.native_residual.is_some(),
                bindings.map(Option::is_some),
            )?;
            for native in [
                &view.native_demanded,
                &view.native_applied,
                &view.native_engineering_offset,
                &view.native_residual,
            ]
            .into_iter()
            .flatten()
            {
                validate_source_binding(&native.source, maximum_identifier_bytes)?;
                validate_native_text(
                    "expected_schema",
                    &native.expected_schema,
                    maximum_identifier_bytes,
                )?;
                validate_native_text("units", &native.units, 128)?;
            }
            if let Some(feedback) = &view.native_feedback {
                let demanded = view.native_demanded.as_ref().ok_or_else(|| {
                    ConfigError::Decode("Native feedback requires native_demanded".into())
                })?;
                if feedback.units != demanded.units {
                    return Err(ConfigError::Decode(
                        "Native feedback must use demanded units".into(),
                    ));
                }
                for product in [&feedback.correction_role, &feedback.constraint_feedback] {
                    validate_source_binding(&product.source, maximum_identifier_bytes)?;
                    validate_native_text(
                        "expected_schema",
                        &product.expected_schema,
                        maximum_identifier_bytes,
                    )?;
                }
                if feedback.correction_role.source == feedback.constraint_feedback.source
                    || feedback.correction_role.source == demanded.source
                    || feedback.constraint_feedback.source == demanded.source
                {
                    return Err(ConfigError::Decode(
                        "Native feedback selectors must identify distinct owner sources".into(),
                    ));
                }
                let super::model::NativeDeformableMirrorLimiter::Amplitude { lower, upper } =
                    &feedback.limiter;
                let count = demanded.layout.command_positions().len();
                if lower.len() != count
                    || upper.len() != count
                    || lower.iter().zip(upper).any(|(lower, upper)| {
                        !lower.is_finite() || !upper.is_finite() || lower >= upper
                    })
                {
                    return Err(ConfigError::Decode("Native amplitude bounds must contain finite lower < upper values for every commanded actuator".into()));
                }
            }
            if let Some(control) = &view.native_shape_control {
                let demanded = view.native_demanded.as_ref().ok_or_else(|| {
                    ConfigError::Decode("Native shape control requires native_demanded".into())
                })?;
                let offset = view.native_engineering_offset.as_ref().ok_or_else(|| {
                    ConfigError::Decode(
                        "Native shape control requires native_engineering_offset".into(),
                    )
                })?;
                if offset.expected_schema != control.parameter.schema {
                    return Err(ConfigError::Decode(
                        "Native offset observation schema must match the shape-control parameter"
                            .into(),
                    ));
                }
                if offset.layout != demanded.layout || offset.units != demanded.units {
                    return Err(ConfigError::Decode(
                        "Native shape-control offset must declare identical owner layout and units"
                            .into(),
                    ));
                }
                if view
                    .native_applied
                    .as_ref()
                    .is_some_and(|applied| applied.layout != demanded.layout)
                {
                    return Err(ConfigError::Decode(
                        "Native Applied must use the shape-control command layout".into(),
                    ));
                }
                control
                    .validate(demanded.layout.command_positions().len(), &demanded.units)
                    .map_err(ConfigError::Decode)?;
            }
            for binding in bindings.into_iter().flatten() {
                validate_preview_binding(binding, maximum_identifier_bytes)?;
            }
            Ok(())
        }
        OperatorViewSpec::NodeProperties(view) => {
            validate_source_binding(&view.source, maximum_identifier_bytes)?;
            if view.properties.is_empty()
                || view.properties.len() + view.settings_properties.len()
                    > super::model::MAX_NODE_PROPERTIES
            {
                return Err(ConfigError::Decode(
                    "node_properties requires main properties and at most 64 total properties"
                        .into(),
                ));
            }
            let mut names = BTreeSet::new();
            for property in view.properties.iter().chain(&view.settings_properties) {
                validate_native_text("property name", &property.name, maximum_identifier_bytes)?;
                if !names.insert(&property.name) {
                    return Err(ConfigError::Decode(format!(
                        "duplicate node property {:?}",
                        property.name
                    )));
                }
                if let Some(units) = &property.units {
                    validate_native_text("property units", units, 128)?;
                }
            }
            Ok(())
        }
        OperatorViewSpec::ComponentStatus(view) => {
            validate_identifier(&view.component, maximum_identifier_bytes)
        }
    }
}

fn validate_preview_binding(
    binding: &PreviewBinding,
    maximum_identifier_bytes: usize,
) -> Result<(), ConfigError> {
    validate_identifier(&binding.component, maximum_identifier_bytes)?;
    validate_identifier(&binding.product, maximum_identifier_bytes)
}

fn validate_source_binding(
    binding: &SourceBinding,
    maximum_bytes: usize,
) -> Result<(), ConfigError> {
    if binding.trigger_state.is_some() || binding.optical_classification.is_some() {
        return Err(ConfigError::Decode(
            "trigger_state and optical_classification are supported only by standalone ndarray views".into(),
        ));
    }
    validate_source_names(binding, maximum_bytes)
}

fn validate_source_names(binding: &SourceBinding, maximum_bytes: usize) -> Result<(), ConfigError> {
    for name in [&binding.node_name, &binding.media_name] {
        if name.trim().is_empty()
            || name.len() > maximum_bytes
            || name.chars().any(char::is_control)
        {
            return Err(ConfigError::InvalidSourceName(name.clone()));
        }
    }
    Ok(())
}

fn validate_identifier(value: &str, maximum_bytes: usize) -> Result<(), ConfigError> {
    let valid = !value.is_empty()
        && value.len() <= maximum_bytes
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'));
    if valid {
        Ok(())
    } else {
        Err(ConfigError::InvalidIdentifier(value.to_owned()))
    }
}

fn validate_title(value: &str, maximum_bytes: usize) -> Result<(), ConfigError> {
    if !value.trim().is_empty() && value.len() <= maximum_bytes {
        Ok(())
    } else {
        Err(ConfigError::InvalidTitle(value.to_owned()))
    }
}

fn validate_product_definition<const N: usize>(
    native: bool,
    preview: [bool; N],
) -> Result<(), ConfigError> {
    if (native && preview.iter().any(|present| *present))
        || (!native && !preview.iter().all(|present| *present))
    {
        return Err(ConfigError::Decode(
            "Select either native geometry/product or all preview bindings".into(),
        ));
    }
    Ok(())
}

fn validate_native_text(field: &str, value: &str, maximum_bytes: usize) -> Result<(), ConfigError> {
    if value.trim().is_empty() || value.len() > maximum_bytes || value.chars().any(char::is_control)
    {
        return Err(ConfigError::Decode(format!(
            "Native {field} must contain 1–{maximum_bytes} bytes of nonempty text without control characters"
        )));
    }
    Ok(())
}

pub(super) fn validate_pyramid_layout(
    layout: &super::NativePyramidLayout,
    maximum_identifier_bytes: usize,
) -> Result<(), ConfigError> {
    validate_native_text(
        "expected_schema",
        &layout.expected_schema,
        maximum_identifier_bytes,
    )?;
    if layout
        .detector_shape
        .into_iter()
        .chain(layout.pupil_shape)
        .any(|n| n == 0 || n > 4096)
    {
        return Err(ConfigError::Decode(
            "Native pyramid geometry exceeds finite bounds".into(),
        ));
    }
    for (index, origin) in layout.pupil_origins.iter().enumerate() {
        if origin
            .iter()
            .zip(layout.pupil_shape)
            .zip(layout.detector_shape)
            .any(|((&o, n), bound)| o.checked_add(n).is_none_or(|end| end > bound))
            || layout.pupil_origins[..index].iter().any(|other| {
                (0..2).all(|axis| {
                    u64::from(origin[axis])
                        < u64::from(other[axis]) + u64::from(layout.pupil_shape[axis])
                        && u64::from(other[axis])
                            < u64::from(origin[axis]) + u64::from(layout.pupil_shape[axis])
                })
            })
        {
            return Err(ConfigError::Decode(
                "Native pyramid pupils overlap or exceed the detector".into(),
            ));
        }
    }
    Ok(())
}

pub(super) fn validate_shack_hartmann_layout(
    layout: &super::NativeShackHartmannLayout,
    maximum_identifier_bytes: usize,
) -> Result<(), ConfigError> {
    validate_native_text(
        "expected_schema",
        &layout.expected_schema,
        maximum_identifier_bytes,
    )?;
    if layout
        .detector_shape
        .into_iter()
        .chain(layout.subaperture_shape)
        .any(|n| n == 0 || n > 4096)
        || layout.subaperture_origins.is_empty()
        || layout.subaperture_origins.len() > 4096
    {
        return Err(ConfigError::Decode(
            "Native SHWFS geometry exceeds finite bounds".into(),
        ));
    }
    let mut occupied = BTreeSet::new();
    for origin in &layout.subaperture_origins {
        if !occupied.insert(*origin)
            || origin
                .iter()
                .zip(layout.subaperture_shape)
                .zip(layout.detector_shape)
                .any(|((&o, n), bound)| o.checked_add(n).is_none_or(|end| end > bound))
        {
            return Err(ConfigError::Decode(
                "Native SHWFS origins repeat or exceed the detector".into(),
            ));
        }
    }
    Ok(())
}

/// Load a complete YAML candidate and its relative palette catalogs before admission.
#[cfg(not(target_arch = "wasm32"))]
pub fn load_and_validate(
    path: &std::path::Path,
    limits: ConfigLimits,
) -> Result<OperatorViewDocument, ConfigError> {
    let contents = std::fs::read_to_string(path).map_err(|e| ConfigError::Decode(e.to_string()))?;
    parse_and_validate_at(
        &contents,
        path.parent().unwrap_or_else(|| std::path::Path::new(".")),
        limits,
    )
}

/// Parse a complete YAML candidate with catalog paths relative to an explicit base directory.
#[cfg(not(target_arch = "wasm32"))]
pub fn parse_and_validate_at(
    source: &str,
    base_directory: &std::path::Path,
    limits: ConfigLimits,
) -> Result<OperatorViewDocument, ConfigError> {
    let mut document: OperatorViewDocument =
        serde_yaml_ng::from_str(source).map_err(|e| ConfigError::Decode(e.to_string()))?;
    if document.colormap_files().len() > 16 {
        return Err(ConfigError::Decode(
            "At most 16 colormap_files are allowed".into(),
        ));
    }
    let mut catalog = super::ColormapCatalog::default();
    for file in document.colormap_files() {
        if file.is_empty() || file.len() > 4096 {
            return Err(ConfigError::Decode("Invalid colormap file path".into()));
        }
        let palette_path = base_directory.join(file);
        use std::io::Read;
        let mut contents = String::new();
        std::fs::File::open(&palette_path)
            .and_then(|file| file.take(1024 * 1024 + 1).read_to_string(&mut contents))
            .map_err(|e| ConfigError::Decode(format!("{}: {e}", palette_path.display())))?;
        catalog
            .append_yaml(&contents)
            .map_err(|e| ConfigError::Decode(format!("{}: {e}", palette_path.display())))?;
    }
    document
        .resolve_colormaps(catalog)
        .map_err(ConfigError::Decode)?;
    validate(&document, limits)?;
    Ok(document)
}

fn valid_channel_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name.as_bytes()[0].is_ascii_lowercase()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}
