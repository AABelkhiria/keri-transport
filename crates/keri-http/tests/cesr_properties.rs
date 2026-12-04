//! Properties of splitting a CESR stream and assembling it again.

use keri_http::cesr::{self, CesrMessage};
use keri_http::header::Headers;
use keri_http::media::CESR_JSON;
use keri_http::url::RequestUrl;
use proptest::prelude::*;

/// One JSON message whose version string gives its exact size, then text attachments.
fn message() -> impl Strategy<Value = (Vec<u8>, Vec<u8>)> {
    ("[A-Za-z0-9]{0,300}", "[A-Za-z0-9_-]{0,200}").prop_map(|(filler, attachments)| {
        let template = |size: usize| format!(r#"{{"v":"KERI10JSON{size:06x}_","t":"ixn","x":"{filler}"}}"#);
        let size = template(0).len();
        (template(size).into_bytes(), attachments.into_bytes())
    })
}

fn joined(messages: &[CesrMessage<'_>]) -> Vec<u8> {
    messages
        .iter()
        .flat_map(|message| message.body().iter().chain(message.attachments()))
        .copied()
        .collect()
}

fn assembled(messages: &[CesrMessage<'_>]) -> Result<Vec<u8>, TestCaseError> {
    let mut stream = Vec::new();
    for message in messages {
        let attachment =
            std::str::from_utf8(message.attachments()).map_err(|error| TestCaseError::fail(error.to_string()))?;
        let part = cesr::assemble(Some(CESR_JSON), Some(attachment), message.body())
            .map_err(|error| TestCaseError::fail(error.to_string()))?;
        stream.extend(part);
    }
    Ok(stream)
}

/// Whether every body and attachment is a slice of `input`.
fn within(messages: &[CesrMessage<'_>], input: &[u8]) -> bool {
    let range = input.as_ptr_range();
    messages.iter().all(|message| {
        [message.body(), message.attachments()].iter().all(|part| {
            let part = part.as_ptr_range();
            range.start <= part.start && part.end <= range.end
        })
    })
}

proptest! {
    #[test]
    fn a_well_formed_stream_splits_into_its_messages_and_assembles_back(
        parts in prop::collection::vec(message(), 1..6),
    ) {
        let stream: Vec<u8> = parts.iter().flat_map(|(body, attachments)| body.iter().chain(attachments)).copied().collect();
        let messages = cesr::split(&stream).map_err(|error| TestCaseError::fail(error.to_string()))?;
        prop_assert_eq!(messages.len(), parts.len());
        for (message, (body, attachments)) in messages.iter().zip(&parts) {
            prop_assert_eq!(message.body(), body.as_slice());
            prop_assert_eq!(message.attachments(), attachments.as_slice());
            let url = RequestUrl::new("http://witness.example/").map_err(|error| TestCaseError::fail(error.to_string()))?;
            let request = message
                .to_request(url, Some("BFUOWBaJz-sB_6b-_u_P9W8hgBQ8Su9mAtN9cY2sVGiY"), &Headers::new())
                .map_err(|error| TestCaseError::fail(error.to_string()))?;
            prop_assert_eq!(request.body(), Some(body.as_slice()));
        }
        prop_assert_eq!(assembled(&messages)?, stream);
    }

    #[test]
    fn split_of_arbitrary_bytes_covers_its_input_or_fails(input in prop::collection::vec(any::<u8>(), 0..512)) {
        if let Ok(messages) = cesr::split(&input) {
            prop_assert!(within(&messages, &input));
            prop_assert_eq!(&joined(&messages), &input);
        }
    }

    #[test]
    fn split_of_a_damaged_stream_covers_its_input_or_fails(
        parts in prop::collection::vec(message(), 1..4),
        position in any::<prop::sample::Index>(),
        byte in any::<u8>(),
        cut in any::<prop::sample::Index>(),
    ) {
        let mut stream: Vec<u8> = parts.iter().flat_map(|(body, attachments)| body.iter().chain(attachments)).copied().collect();
        let damaged = position.index(stream.len());
        if let Some(target) = stream.get_mut(damaged) {
            *target = byte;
        }
        stream.truncate(cut.index(stream.len().saturating_add(1)));
        if let Ok(messages) = cesr::split(&stream) {
            prop_assert!(within(&messages, &stream));
            prop_assert_eq!(&joined(&messages), &stream);
            for message in &messages {
                let url = RequestUrl::new("http://witness.example/").map_err(|error| TestCaseError::fail(error.to_string()))?;
                // Building may fail on a damaged attachment, but never panics.
                drop(message.to_request(url, None, &Headers::new()));
            }
        }
    }

    #[test]
    fn assemble_appends_the_attachment_to_the_body(body in prop::collection::vec(any::<u8>(), 0..256), attachment in ".{0,64}") {
        let stream = cesr::assemble(Some(CESR_JSON), Some(&attachment), &body).map_err(|error| TestCaseError::fail(error.to_string()))?;
        prop_assert_eq!(stream, [body.as_slice(), attachment.as_bytes()].concat());
        prop_assert!(cesr::assemble(None, Some(&attachment), &body).is_err());
        prop_assert!(cesr::assemble(Some(CESR_JSON), None, &body).is_err());
    }
}
