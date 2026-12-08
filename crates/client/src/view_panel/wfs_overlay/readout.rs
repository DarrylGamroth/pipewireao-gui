//! Read-only measurements from WFS products without acquiring detector pixels.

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
        Some(Self { products })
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
            Products::ShackHartmann(_, products) => Some(&products.slope_units),
            Products::Pyramid(..) => None,
        }
    }

    pub fn flux_units(&self) -> &str {
        match &self.products {
            Products::ShackHartmann(_, products) => {
                crate::units::display_units(&products.flux_units)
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
            let observation = ObservationId::new(view_id, role);
            let kind = ObservationKind::NdArray;
            match snapshot
                .resolve_ndarray_source(binding)
                .and_then(|node| node.identity)
            {
                Some(source) => ClientIntent::RequestObservation {
                    observation,
                    kind,
                    source,
                },
                None => ClientIntent::StopObservation { observation, kind },
            }
        })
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
                let [slopes, flux, validity] = group.frames.as_slice() else {
                    return None;
                };
                if !group
                    .frames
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
