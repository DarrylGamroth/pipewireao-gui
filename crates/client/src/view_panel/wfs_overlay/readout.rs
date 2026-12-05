//! Read-only measurements from WFS products without acquiring detector pixels.

use crate::{
    client::{
        ClientIntent, ClientSnapshot, NdArrayFrameSnapshot, ObservationId, ObservationKind,
        SHACK_HARTMANN_PRODUCT_ROLES, ViewBinding,
    },
    operator_view::{NativePyramidFlux, NativeShackHartmannProducts, OverlaySpec, SourceBinding},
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

enum Products {
    ShackHartmann(Box<NativeShackHartmannProducts>),
    Pyramid(NativePyramidFlux),
}

/// The native geometry and product bindings used by a WFS measurement readout.
pub struct WfsReadout {
    origins: Vec<[u32; 2]>,
    products: Products,
}

impl WfsReadout {
    pub fn new(overlay: &OverlaySpec) -> Option<Self> {
        let (origins, products) = match overlay {
            OverlaySpec::ShackHartmannWavefrontSensor(spec) => (
                spec.native_layout.as_ref()?.subaperture_origins.clone(),
                Products::ShackHartmann(spec.native_products.clone()?),
            ),
            OverlaySpec::PyramidWavefrontSensor(spec) => (
                spec.native_layout.as_ref()?.pupil_origins.to_vec(),
                Products::Pyramid(spec.native_flux.clone()?),
            ),
        };
        Some(Self { origins, products })
    }

    /// Zero-based detector row and column for each subaperture or pupil.
    pub fn origins(&self) -> &[[u32; 2]] {
        &self.origins
    }

    pub fn slope_units(&self) -> Option<&str> {
        match &self.products {
            Products::ShackHartmann(products) => Some(&products.slope_units),
            Products::Pyramid(_) => None,
        }
    }

    pub fn flux_units(&self) -> &str {
        match &self.products {
            Products::ShackHartmann(products) => crate::units::display_units(&products.flux_units),
            Products::Pyramid(_) => crate::units::ADU_PER_EXPOSURE,
        }
    }

    fn bindings(&self) -> impl Iterator<Item = (ViewBinding, &SourceBinding, &str)> {
        let products = match &self.products {
            Products::ShackHartmann(products) => {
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
            Products::Pyramid(product) => [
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
            Products::ShackHartmann(_) => {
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
                let count = self.origins.len();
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
            Products::Pyramid(product) => {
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
