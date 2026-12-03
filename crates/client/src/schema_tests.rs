use crate::schemas::schema_element_type;
use std::collections::HashSet;

#[test]
fn generated_schema_catalog_matches_its_element_types() {
    // Read the declarations separately from the lookup so the test also finds
    // an omitted arm when the catalog is regenerated.
    let mut seen = HashSet::new();
    for declaration in include_str!("schemas.rs").split("pub const ").skip(1) {
        let schema = declaration
            .split_once('"')
            .and_then(|(_, literal)| literal.split_once('"'))
            .map(|(schema, _)| schema)
            .expect("generated schema declaration");
        assert!(seen.insert(schema), "duplicate schema {schema}");
        let (name, _) = schema.rsplit_once('/').unwrap();
        let (_, suffix) = name.rsplit_once('-').unwrap();
        let expected = match suffix {
            "bool" => "BOOL8",
            "f32" => "F32_LE",
            "f64" => "F64_LE",
            "i32" => "I32_LE",
            "u8" => "U8",
            "u16" => "U16_LE",
            "u32" => "U32_LE",
            "u64" => "U64_LE",
            _ => panic!("unrecognized element type in {schema}"),
        };
        assert_eq!(schema_element_type(schema), Some(expected), "{schema}");
    }
    assert!(seen.len() > 1);
    assert_eq!(schema_element_type("example/external-f32/1"), None);
    assert_eq!(
        schema_element_type("pipewireao/raw-detector-pixels-u16/0"),
        None
    );
}
