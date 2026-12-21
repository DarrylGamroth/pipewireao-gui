//! Shared WFS selection, measurements and optional matched detector pixels.

use crate::array_display::ScalarFrame;
use crate::view_panel::{MeterLevel, ShackHartmannMeters, shack_hartmann::input::SensorStatistics};

use crate::{
    client::{
        ClientIntent, ClientSnapshot, NdArrayFrameSnapshot, ObservationId, ObservationKind,
        SHACK_HARTMANN_PRODUCT_ROLES, ViewBinding,
    },
    operator_view::{
        NativePyramidFlux, NativePyramidLayout, NativeShackHartmannLayout,
        NativeShackHartmannProducts, OverlaySpec, SourceBinding,
    },
};

/// One SHWFS subaperture in the order declared by the instrument.
#[derive(Clone, Copy, Debug)]
pub struct SubapertureMeasurement {
    pub slope: Option<[f32; 2]>,
    pub flux: Option<f32>,
    pub valid: bool,
}

/// Values from one acquisition. Pyramid flux is in the declared pupil order.
pub enum WfsSamples {
    Subapertures(Vec<SubapertureMeasurement>),
    Pupils([f64; 4]),
}

/// RGB color for a zero-based pupil index in the published order.
/// Shared by detector outlines, history traces and terminal pupil labels.
pub fn pupil_color(index: usize) -> [u8; 3] {
    let [r, g, b, _] = crate::view_panel::time_series::channel_color(index).to_array();
    [r, g, b]
}

/// Each pupil's percentage of the complete observed total, in published order.
/// Missing, negative, non-finite, overflowing or zero totals have no percentages.
pub fn pupil_flux_percentages(values: Option<[f64; 4]>) -> Option<[f64; 4]> {
    let values = values?;
    if !values
        .iter()
        .all(|value| value.is_finite() && *value >= 0.0)
    {
        return None;
    }
    let total: f64 = values.iter().sum();
    (total.is_finite() && total > 0.0).then(|| values.map(|value| value / total * 100.0))
}

enum Products {
    ShackHartmann(NativeShackHartmannLayout, Box<NativeShackHartmannProducts>),
    Pyramid(NativePyramidLayout, NativePyramidFlux),
}

/// The native geometry and product bindings used by a WFS measurement readout.
pub struct WfsReadout {
    products: Products,
    selected: std::cell::Cell<usize>,
}

impl WfsReadout {
    pub fn new(overlay: &OverlaySpec) -> Option<Self> {
        let products = match overlay {
            OverlaySpec::ShackHartmannWavefrontSensor(spec) => {
                Products::ShackHartmann(spec.native_layout.clone()?, spec.native_products.clone()?)
            }
            OverlaySpec::PyramidWavefrontSensor(spec) => {
                Products::Pyramid(spec.native_layout.clone()?, spec.native_flux.clone()?)
            }
        };
        Some(Self {
            products,
            selected: std::cell::Cell::default(),
        })
    }

    /// Zero-based owner index, independent of layer visibility or frame arrival.
    pub fn selected(&self) -> usize {
        self.selected.get()
    }

    pub(crate) fn chart_products(&self) -> Option<&NativeShackHartmannProducts> {
        match &self.products {
            Products::ShackHartmann(_, products) => Some(products),
            _ => None,
        }
    }

    pub fn select(&self, index: usize) {
        self.selected
            .set(index.min(self.origins().len().saturating_sub(1)));
    }

    pub const LABELS: [&'static str; 6] = [
        "Subaperture",
        "Origin",
        "Slope X",
        "Slope Y",
        "Flux",
        "Validity",
    ];

    /// Use native scientific values here. Only the vector glyphs use slope_to_image.
    pub fn compact(&self, sample: Option<&SubapertureMeasurement>) -> [(&'static str, String); 6] {
        let index = self.selected();
        let origin = self
            .origins()
            .get(index)
            .map_or_else(|| "—".into(), |[row, col]| format!("({col}, {row})"));
        let slope = |axis: usize| {
            sample.and_then(|s| s.slope).map_or_else(
                || "—".into(),
                |v| {
                    let pad = if v[axis].is_sign_negative() { "" } else { " " };
                    format!("{pad}{:.5}", v[axis])
                },
            )
        };
        let values = [
            format!("{} / {}", index + 1, self.origins().len()),
            origin,
            slope(0),
            slope(1),
            sample
                .and_then(|s| s.flux)
                .map_or_else(|| "—".into(), |v| format!("{v:.3}")),
            sample
                .map_or("—", |s| if s.valid { "Yes" } else { "No" })
                .into(),
        ];
        let mut values = values.into_iter();
        Self::LABELS.map(|label| (label, values.next().unwrap()))
    }

    /// Zero-based detector row and column for each subaperture or pupil.
    pub fn origins(&self) -> &[[u32; 2]] {
        match &self.products {
            Products::ShackHartmann(layout, _) => &layout.subaperture_origins,
            Products::Pyramid(layout, _) => &layout.pupil_origins,
        }
    }

    pub fn shack_hartmann_layout(&self) -> Option<&NativeShackHartmannLayout> {
        match &self.products {
            Products::ShackHartmann(layout, _) => Some(layout),
            Products::Pyramid(..) => None,
        }
    }

    pub fn slope_display(&self, sample: &SubapertureMeasurement) -> Option<[f32; 2]> {
        let Products::ShackHartmann(_, products) = &self.products else {
            return None;
        };
        super::native::scale_slope(sample.slope?, products.slope_to_image)
    }

    pub fn flux_display(&self, sample: &SubapertureMeasurement) -> Option<f32> {
        let Products::ShackHartmann(_, products) = &self.products else {
            return None;
        };
        let flux = sample.flux? * products.flux_display_scale;
        flux.is_finite().then_some(flux)
    }

    pub fn slope_units(&self) -> Option<&str> {
        match &self.products {
            Products::ShackHartmann(_, products) => {
                Some(crate::units::compact_units(&products.slope_units))
            }
            Products::Pyramid(..) => None,
        }
    }

    pub fn flux_units(&self) -> &str {
        match &self.products {
            Products::ShackHartmann(_, products) => {
                crate::units::compact_units(crate::units::display_units(&products.flux_units))
            }
            Products::Pyramid(..) => crate::units::ADU_PER_EXPOSURE,
        }
    }

    fn bindings(&self) -> impl Iterator<Item = (ViewBinding, &SourceBinding, &str)> {
        let products = match &self.products {
            Products::ShackHartmann(_, products) => {
                let bindings = [&products.slopes, &products.flux, &products.validity];
                std::array::from_fn(|index| {
                    let product = bindings[index];
                    Some((
                        SHACK_HARTMANN_PRODUCT_ROLES[index],
                        &product.source,
                        product.expected_schema.as_str(),
                    ))
                })
            }
            Products::Pyramid(_, product) => [
                Some((
                    ViewBinding::Flux,
                    &product.source,
                    product.expected_schema.as_str(),
                )),
                None,
                None,
            ],
        };
        products.into_iter().flatten()
    }

    /// Status for a geometry-only readout. All product sources must be present
    /// before an acquisition can supply a complete set of measurements.
    pub fn missing_samples_status(&self, snapshot: &ClientSnapshot) -> &'static str {
        if snapshot.connection_status == crate::client::ConnectionStatus::Connected
            && self.bindings().all(|(_, binding, _)| {
                snapshot
                    .resolve_ndarray_source(binding)
                    .is_some_and(|node| node.identity.is_some())
            })
        {
            crate::view_panel::AWAITING_DATA
        } else {
            crate::view_panel::DATA_UNAVAILABLE
        }
    }

    pub fn observe(
        &self,
        snapshot: &ClientSnapshot,
        view_id: &str,
    ) -> impl Iterator<Item = ClientIntent> {
        self.bindings().map(move |(role, binding, _)| {
            Self::observation(snapshot, view_id, role, Some(binding))
        })
    }

    /// Subscribe to a declared summary only alongside its detector.
    pub fn detector_observations(
        &self,
        snapshot: &ClientSnapshot,
        view_id: &str,
        binding: Option<&SourceBinding>,
    ) -> impl Iterator<Item = ClientIntent> {
        let pixels = self.observe_detector(snapshot, view_id, binding);
        let summary = match &self.products {
            Products::ShackHartmann(_, products) => products.summary.as_ref(),
            Products::Pyramid(..) => None,
        }
        .map(|summary| {
            let source = matches!(pixels, ClientIntent::RequestObservation { .. })
                .then_some(&summary.source);
            Self::observation(snapshot, view_id, ViewBinding::Summary, source)
        });
        std::iter::once(pixels).chain(summary)
    }

    pub fn observe_detector(
        &self,
        snapshot: &ClientSnapshot,
        view_id: &str,
        binding: Option<&SourceBinding>,
    ) -> ClientIntent {
        Self::observation(snapshot, view_id, ViewBinding::Source, binding)
    }

    fn observation(
        snapshot: &ClientSnapshot,
        view_id: &str,
        role: ViewBinding,
        binding: Option<&SourceBinding>,
    ) -> ClientIntent {
        let observation = ObservationId::new(view_id, role);
        let kind = ObservationKind::NdArray;
        match binding
            .and_then(|binding| snapshot.resolve_ndarray_source(binding))
            .and_then(|node| node.identity)
        {
            Some(source) => ClientIntent::RequestObservation {
                observation,
                kind,
                source,
            },
            None => ClientIntent::StopObservation { observation, kind },
        }
    }

    /// Pixels must belong to the same admitted acquisition as the readouts.
    pub fn detector<'a>(
        &self,
        snapshot: &'a ClientSnapshot,
        view_id: &str,
        binding: &SourceBinding,
    ) -> Option<WfsDetector<'a>> {
        let layout = self.shack_hartmann_layout()?;
        let group = snapshot.ndarray_observation_group(view_id)?;
        let ([pixels, _, _, _] | [pixels, _, _, _, _]) = group.frames.as_slice() else {
            return None;
        };
        let source = snapshot.resolve_ndarray_source(binding)?.identity?;
        let observation = snapshot.observation(
            &ObservationId::new(view_id, ViewBinding::Source),
            ObservationKind::NdArray,
        )?;
        let summary = group.frames.get(4).and_then(|frame| {
            let Products::ShackHartmann(_, products) = &self.products else {
                return None;
            };
            let binding = products.summary.as_ref()?;
            let current = snapshot.observation(
                &ObservationId::new(view_id, ViewBinding::Summary),
                ObservationKind::NdArray,
            )?;
            if current.state != crate::client::ObservationState::Established
                || frame.source != current.source
                || frame.schema != binding.expected_schema
                || snapshot.resolve_ndarray_source(&binding.source)?.identity != Some(frame.source)
            {
                return None;
            }
            super::native::decode(frame, 3, layout.subaperture_origins.len())?.statistics()
        });
        (observation.source == source
            && observation.state == crate::client::ObservationState::Established
            && pixels.source == source
            && pixels.native_shape == layout.detector_shape
            && super::native::compatible_detector(layout, pixels))
        .then_some(WfsDetector(pixels, summary))
    }

    pub fn hide(&self, view_id: &str) -> impl Iterator<Item = ClientIntent> {
        self.bindings()
            .map(move |(role, _, _)| ClientIntent::StopObservation {
                observation: ObservationId::new(view_id, role),
                kind: ObservationKind::NdArray,
            })
    }

    pub fn samples(&self, snapshot: &ClientSnapshot, view_id: &str) -> Option<WfsSamples> {
        let current = |frame: &NdArrayFrameSnapshot, role, source: &SourceBinding, schema: &str| {
            frame.schema == schema
                && snapshot
                    .resolve_ndarray_source(source)
                    .is_some_and(|node| node.identity == Some(frame.source))
                && snapshot
                    .observation(&ObservationId::new(view_id, role), ObservationKind::NdArray)
                    .is_some_and(|observation| {
                        observation.source == frame.source
                            && observation.state == crate::client::ObservationState::Established
                    })
        };
        match &self.products {
            Products::ShackHartmann(layout, _) => {
                let group = snapshot.ndarray_observation_group(view_id)?;
                // The model admits only complete, sequence-matched groups in
                // canonical role order. Detector and summary are optional.
                let products = match group.frames.as_slice() {
                    [_, _, _] => &group.frames[..],
                    [_, _, _, _] | [_, _, _, _, _] => &group.frames[1..4],
                    _ => return None,
                };
                let [slopes, flux, validity] = products else {
                    return None;
                };
                if !products
                    .iter()
                    .zip(self.bindings())
                    .all(|(frame, (role, source, schema))| current(frame, role, source, schema))
                {
                    return None;
                }
                let count = layout.subaperture_origins.len();
                let slopes = super::native::decode(slopes, 0, count)?;
                let flux = super::native::decode(flux, 1, count)?;
                let validity = super::native::decode(validity, 2, count)?;
                (0..count)
                    .map(|index| {
                        Some(SubapertureMeasurement {
                            slope: slopes.slope(index),
                            flux: flux.flux(index),
                            valid: validity.validity(index)?,
                        })
                    })
                    .collect::<Option<Vec<_>>>()
                    .map(WfsSamples::Subapertures)
            }
            Products::Pyramid(_, product) => {
                let source = snapshot.resolve_ndarray_source(&product.source)?.identity?;
                let frame = snapshot.ndarray_frame(source)?;
                current(
                    frame,
                    ViewBinding::Flux,
                    &product.source,
                    &product.expected_schema,
                )
                .then_some(())?;
                super::pyramid::native::decode_flux(frame, &product.expected_schema)
                    .map(WfsSamples::Pupils)
            }
        }
    }
}

/// A validated rank-two detector frame, in logical detector coordinates.
#[derive(Clone, Copy)]
pub struct WfsDetector<'a>(&'a NdArrayFrameSnapshot, Option<SensorStatistics>);

impl<'a> WfsDetector<'a> {
    /// Ordinary images have no grouped lenslet products. Require the current subscription.
    pub fn scalar(snapshot: &'a ClientSnapshot, id: &str, binding: &SourceBinding) -> Option<Self> {
        let source = snapshot.resolve_ndarray_source(binding)?.identity?;
        let obs = snapshot.observation(
            &ObservationId::new(id, ViewBinding::Source),
            ObservationKind::NdArray,
        )?;
        let f = snapshot.ndarray_frame_for_binding(source, binding)?;
        (snapshot.connection_status == crate::client::ConnectionStatus::Connected
            && obs.source == source
            && obs.state == crate::client::ObservationState::Established
            && f.source == source
            && f.native_rank == 2
            && f.native_shape == [f.rows, f.columns]
            && f.rows > 0
            && f.columns > 0
            && !f.header.is_some_and(|h| h.corrupted)
            && f.validate().is_ok())
        .then_some(Self(f, None))
    }

    pub fn frame(self) -> &'a NdArrayFrameSnapshot {
        self.0
    }

    pub fn integer_pixels(self) -> bool {
        use crate::client::NdArrayElementType::{F32Le, F64Le};
        !matches!(self.0.element_type, F32Le | F64Le)
    }

    pub fn shape(self) -> [u32; 2] {
        [self.0.rows, self.0.columns]
    }
    pub fn image_intent(
        snapshot: &ClientSnapshot,
        id: &str,
        binding: Option<&SourceBinding>,
    ) -> ClientIntent {
        if let Some(spec) = binding
            && let Some(source) = snapshot
                .resolve_ndarray_source(spec)
                .and_then(|n| n.identity)
        {
            let selection = crate::client::NdArraySelection::from_binding(spec);
            if !selection.is_raw() {
                return ClientIntent::RequestSelectedObservation {
                    observation: ObservationId::new(id, ViewBinding::Source),
                    source,
                    selection,
                    port: None,
                };
            }
        }
        WfsReadout::observation(snapshot, id, ViewBinding::Source, binding)
    }
    pub fn saturation_warning(
        self,
        monitor: &mut crate::array_display::DetectorMonitor,
        limit: Option<std::num::NonZeroU16>,
    ) -> Option<String> {
        monitor.warning(self.0, limit)
    }

    /// Display samples use the owner summary from the same observation group.
    pub fn readings(
        self,
        meters: &mut ShackHartmannMeters,
        time: f64,
        id: &str,
    ) -> Option<[(String, Option<MeterLevel>); 4]> {
        let readings = meters.readings(time, self.0, id, self.1);
        self.1.map(|_| readings)
    }

    pub fn source(self) -> crate::client::NodeIdentity {
        self.0.source
    }

    pub fn sample_revision(self) -> u64 {
        self.0.sample_revision
    }

    /// Use the same unbinned, validated pixels and percentiles as the GUI.
    pub fn levels(
        self,
        scale: crate::array_display::Scale,
        percentile: f64,
    ) -> crate::array_display::DisplayLevels {
        crate::array_display::DisplayLevels::automatic(self.0, scale, percentile)
    }

    pub fn value(self, row: u32, column: u32) -> Option<f64> {
        let frame = self.0;
        if row >= frame.rows || column >= frame.columns {
            return None;
        }
        let value = frame.value(row as usize * frame.columns as usize + column as usize);
        value.is_finite().then_some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::pupil_flux_percentages;

    #[test]
    fn pupil_percentages_require_a_complete_positive_total() {
        assert_eq!(
            pupil_flux_percentages(Some([1., 2., 3., 4.])),
            Some([10., 20., 30., 40.])
        );
        assert_eq!(
            pupil_flux_percentages(Some([0., 0., 0., 1.])),
            Some([0., 0., 0., 100.])
        );
        for values in [
            None,
            Some([0.; 4]),
            Some([f64::NAN, 1., 2., 3.]),
            Some([f64::INFINITY; 4]),
            Some([-1., 2., 3., 4.]),
            Some([f64::MAX; 4]),
        ] {
            assert_eq!(pupil_flux_percentages(values), None);
        }
    }
}
