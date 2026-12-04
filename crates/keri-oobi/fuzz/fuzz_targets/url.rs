#![no_main]
#![forbid(unsafe_code)]

use keri_oobi::moment::Moment;
use keri_oobi::url::{OobiKind, OobiUrl};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // Any text: nothing panics, an accepted URL keeps its text and names non-empty parts with
    // no slash, and an accepted timestamp survives being written again.
    let Ok(text) = core::str::from_utf8(data) else {
        return;
    };
    if let Ok(url) = OobiUrl::parse(text) {
        assert_eq!(url.as_str(), text);
        let parts: Vec<&str> = match url.kind() {
            OobiKind::Role { cid, role, eid } => [Some(cid), Some(role), eid.as_ref()]
                .into_iter()
                .flatten()
                .map(String::as_str)
                .collect(),
            OobiKind::Data { said } => vec![said],
            OobiKind::WellKnown { cid } => vec![cid],
            _ => Vec::new(),
        };
        for part in parts {
            assert!(!part.is_empty() && !part.contains('/'), "a bad part {part:?}");
            assert!(url.url().path().contains(part));
        }
        if matches!(url.kind(), OobiKind::Data { .. }) {
            assert!(url.alias().is_none());
        }
    }
    if let Ok(moment) = Moment::parse(text) {
        assert_eq!(Moment::parse(&moment.to_string()), Ok(moment));
    }
});
