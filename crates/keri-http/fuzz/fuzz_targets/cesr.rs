#![no_main]
#![forbid(unsafe_code)]

use keri_http::cesr;
use keri_http::header::{Headers, MAX_HEADER_VALUE_BYTES};
use keri_http::media::CESR_JSON;
use keri_http::url::RequestUrl;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // Split output must cover the input exactly, and its requests must reassemble it.
    let Ok(messages) = cesr::split(data) else {
        return;
    };
    let Ok(url) = RequestUrl::new("http://witness.example/") else {
        return;
    };
    let mut joined = Vec::with_capacity(data.len());
    let mut assembled = Vec::with_capacity(data.len());
    for message in &messages {
        joined.extend_from_slice(message.body());
        joined.extend_from_slice(message.attachments());
        let Ok(request) = message.to_request(url.clone(), Some("BDest"), &Headers::new()) else {
            let attachments = message.attachments();
            assert!(
                attachments.len() > MAX_HEADER_VALUE_BYTES || !attachments.iter().all(u8::is_ascii_graphic),
                "a request for text attachments within the limit failed"
            );
            assembled.extend_from_slice(message.body());
            assembled.extend_from_slice(attachments);
            continue;
        };
        let headers = request.headers();
        match cesr::assemble(
            headers.get("content-type"),
            headers.get("cesr-attachment"),
            request.body().unwrap_or_default(),
        ) {
            Ok(part) => assembled.extend(part),
            Err(error) => panic!("a built request did not assemble: {error}"),
        }
        assert_eq!(cesr::assemble(Some(CESR_JSON), None, message.body()).ok(), None);
    }
    assert_eq!(joined, data, "split did not cover its input");
    assert_eq!(assembled, data, "requests did not assemble into the input");
});
