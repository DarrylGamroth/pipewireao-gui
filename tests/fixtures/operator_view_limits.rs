use std::{fmt::Display, fmt::Write as _};

pub(crate) fn assert_operator_view_limits<T, E: Display>(
    mut admit: impl FnMut(String) -> Result<T, E>,
) {
    for (views, id_bytes, title_bytes, expected_error) in [
        (64, 96, 160, None),
        (65, 96, 160, Some("65 views exceed configured maximum 64")),
        (64, 97, 160, Some("invalid logical identifier")),
        (64, 96, 161, Some("invalid view or group title")),
    ] {
        let id = "x".repeat(id_bytes);
        let mut title = "é".repeat(title_bytes / 2);
        if title_bytes % 2 != 0 {
            title.push('x');
        }
        let mut text = String::from("schema_version: 11\nview:\n");
        for index in 0..views {
            let suffix = format!("view-{index}");
            let (id, title) = if index == 0 {
                (id.as_str(), title.as_str())
            } else {
                (suffix.as_str(), suffix.as_str())
            };
            writeln!(
                text,
                "- kind: ndarray\n  id: {id}\n  title: {title}\n  source: {{node_name: detector, media_name: pixels}}"
            )
            .unwrap();
        }
        match (admit(text), expected_error) {
            (Ok(_), None) => {}
            (Err(error), Some(expected)) => assert!(
                error.to_string().contains(expected),
                "expected {expected:?}, received {error}"
            ),
            (Err(error), None) => panic!("exact limits must be accepted: {error}"),
            (Ok(_), Some(expected)) => panic!("document should be rejected: {expected}"),
        }
    }
}
