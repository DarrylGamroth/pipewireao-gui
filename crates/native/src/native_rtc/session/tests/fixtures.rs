//! Offline conformance against independently encoded RTC session records.
use sha2::{Digest, Sha256};

const INDEX: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/data/native-session-v1/index.tsv"
));
const RECORDS: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/data/native-session-v1/records.bin"
));
const INDEX_SHA256: &str = "11d86219e43f15229540a0dea24e08354d56884e19257c0a33c2b3df91efd1b3";

pub(super) struct Case<'a> {
    pub(super) id: &'a str,
    pub(super) kind: &'a str,
    pub(super) operation: u32,
    pub(super) action: &'a str,
    pub(super) bytes: &'a [u8],
}

fn corpus<'a>(index: &'a str, mut data: &'a [u8]) -> Result<Vec<Case<'a>>, String> {
    let mut lines = index.lines();
    if !lines.next().is_some_and(|line| {
        line.starts_with("native-session-v1\tpipewireao.rtc.session/1\tlittle\t")
    }) {
        return Err("unsupported session fixture or wire version".into());
    }
    let mut cases = Vec::new();
    for line in lines {
        let columns: Vec<_> = line.split('\t').collect();
        let [id, kind, operation, action, length, digest] = columns.as_slice() else {
            return Err(format!("malformed case {line}"));
        };
        let len = length.parse().map_err(|_| format!("{id}: invalid size"))?;
        let (bytes, rest) = data
            .split_at_checked(len)
            .ok_or_else(|| format!("{id}: missing bytes"))?;
        if format!("{:x}", Sha256::digest(bytes)) != *digest {
            return Err(format!("{id}: POD digest differs"));
        }
        data = rest;
        cases.push(Case {
            id,
            kind,
            operation: operation
                .parse()
                .map_err(|_| format!("{id}: invalid operation"))?,
            action,
            bytes,
        });
    }
    if !data.is_empty() || format!("{:x}", Sha256::digest(index)) != INDEX_SHA256 {
        return Err("session case index differs from the pinned RTC corpus".into());
    }
    Ok(cases)
}

pub(super) fn cases() -> Vec<Case<'static>> {
    corpus(INDEX, RECORDS).unwrap()
}

#[test]
fn session_case_integrity() {
    let mut changed = RECORDS.to_vec();
    changed[0] ^= 1;
    assert!(corpus(INDEX, &changed).err().unwrap().contains("request-1"));
    assert!(corpus(&INDEX.replace("\tsend\t", "\tobserve\t"), RECORDS).is_err());
    assert!(corpus(&INDEX.replace("session-v1", "session-v2"), RECORDS).is_err());
    assert!(
        corpus(INDEX, &RECORDS[..RECORDS.len() - 1])
            .err()
            .unwrap()
            .contains("completion-65544")
    );
}
