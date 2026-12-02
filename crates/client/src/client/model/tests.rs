use super::*;

fn key(index: usize) -> RetainedDraftKey {
    (
        SourceMatchCriteria {
            name: format!("source-{index}"),
            media_class: "Video/Source".into(),
            media_name: "output".into(),
        },
        PropertyKey::Name("gain".into()),
    )
}

fn draft(index: usize) -> PropertyDraft {
    PropertyDraft {
        value: PropertyValue::Integer(index as i64),
        submission_state: DraftSubmissionState::NeedsValidation,
    }
}

#[test]
fn retained_property_drafts_have_deterministic_bounded_storage() {
    let mut retained = RetainedDrafts::default();
    for index in 0..=RETAINED_DRAFT_CAPACITY {
        retained.insert(key(index), draft(index));
    }

    assert_eq!(retained.values.len(), RETAINED_DRAFT_CAPACITY);
    assert_eq!(retained.insertion_order.len(), RETAINED_DRAFT_CAPACITY);
    assert_eq!(retained.remove(&key(0)), None);
    assert_eq!(retained.remove(&key(1)), Some(draft(1)));
}
