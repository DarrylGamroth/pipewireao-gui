pub(crate) const ADU_PER_EXPOSURE: &str = "ADU per exposure";

/// Use the same detector-unit labels for configured and published values.
pub(crate) fn display_units(units: &str) -> &str {
    match units {
        "ADC" | "ADC counts" | "adu" => "ADU",
        "ADC counts per exposure" => ADU_PER_EXPOSURE,
        _ => units,
    }
}
