// This file is generated from schemas/catalog.toml in JuliaFilterGraph.
// Run `julia scripts/generate_schemas.jl` with the consumer root options to regenerate.

pub const BIQUAD_COEFFICIENTS_V1: &str = "pipewireao/biquad-coefficients-f32/1";
pub const CONTROLLER_RESIDUAL_ERROR_V1: &str = "pipewireao/controller-residual-error-f32/1";
pub const PSEUDO_OPEN_LOOP_INTERACTION_MATRIX_V1: &str =
    "pipewireao/pseudo-open-loop-interaction-matrix-f32/1";
pub const PSEUDO_OPEN_LOOP_RECONSTRUCTOR_V1: &str =
    "pipewireao/pseudo-open-loop-reconstructor-f32/1";
pub const PSEUDO_OPEN_LOOP_CORRECTOR_TO_ERROR_V1: &str =
    "pipewireao/pseudo-open-loop-corrector-to-error-f32/1";
pub const CONTROLLER_COMMAND_V1: &str = "pipewireao/controller-command-f32/1";
pub const CONTROLLER_STATE_V1: &str = "pipewireao/controller-state-f32/1";
pub const CONTROLLER_CONSTRAINT_FEEDBACK_V1: &str =
    "pipewireao/controller-constraint-feedback-f32/1";
pub const VDM_COMMAND_V1: &str = "pipewireao/vdm-command-f32/1";
pub const CONTROLLER_TO_VDM_PROJECTION_V1: &str = "pipewireao/controller-to-vdm-projection-f32/1";
pub const VDM_TO_CONTROLLER_PROJECTION_V1: &str = "pipewireao/vdm-to-controller-projection-f32/1";
pub const REQUESTED_PDM_COMMAND_V1: &str = "pipewireao/requested-pdm-command-f32/1";
pub const PDM_SYSTEM_FLAT_V1: &str = "pipewireao/pdm-system-flat-f32/1";
pub const PDM_ENGINEERING_OFFSET_V1: &str = "pipewireao/dm-offset-opd-um-f32/1";
pub const INTER_ACTUATOR_STROKE_LIMIT_V1: &str = "pipewireao/inter-actuator-stroke-limit-f32/1";
pub const PREFERRED_PDM_COMMAND_V1: &str = "pipewireao/preferred-pdm-command-f32/1";
pub const PDM_COMMAND_TO_NULL_MODES_V1: &str = "pipewireao/pdm-command-to-null-modes-f32/1";
pub const PDM_NULL_MODES_TO_COMMAND_V1: &str = "pipewireao/pdm-null-modes-to-command-f32/1";
pub const DEMANDED_PDM_COMMAND_V1: &str = "pipewireao/dm-command-opd-um-f32/1";
pub const PDM_CONSTRAINT_FEEDBACK_V1: &str = "pipewireao/pdm-constraint-feedback-f32/1";
pub const VDM_CONSTRAINT_FEEDBACK_V1: &str = "pipewireao/vdm-constraint-feedback-f32/1";
pub const ACTIVE_TO_FULL_VDM_PROJECTION_V1: &str = "pipewireao/active-to-full-vdm-projection-f32/1";
pub const FULL_TO_ACTIVE_VDM_PROJECTION_V1: &str = "pipewireao/full-to-active-vdm-projection-f32/1";
pub const VDM_TO_PDM_PROJECTION_V1: &str = "pipewireao/vdm-to-pdm-projection-f32/1";
pub const PDM_TO_VDM_PROJECTION_V1: &str = "pipewireao/pdm-to-vdm-projection-f32/1";
pub const SHAPE_TO_HIDDEN_PROJECTION_V1: &str = "pipewireao/shape-to-hidden-projection-f32/1";
pub const HIDDEN_TO_SHAPE_PROJECTION_V1: &str = "pipewireao/hidden-to-shape-projection-f32/1";
pub const DOCRIME_EXCITATION_V1: &str = "pipewireao/docrime-excitation-f32/1";
pub const DOCRIME_EXCITATION_AMPLITUDE_V1: &str = "pipewireao/docrime-excitation-amplitude-f32/1";
pub const DOCRIME_COVARIANCE_SAMPLE_COUNT_V1: &str =
    "pipewireao/docrime-covariance-sample-count-u64/1";
pub const DOCRIME_COVARIANCE_COMPLETE_V1: &str = "pipewireao/docrime-covariance-complete-bool/1";
pub const DOCRIME_INTERACTION_MATRIX_STATUS_V1: &str =
    "pipewireao/docrime-interaction-matrix-status-u8/1";
pub const DOCRIME_INTERACTION_MATRIX_STATUS_COORDINATES_V1: &str =
    "pipewireao/docrime-interaction-matrix-status-coordinates-u64/1";
pub const DOCRIME_CORRECTOR_VARIANCE_RANGE_V1: &str =
    "pipewireao/docrime-corrector-variance-range-f32/1";
pub const DOCRIME_MAXIMUM_ABSOLUTE_CORRECTOR_CORRELATION_V1: &str =
    "pipewireao/docrime-maximum-absolute-corrector-correlation-f32/1";
pub const DOCRIME_MINIMUM_FACTORIZATION_PIVOT_RATIO_V1: &str =
    "pipewireao/docrime-minimum-factorization-pivot-ratio-f32/1";
pub const INTERACTION_MATRIX_STABILITY_STATUS_V1: &str =
    "pipewireao/interaction-matrix-stability-status-u8/1";
pub const CORRECTOR_COORDINATE_V1: &str = "pipewireao/corrector-coordinate-u64/1";
pub const INTERACTION_MATRIX_STABILITY_COLUMN_NORMS_V1: &str =
    "pipewireao/interaction-matrix-stability-column-norms-f32/1";
pub const INTERACTION_MATRIX_STABILITY_RELATIVE_COLUMN_V1: &str =
    "pipewireao/interaction-matrix-stability-relative-column-difference-f32/1";
pub const INTERACTION_MATRIX_STABILITY_RELATIVE_FROBENIUS_V1: &str =
    "pipewireao/interaction-matrix-stability-relative-frobenius-difference-f32/1";
pub const MATCHED_CALIBRATION_FILTERED_V1: &str = "pipewireao/matched-calibration-filtered-bool/1";
pub const CALIBRATION_PATTERN_INDEX_V1: &str = "pipewireao/calibration-pattern-index-u64/1";
pub const CALIBRATION_PROBE_POLARITY_V1: &str = "pipewireao/calibration-probe-polarity-u8/1";
pub const CALIBRATION_CYCLE_COMPLETE_V1: &str = "pipewireao/calibration-cycle-complete-bool/1";
pub const CALIBRATION_PROBE_AMPLITUDES_V1: &str = "pipewireao/calibration-probe-amplitudes-f32/1";
pub const MODAL_POSITIVE_COMMANDS_V1: &str = "pipewireao/modal-positive-commands-f32/1";
pub const RAW_PIXEL_ROW_BLOCK_V1: &str = "pipewireao/raw-pixel-row-block-u16/1";
pub const RAW_DETECTOR_PIXELS_V1: &str = "pipewireao/raw-detector-pixels-u16/1";
pub const RAW_PIXEL_READOUT_BLOCK_V1: &str = "pipewireao/raw-pixel-readout-block-u16/1";
pub const CALIBRATED_PIXEL_ROW_BLOCK_V1: &str = "pipewireao/calibrated-pixel-row-block-f32/1";
pub const CALIBRATED_PIXELS_V1: &str = "pipewireao/calibrated-pixels-f32/1";
pub const RECONSTRUCTED_MODES_V1: &str = "pipewireao/reconstructed-modes-f32/1";
pub const LLOWFS_MODES_V1: &str = "pipewireao/llowfs-modes-f32/1";
pub const ML_LLOWFS_PARAMETERS_V1: &str = "pipewireao/ml-llowfs-parameters-f32/1";
pub const PHYSICAL_OPTICAL_GAIN_V1: &str = "pipewireao/physical-optical-gain-f32/1";
pub const OPTICAL_GAIN_DITHER_COMMAND_V1: &str = "pipewireao/optical-gain-dither-command-f32/1";
pub const OPTICAL_GAIN_DITHER_WINDOW_FRAME_V1: &str =
    "pipewireao/optical-gain-dither-window-frame-u64/1";
pub const OPTICAL_GAIN_DITHER_PHASE_INDICES_V1: &str =
    "pipewireao/optical-gain-dither-phase-indices-u64/1";
pub const OPTICAL_GAIN_DITHER_WINDOW_COMPLETE_V1: &str =
    "pipewireao/optical-gain-dither-window-complete-bool/1";
pub const OPTICAL_GAIN_DITHER_RESPONSE_V1: &str = "pipewireao/optical-gain-dither-response-f32/1";
pub const OPTICAL_GAIN_CALIBRATION_RESPONSE_V1: &str =
    "pipewireao/optical-gain-calibration-response-f32/1";
pub const OPTICAL_GAIN_COMMAND_AMPLITUDE_V1: &str =
    "pipewireao/optical-gain-command-amplitude-f32/1";
pub const OPTICAL_GAIN_RESPONSE_AMPLITUDE_V1: &str =
    "pipewireao/optical-gain-response-amplitude-f32/1";
pub const OPTICAL_GAIN_DITHER_ESTIMATE_V1: &str = "pipewireao/optical-gain-dither-estimate-f32/1";
pub const OPTICAL_GAIN_PHASE_LAG_V1: &str = "pipewireao/optical-gain-phase-lag-f32/1";
pub const OPTICAL_GAIN_ESTIMATE_VALIDITY_V1: &str =
    "pipewireao/optical-gain-estimate-validity-bool/1";
pub const OPTICAL_GAIN_ESTIMATE_COMPLETE_V1: &str =
    "pipewireao/optical-gain-estimate-complete-bool/1";
pub const OPTICAL_GAIN_ACCEPTED_DITHER_MODES_V1: &str =
    "pipewireao/optical-gain-accepted-dither-modes-bool/1";
pub const OPTICAL_GAIN_UPDATED_RECONSTRUCTED_MODES_V1: &str =
    "pipewireao/optical-gain-updated-reconstructed-modes-bool/1";
pub const CALIBRATED_PIXEL_VALIDITY_V1: &str = "pipewireao/calibrated-pixel-validity-bool/1";
pub const SCC_PUSH_PULL_RESPONSE_V1: &str = "pipewireao/scc-push-pull-response-f32/1";
pub const SCC_CHOPPED_IMAGE_DIFFERENCE_V1: &str = "pipewireao/scc-chopped-image-difference-f32/1";
pub const SCC_CHOPPED_DIFFERENCE_VALIDITY_V1: &str =
    "pipewireao/scc-chopped-difference-validity-bool/1";
pub const SCC_CHOPPED_DIFFERENCE_STATUS_V1: &str = "pipewireao/scc-chopped-difference-status-u8/1";
pub const SCC_REFERENCE_IMAGE_V1: &str = "pipewireao/scc-reference-image-f32/1";
pub const SCC_SELECTED_PIXEL_RESIDUALS_V1: &str = "pipewireao/scc-selected-pixel-residuals-f32/1";
pub const SCC_SELECTED_PIXEL_VALIDITY_V1: &str = "pipewireao/scc-selected-pixel-validity-bool/1";
pub const SCC_SELECTED_PIXEL_VALID_FRACTION_V1: &str =
    "pipewireao/scc-selected-pixel-valid-fraction-f32/1";
pub const SCC_SPATIAL_CARRIER_MEASUREMENTS_V1: &str =
    "pipewireao/scc-spatial-carrier-measurements-f32/1";
pub const SCC_MEASUREMENT_WEIGHTS_V1: &str = "pipewireao/scc-measurement-weights-f32/1";
pub const SCC_MEASUREMENT_VALIDITY_V1: &str = "pipewireao/scc-measurement-validity-bool/1";
pub const SCC_SPATIAL_CARRIER_VALID_FRACTION_V1: &str =
    "pipewireao/scc-spatial-carrier-valid-fraction-f32/1";
pub const SCC_CARRIER_PHASE_V1: &str = "pipewireao/scc-carrier-phase-f32/1";
pub const SCC_SPATIAL_FIR_V1: &str = "pipewireao/scc-spatial-fir-f32/1";
pub const SCC_INTERACTION_MATRIX_V1: &str = "pipewireao/scc-interaction-matrix-f32/1";
pub const SCC_REGULARIZATION_OPERATOR_V1: &str = "pipewireao/scc-regularization-operator-f32/1";
pub const SCC_RECONSTRUCTOR_V1: &str = "pipewireao/scc-reconstructor-f32/1";
pub const CALIBRATED_PIXEL_READOUT_BLOCK_V1: &str =
    "pipewireao/calibrated-pixel-readout-block-f32/1";
pub const FLAT_CALIBRATION_V1: &str = "pipewireao/flat-calibration-f32/1";
pub const BACKGROUND_CALIBRATION_V1: &str = "pipewireao/background-calibration-f32/1";
pub const PIXEL_SELECTION_MASK_V1: &str = "pipewireao/pixel-selection-mask-bool/1";
pub const REGION_PIXELS_V1: &str = "pipewireao/region-pixels-f32/1";
pub const CENTER_OF_GRAVITY_PIXELS_V1: &str = "pipewireao/center-of-gravity-pixels-f32/1";
pub const CENTER_OF_GRAVITY_COORDINATES_V1: &str = "pipewireao/center-of-gravity-coordinates-f32/1";
pub const CENTER_OF_GRAVITY_WEIGHTS_V1: &str = "pipewireao/center-of-gravity-weights-f32/1";
pub const WEIGHTED_CENTER_OF_GRAVITY_FLUX_V1: &str =
    "pipewireao/weighted-center-of-gravity-flux-f32/1";
pub const CENTER_OF_GRAVITY_OFFSET_V1: &str = "pipewireao/center-of-gravity-offset-f32/1";
pub const CENTER_OF_GRAVITY_FLUX_V1: &str = "pipewireao/center-of-gravity-flux-f32/1";
pub const CENTER_OF_GRAVITY_VALIDITY_V1: &str = "pipewireao/center-of-gravity-validity-bool/1";
pub const SHACK_HARTMANN_SLOPES_V1: &str = "pipewireao/shack-hartmann-slopes-f32/1";
pub const SHACK_HARTMANN_FLUX_V1: &str = "pipewireao/shack-hartmann-flux-f32/1";
pub const WEIGHTED_SHACK_HARTMANN_FLUX_V1: &str = "pipewireao/weighted-shack-hartmann-flux-f32/1";
pub const SHACK_HARTMANN_VALIDITY_V1: &str = "pipewireao/shack-hartmann-validity-bool/1";
pub const SHACK_HARTMANN_SUMMARY_V1: &str = "pipewireao/shack-hartmann-summary-f32/1";
pub const SHACK_HARTMANN_COORDINATES_V1: &str = "pipewireao/shack-hartmann-coordinates-f32/1";
pub const SHACK_HARTMANN_REFERENCE_SLOPES_V1: &str =
    "pipewireao/shack-hartmann-reference-slopes-f32/1";
pub const SHACK_HARTMANN_THRESHOLDS_V1: &str = "pipewireao/shack-hartmann-thresholds-f32/1";
pub const SHACK_HARTMANN_WEIGHTS_V1: &str = "pipewireao/shack-hartmann-weights-f32/1";
pub const SHACK_HARTMANN_ACTIVE_V1: &str = "pipewireao/shack-hartmann-active-bool/1";
pub const SHWFS_RECONSTRUCTOR_V1: &str = "pipewireao/shwfs-reconstructor-f32/1";
pub const REGION_ORIGINS_V1: &str = "pipewireao/region-origins-u32/1";
pub const PYRAMID_RECONSTRUCTION_PIXELS_V1: &str = "pipewireao/pyramid-reconstruction-pixels-f32/1";
pub const BI_O_EDGE_FRAME_CALIBRATION_SIGNATURE_V1: &str =
    "pipewireao/bi-o-edge-frame-calibration-signature-u64/1";
pub const BI_O_EDGE_CALIBRATION_SIGNATURE_V1: &str =
    "pipewireao/bi-o-edge-calibration-signature-u64/1";
pub const BI_O_EDGE_SIGNAL_V1: &str = "pipewireao/bi-o-edge-signal-f32/1";
pub const BI_O_EDGE_NORMALIZATION_DIVISOR_V1: &str =
    "pipewireao/bi-o-edge-normalization-divisor-f32/1";
pub const BI_O_EDGE_SUPPORT_V1: &str = "pipewireao/bi-o-edge-support-bool/1";
pub const BI_O_EDGE_REFERENCE_SIGNAL_V1: &str = "pipewireao/bi-o-edge-reference-signal-f32/1";
pub const BI_O_EDGE_OPTICAL_GAIN_V1: &str = "pipewireao/bi-o-edge-optical-gain-f32/1";
pub const ZERNIKE_PUPIL_SIGNAL_FRAME_CALIBRATION_SIGNATURE_V1: &str =
    "pipewireao/zernike-pupil-signal-frame-calibration-signature-u64/1";
pub const ZERNIKE_PUPIL_SIGNAL_CALIBRATION_SIGNATURE_V1: &str =
    "pipewireao/zernike-pupil-signal-calibration-signature-u64/1";
pub const ZERNIKE_PUPIL_SIGNAL_V1: &str = "pipewireao/zernike-pupil-signal-f32/1";
pub const ZERNIKE_PUPIL_SIGNAL_NORMALIZATION_DIVISOR_V1: &str =
    "pipewireao/zernike-pupil-signal-normalization-divisor-f32/1";
pub const ZERNIKE_PUPIL_SIGNAL_SUPPORT_V1: &str = "pipewireao/zernike-pupil-signal-support-bool/1";
pub const ZERNIKE_PUPIL_SIGNAL_REFERENCE_PUPIL_IMAGE_V1: &str =
    "pipewireao/zernike-pupil-signal-reference-pupil-image-f32/1";
pub const ZERNIKE_PUPIL_SIGNAL_INCIDENCE_FLUX_V1: &str =
    "pipewireao/zernike-pupil-signal-incidence-flux-f32/1";
pub const CURVATURE_PAIRED_IMAGE_V1: &str = "pipewireao/curvature-paired-image-f32/1";
pub const CURVATURE_PAIRED_CHANNELS_V1: &str = "pipewireao/curvature-paired-channels-f32/1";
pub const CURVATURE_PAIRED_FRAME_CALIBRATION_SIGNATURE_V1: &str =
    "pipewireao/curvature-paired-frame-calibration-signature-u64/1";
pub const CURVATURE_PAIRED_CALIBRATION_SIGNATURE_V1: &str =
    "pipewireao/curvature-paired-calibration-signature-u64/1";
pub const CURVATURE_PAIRED_SIGNAL_V1: &str = "pipewireao/curvature-paired-signal-f32/1";
pub const CURVATURE_PAIRED_SUPPORT_V1: &str = "pipewireao/curvature-paired-support-bool/1";
pub const CURVATURE_PAIRED_REFERENCE_SIGNAL_V1: &str =
    "pipewireao/curvature-paired-reference-signal-f32/1";
pub const CURVATURE_PAIRED_BRANCH_SCALES_V1: &str =
    "pipewireao/curvature-paired-branch-scales-f32/1";
pub const PYRAMID_I4Q_SIGNAL_V1: &str = "pipewireao/pyramid-i4q-signal-f32/1";
pub const PYRAMID_NORMALIZATION_DIVISOR_V1: &str = "pipewireao/pyramid-normalization-divisor-f32/1";
pub const PYRAMID_I4Q_SUPPORT_V1: &str = "pipewireao/pyramid-i4q-support-bool/1";
pub const PYRAMID_REFERENCE_SIGNAL_V1: &str = "pipewireao/pyramid-reference-signal-f32/1";
pub const PYRAMID_OPTICAL_GAIN_V1: &str = "pipewireao/pyramid-optical-gain-f32/1";
pub const PYRAMID_I4Q_RECONSTRUCTOR_V1: &str = "pipewireao/pyramid-i4q-reconstructor-f32/1";
pub const PYRAMID_MEAN_PUPIL_INTENSITY_V1: &str = "pipewireao/pyramid-mean-pupil-intensity-f32/1";
pub const PYRAMID_PUPIL_FLUX_ADU_F64_V1: &str = "pipewireao/pyramid-pupil-flux-adu-f64/1";
pub const PYRAMID_PUPIL_MASK_V1: &str = "pipewireao/pyramid-pupil-mask-bool/1";
pub const PWFS_RECONSTRUCTOR_V1: &str = "pipewireao/pwfs-reconstructor-f32/1";
pub const PDM_CORRECTION_ROLE_V1: &str = "pipewireao/pdm-correction-role-u8/1";
pub const DETECTOR_FRAME_V1: &str = "pipewireao/detector-frame-f32/1";
pub const DETECTOR_EM_OUTPUT_ELECTRONS_V1: &str = "pipewireao/detector-em-output-electrons-f32/1";
pub const DETECTOR_INPUT_EQUIVALENT_ELECTRONS_V1: &str =
    "pipewireao/detector-input-equivalent-electrons-f32/1";
pub const ATMOSPHERE_OPD_M_V1: &str = "pipewireao/atmosphere-opd-m-f32/1";
pub const ACTUATOR_COMMAND_OPD_M_V1: &str = "pipewireao/actuator-command-opd-m-f32/1";
pub const TIP_TILT_OPD_COEFFICIENTS_M_V1: &str = "pipewireao/tip-tilt-opd-coefficients-m-f32/1";
pub const DM_SURFACE_OPD_M_V1: &str = "pipewireao/dm-surface-opd-m-f32/1";
pub const ACTUATOR_GRID_INDICES_V1: &str = "pipewireao/actuator-grid-indices-i32/1";
pub const NORMALIZED_PUPIL_ACTUATOR_COORDINATES_V1: &str =
    "pipewireao/normalized-pupil-actuator-coordinates-f32/1";
pub const NORMALIZED_PUPIL_XY_V1: &str = "pipewireao/normalized-pupil-xy-f32/1";
pub const ANNULAR_PUPIL_SUPPORT_V1: &str = "pipewireao/annular-pupil-support-bool/1";
pub const INFLUENCE_FUNCTIONS_V1: &str = "pipewireao/influence-functions-f32/1";
pub const PUPIL_OPD_M_V1: &str = "pipewireao/pupil-opd-m-f32/1";
pub const PHOTON_RATE_V1: &str = "pipewireao/photon-rate-f32/1";
pub const FOCAL_PHOTON_RATE_V1: &str = "pipewireao/focal-photon-rate-f32/1";
pub const RESIDUAL_PUPIL_OPD_NM_V1: &str = "pipewireao/residual-pupil-opd-nm-f32/1";
pub const PUPIL_OPD_RMS_NM_V1: &str = "pipewireao/pupil-opd-rms-nm-f32/1";
pub const APPLIED_DM_COMMAND_OPD_UM_V1: &str = "pipewireao/applied-dm-command-opd-um-f32/1";
pub const CONTROLLER_TO_TIP_TILT_V1: &str = "pipewireao/controller-to-tip-tilt-f32/1";
pub const TIP_TILT_TO_ACTUATORS_V1: &str = "pipewireao/tip-tilt-to-actuators-f32/1";
pub const WELCH_PSD_F64_V1: &str = "pipewireao/welch-psd-f64/1";

/// Return the SPA ndarray element type for a known schema, or None for an external schema.
pub fn schema_element_type(schema: &str) -> Option<&'static str> {
    match schema {
        BIQUAD_COEFFICIENTS_V1 => Some("F32_LE"),
        CONTROLLER_RESIDUAL_ERROR_V1 => Some("F32_LE"),
        PSEUDO_OPEN_LOOP_INTERACTION_MATRIX_V1 => Some("F32_LE"),
        PSEUDO_OPEN_LOOP_RECONSTRUCTOR_V1 => Some("F32_LE"),
        PSEUDO_OPEN_LOOP_CORRECTOR_TO_ERROR_V1 => Some("F32_LE"),
        CONTROLLER_COMMAND_V1 => Some("F32_LE"),
        CONTROLLER_STATE_V1 => Some("F32_LE"),
        CONTROLLER_CONSTRAINT_FEEDBACK_V1 => Some("F32_LE"),
        VDM_COMMAND_V1 => Some("F32_LE"),
        CONTROLLER_TO_VDM_PROJECTION_V1 => Some("F32_LE"),
        VDM_TO_CONTROLLER_PROJECTION_V1 => Some("F32_LE"),
        REQUESTED_PDM_COMMAND_V1 => Some("F32_LE"),
        PDM_SYSTEM_FLAT_V1 => Some("F32_LE"),
        PDM_ENGINEERING_OFFSET_V1 => Some("F32_LE"),
        INTER_ACTUATOR_STROKE_LIMIT_V1 => Some("F32_LE"),
        PREFERRED_PDM_COMMAND_V1 => Some("F32_LE"),
        PDM_COMMAND_TO_NULL_MODES_V1 => Some("F32_LE"),
        PDM_NULL_MODES_TO_COMMAND_V1 => Some("F32_LE"),
        DEMANDED_PDM_COMMAND_V1 => Some("F32_LE"),
        PDM_CONSTRAINT_FEEDBACK_V1 => Some("F32_LE"),
        VDM_CONSTRAINT_FEEDBACK_V1 => Some("F32_LE"),
        ACTIVE_TO_FULL_VDM_PROJECTION_V1 => Some("F32_LE"),
        FULL_TO_ACTIVE_VDM_PROJECTION_V1 => Some("F32_LE"),
        VDM_TO_PDM_PROJECTION_V1 => Some("F32_LE"),
        PDM_TO_VDM_PROJECTION_V1 => Some("F32_LE"),
        SHAPE_TO_HIDDEN_PROJECTION_V1 => Some("F32_LE"),
        HIDDEN_TO_SHAPE_PROJECTION_V1 => Some("F32_LE"),
        DOCRIME_EXCITATION_V1 => Some("F32_LE"),
        DOCRIME_EXCITATION_AMPLITUDE_V1 => Some("F32_LE"),
        DOCRIME_COVARIANCE_SAMPLE_COUNT_V1 => Some("U64_LE"),
        DOCRIME_COVARIANCE_COMPLETE_V1 => Some("BOOL8"),
        DOCRIME_INTERACTION_MATRIX_STATUS_V1 => Some("U8"),
        DOCRIME_INTERACTION_MATRIX_STATUS_COORDINATES_V1 => Some("U64_LE"),
        DOCRIME_CORRECTOR_VARIANCE_RANGE_V1 => Some("F32_LE"),
        DOCRIME_MAXIMUM_ABSOLUTE_CORRECTOR_CORRELATION_V1 => Some("F32_LE"),
        DOCRIME_MINIMUM_FACTORIZATION_PIVOT_RATIO_V1 => Some("F32_LE"),
        INTERACTION_MATRIX_STABILITY_STATUS_V1 => Some("U8"),
        CORRECTOR_COORDINATE_V1 => Some("U64_LE"),
        INTERACTION_MATRIX_STABILITY_COLUMN_NORMS_V1 => Some("F32_LE"),
        INTERACTION_MATRIX_STABILITY_RELATIVE_COLUMN_V1 => Some("F32_LE"),
        INTERACTION_MATRIX_STABILITY_RELATIVE_FROBENIUS_V1 => Some("F32_LE"),
        MATCHED_CALIBRATION_FILTERED_V1 => Some("BOOL8"),
        CALIBRATION_PATTERN_INDEX_V1 => Some("U64_LE"),
        CALIBRATION_PROBE_POLARITY_V1 => Some("U8"),
        CALIBRATION_CYCLE_COMPLETE_V1 => Some("BOOL8"),
        CALIBRATION_PROBE_AMPLITUDES_V1 => Some("F32_LE"),
        MODAL_POSITIVE_COMMANDS_V1 => Some("F32_LE"),
        RAW_PIXEL_ROW_BLOCK_V1 => Some("U16_LE"),
        RAW_DETECTOR_PIXELS_V1 => Some("U16_LE"),
        RAW_PIXEL_READOUT_BLOCK_V1 => Some("U16_LE"),
        CALIBRATED_PIXEL_ROW_BLOCK_V1 => Some("F32_LE"),
        CALIBRATED_PIXELS_V1 => Some("F32_LE"),
        RECONSTRUCTED_MODES_V1 => Some("F32_LE"),
        LLOWFS_MODES_V1 => Some("F32_LE"),
        ML_LLOWFS_PARAMETERS_V1 => Some("F32_LE"),
        PHYSICAL_OPTICAL_GAIN_V1 => Some("F32_LE"),
        OPTICAL_GAIN_DITHER_COMMAND_V1 => Some("F32_LE"),
        OPTICAL_GAIN_DITHER_WINDOW_FRAME_V1 => Some("U64_LE"),
        OPTICAL_GAIN_DITHER_PHASE_INDICES_V1 => Some("U64_LE"),
        OPTICAL_GAIN_DITHER_WINDOW_COMPLETE_V1 => Some("BOOL8"),
        OPTICAL_GAIN_DITHER_RESPONSE_V1 => Some("F32_LE"),
        OPTICAL_GAIN_CALIBRATION_RESPONSE_V1 => Some("F32_LE"),
        OPTICAL_GAIN_COMMAND_AMPLITUDE_V1 => Some("F32_LE"),
        OPTICAL_GAIN_RESPONSE_AMPLITUDE_V1 => Some("F32_LE"),
        OPTICAL_GAIN_DITHER_ESTIMATE_V1 => Some("F32_LE"),
        OPTICAL_GAIN_PHASE_LAG_V1 => Some("F32_LE"),
        OPTICAL_GAIN_ESTIMATE_VALIDITY_V1 => Some("BOOL8"),
        OPTICAL_GAIN_ESTIMATE_COMPLETE_V1 => Some("BOOL8"),
        OPTICAL_GAIN_ACCEPTED_DITHER_MODES_V1 => Some("BOOL8"),
        OPTICAL_GAIN_UPDATED_RECONSTRUCTED_MODES_V1 => Some("BOOL8"),
        CALIBRATED_PIXEL_VALIDITY_V1 => Some("BOOL8"),
        SCC_PUSH_PULL_RESPONSE_V1 => Some("F32_LE"),
        SCC_CHOPPED_IMAGE_DIFFERENCE_V1 => Some("F32_LE"),
        SCC_CHOPPED_DIFFERENCE_VALIDITY_V1 => Some("BOOL8"),
        SCC_CHOPPED_DIFFERENCE_STATUS_V1 => Some("U8"),
        SCC_REFERENCE_IMAGE_V1 => Some("F32_LE"),
        SCC_SELECTED_PIXEL_RESIDUALS_V1 => Some("F32_LE"),
        SCC_SELECTED_PIXEL_VALIDITY_V1 => Some("BOOL8"),
        SCC_SELECTED_PIXEL_VALID_FRACTION_V1 => Some("F32_LE"),
        SCC_SPATIAL_CARRIER_MEASUREMENTS_V1 => Some("F32_LE"),
        SCC_MEASUREMENT_WEIGHTS_V1 => Some("F32_LE"),
        SCC_MEASUREMENT_VALIDITY_V1 => Some("BOOL8"),
        SCC_SPATIAL_CARRIER_VALID_FRACTION_V1 => Some("F32_LE"),
        SCC_CARRIER_PHASE_V1 => Some("F32_LE"),
        SCC_SPATIAL_FIR_V1 => Some("F32_LE"),
        SCC_INTERACTION_MATRIX_V1 => Some("F32_LE"),
        SCC_REGULARIZATION_OPERATOR_V1 => Some("F32_LE"),
        SCC_RECONSTRUCTOR_V1 => Some("F32_LE"),
        CALIBRATED_PIXEL_READOUT_BLOCK_V1 => Some("F32_LE"),
        FLAT_CALIBRATION_V1 => Some("F32_LE"),
        BACKGROUND_CALIBRATION_V1 => Some("F32_LE"),
        PIXEL_SELECTION_MASK_V1 => Some("BOOL8"),
        REGION_PIXELS_V1 => Some("F32_LE"),
        CENTER_OF_GRAVITY_PIXELS_V1 => Some("F32_LE"),
        CENTER_OF_GRAVITY_COORDINATES_V1 => Some("F32_LE"),
        CENTER_OF_GRAVITY_WEIGHTS_V1 => Some("F32_LE"),
        WEIGHTED_CENTER_OF_GRAVITY_FLUX_V1 => Some("F32_LE"),
        CENTER_OF_GRAVITY_OFFSET_V1 => Some("F32_LE"),
        CENTER_OF_GRAVITY_FLUX_V1 => Some("F32_LE"),
        CENTER_OF_GRAVITY_VALIDITY_V1 => Some("BOOL8"),
        SHACK_HARTMANN_SLOPES_V1 => Some("F32_LE"),
        SHACK_HARTMANN_FLUX_V1 => Some("F32_LE"),
        WEIGHTED_SHACK_HARTMANN_FLUX_V1 => Some("F32_LE"),
        SHACK_HARTMANN_VALIDITY_V1 => Some("BOOL8"),
        SHACK_HARTMANN_SUMMARY_V1 => Some("F32_LE"),
        SHACK_HARTMANN_COORDINATES_V1 => Some("F32_LE"),
        SHACK_HARTMANN_REFERENCE_SLOPES_V1 => Some("F32_LE"),
        SHACK_HARTMANN_THRESHOLDS_V1 => Some("F32_LE"),
        SHACK_HARTMANN_WEIGHTS_V1 => Some("F32_LE"),
        SHACK_HARTMANN_ACTIVE_V1 => Some("BOOL8"),
        SHWFS_RECONSTRUCTOR_V1 => Some("F32_LE"),
        REGION_ORIGINS_V1 => Some("U32_LE"),
        PYRAMID_RECONSTRUCTION_PIXELS_V1 => Some("F32_LE"),
        BI_O_EDGE_FRAME_CALIBRATION_SIGNATURE_V1 => Some("U64_LE"),
        BI_O_EDGE_CALIBRATION_SIGNATURE_V1 => Some("U64_LE"),
        BI_O_EDGE_SIGNAL_V1 => Some("F32_LE"),
        BI_O_EDGE_NORMALIZATION_DIVISOR_V1 => Some("F32_LE"),
        BI_O_EDGE_SUPPORT_V1 => Some("BOOL8"),
        BI_O_EDGE_REFERENCE_SIGNAL_V1 => Some("F32_LE"),
        BI_O_EDGE_OPTICAL_GAIN_V1 => Some("F32_LE"),
        ZERNIKE_PUPIL_SIGNAL_FRAME_CALIBRATION_SIGNATURE_V1 => Some("U64_LE"),
        ZERNIKE_PUPIL_SIGNAL_CALIBRATION_SIGNATURE_V1 => Some("U64_LE"),
        ZERNIKE_PUPIL_SIGNAL_V1 => Some("F32_LE"),
        ZERNIKE_PUPIL_SIGNAL_NORMALIZATION_DIVISOR_V1 => Some("F32_LE"),
        ZERNIKE_PUPIL_SIGNAL_SUPPORT_V1 => Some("BOOL8"),
        ZERNIKE_PUPIL_SIGNAL_REFERENCE_PUPIL_IMAGE_V1 => Some("F32_LE"),
        ZERNIKE_PUPIL_SIGNAL_INCIDENCE_FLUX_V1 => Some("F32_LE"),
        CURVATURE_PAIRED_IMAGE_V1 => Some("F32_LE"),
        CURVATURE_PAIRED_CHANNELS_V1 => Some("F32_LE"),
        CURVATURE_PAIRED_FRAME_CALIBRATION_SIGNATURE_V1 => Some("U64_LE"),
        CURVATURE_PAIRED_CALIBRATION_SIGNATURE_V1 => Some("U64_LE"),
        CURVATURE_PAIRED_SIGNAL_V1 => Some("F32_LE"),
        CURVATURE_PAIRED_SUPPORT_V1 => Some("BOOL8"),
        CURVATURE_PAIRED_REFERENCE_SIGNAL_V1 => Some("F32_LE"),
        CURVATURE_PAIRED_BRANCH_SCALES_V1 => Some("F32_LE"),
        PYRAMID_I4Q_SIGNAL_V1 => Some("F32_LE"),
        PYRAMID_NORMALIZATION_DIVISOR_V1 => Some("F32_LE"),
        PYRAMID_I4Q_SUPPORT_V1 => Some("BOOL8"),
        PYRAMID_REFERENCE_SIGNAL_V1 => Some("F32_LE"),
        PYRAMID_OPTICAL_GAIN_V1 => Some("F32_LE"),
        PYRAMID_I4Q_RECONSTRUCTOR_V1 => Some("F32_LE"),
        PYRAMID_MEAN_PUPIL_INTENSITY_V1 => Some("F32_LE"),
        PYRAMID_PUPIL_FLUX_ADU_F64_V1 => Some("F64_LE"),
        PYRAMID_PUPIL_MASK_V1 => Some("BOOL8"),
        PWFS_RECONSTRUCTOR_V1 => Some("F32_LE"),
        PDM_CORRECTION_ROLE_V1 => Some("U8"),
        DETECTOR_FRAME_V1 => Some("F32_LE"),
        DETECTOR_EM_OUTPUT_ELECTRONS_V1 => Some("F32_LE"),
        DETECTOR_INPUT_EQUIVALENT_ELECTRONS_V1 => Some("F32_LE"),
        ATMOSPHERE_OPD_M_V1 => Some("F32_LE"),
        ACTUATOR_COMMAND_OPD_M_V1 => Some("F32_LE"),
        TIP_TILT_OPD_COEFFICIENTS_M_V1 => Some("F32_LE"),
        DM_SURFACE_OPD_M_V1 => Some("F32_LE"),
        ACTUATOR_GRID_INDICES_V1 => Some("I32_LE"),
        NORMALIZED_PUPIL_ACTUATOR_COORDINATES_V1 => Some("F32_LE"),
        NORMALIZED_PUPIL_XY_V1 => Some("F32_LE"),
        ANNULAR_PUPIL_SUPPORT_V1 => Some("BOOL8"),
        INFLUENCE_FUNCTIONS_V1 => Some("F32_LE"),
        PUPIL_OPD_M_V1 => Some("F32_LE"),
        PHOTON_RATE_V1 => Some("F32_LE"),
        FOCAL_PHOTON_RATE_V1 => Some("F32_LE"),
        RESIDUAL_PUPIL_OPD_NM_V1 => Some("F32_LE"),
        PUPIL_OPD_RMS_NM_V1 => Some("F32_LE"),
        APPLIED_DM_COMMAND_OPD_UM_V1 => Some("F32_LE"),
        CONTROLLER_TO_TIP_TILT_V1 => Some("F32_LE"),
        TIP_TILT_TO_ACTUATORS_V1 => Some("F32_LE"),
        WELCH_PSD_F64_V1 => Some("F64_LE"),
        _ => None,
    }
}
