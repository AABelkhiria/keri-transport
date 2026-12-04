#![no_main]
#![forbid(unsafe_code)]

//! URL, header, request and response construction from arbitrary bytes: no panics, typed
//! refusals, and accepted values kept exactly.

use core::time::Duration;

use keri_http::error::HttpError;
use keri_http::header::{
    HeaderError, HeaderName, HeaderValue, Headers, MAX_HEADER_NAME_BYTES, MAX_HEADER_VALUE_BYTES, MAX_HEADERS,
};
use keri_http::message::{
    DEFAULT_RESPONSE_BODY_LIMIT, MAX_REQUEST_BODY_BYTES, MAX_RESPONSE_BODY_LIMIT, Method, Request, Response, StatusCode,
};
use keri_http::url::{MAX_URL_BYTES, RequestUrl};
use libfuzzer_sys::fuzz_target;

fn is_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}

fn is_field_scalar(scalar: char) -> bool {
    matches!(scalar, '\t' | '\u{20}'..='\u{7e}' | '\u{a0}'..='\u{ff}')
}

fn check_url(text: &str) -> Option<RequestUrl> {
    match RequestUrl::new(text) {
        Ok(url) => {
            assert_eq!(url.as_str(), text);
            assert_eq!(url.to_string(), text);
            assert!(text.len() <= MAX_URL_BYTES);
            assert!(text.bytes().all(|byte| byte.is_ascii_graphic()));
            assert!(!text.contains('#'));
            assert!(url.scheme() == "http" || url.scheme() == "https");
            assert!(!url.authority().is_empty());
            assert!(!url.authority().contains(['/', '?']));
            assert!(url.path().starts_with('/'));
            assert!(!url.path().contains('?'));

            // The parts partition the text: nothing is added, dropped or rewritten.
            let head = format!("{}://{}", url.scheme(), url.authority());
            let tail = text.strip_prefix(head.as_str());
            assert!(tail.is_some(), "the parts do not start the URL");
            let tail = tail.unwrap_or_default();
            let path = if tail.starts_with('/') { url.path() } else { "" };
            let rebuilt = match url.query() {
                Some(query) => format!("{path}?{query}"),
                None => path.to_owned(),
            };
            assert_eq!(rebuilt, tail);
            Some(url)
        }
        Err(error) => {
            assert!(matches!(error, HttpError::InvalidUrl { .. }), "{error:?}");
            assert!(!error.to_string().is_empty());
            None
        }
    }
}

fn check_name(text: &str) -> Option<HeaderName> {
    let valid = !text.is_empty() && text.len() <= MAX_HEADER_NAME_BYTES && text.bytes().all(is_token_byte);
    match HeaderName::new(text) {
        Ok(name) => {
            assert!(valid, "{text:?} was accepted");
            assert_eq!(name.as_str(), text);
            assert!(name.matches(&text.to_ascii_uppercase()));
            assert!(name.matches(&text.to_ascii_lowercase()));
            Some(name)
        }
        Err(error) => {
            assert!(!valid, "{text:?} was refused: {error}");
            assert!(!error.to_string().is_empty());
            None
        }
    }
}

fn check_value(text: &str) -> Option<HeaderValue> {
    let trimmed = text.trim_matches([' ', '\t']);
    let valid = trimmed.len() <= MAX_HEADER_VALUE_BYTES && trimmed.chars().all(is_field_scalar);
    match HeaderValue::new(text) {
        Ok(value) => {
            assert!(valid, "{text:?} was accepted");
            assert_eq!(value.as_str(), trimmed);
            assert!(HeaderValue::new(value.as_str()).is_ok_and(|again| again == value));
            Some(value)
        }
        Err(error) => {
            assert!(!valid, "{text:?} was refused: {error}");
            None
        }
    }
}

fuzz_target!(|data: &[u8]| {
    let [selector, status_high, status_low, limit_byte, rest @ ..] = data else {
        return;
    };
    let text = String::from_utf8_lossy(rest);

    // The input as a whole URL, and as the remainder of one.
    check_url(&text);
    let Some(url) = check_url(&format!("https://agent.example/{text}")).or_else(|| check_url("https://agent.example/"))
    else {
        return;
    };

    // The input as header lines, each `name:value`.
    let lines: Vec<(&str, &str)> = text
        .split('\n')
        .map(|line| line.split_once(':').unwrap_or((line, "")))
        .collect();
    let mut pairs = Vec::new();
    for (name, value) in &lines {
        if let (Some(name), Some(value)) = (check_name(name), check_value(value)) {
            pairs.push((name, value));
        }
    }

    // A server's view: never fails, stays bounded and unique, and keeps values trimmed.
    let received = Headers::received(lines.iter().copied());
    assert!(received.len() <= MAX_HEADERS);
    for (index, (name, value)) in received.iter().enumerate() {
        assert!(
            lines
                .iter()
                .any(|(input, raw)| *input == name.as_str() && raw.trim_matches([' ', '\t']) == value.as_str())
        );
        assert!(!received.iter().skip(index + 1).any(|(other, _)| other == name));
    }

    // A strict collection: either every pair, in order, or a typed refusal.
    let strict = Headers::from_pairs(pairs.clone());
    match &strict {
        Ok(headers) => {
            assert_eq!(headers.len(), pairs.len());
            for ((name, value), (expected_name, expected_value)) in headers.iter().zip(&pairs) {
                assert_eq!(name.as_str(), expected_name.as_str());
                assert_eq!(value, expected_value);
                assert_eq!(headers.get(&name.as_str().to_ascii_uppercase()), Some(value.as_str()));
            }
        }
        Err(error) => assert!(
            matches!(
                error,
                HeaderError::DuplicateHeader { .. } | HeaderError::TooManyHeaders { .. }
            ),
            "{error:?}"
        ),
    }

    // A request over them carries exactly what it was handed.
    let method = Method::ALL
        .get(usize::from(*selector) % Method::ALL.len())
        .copied()
        .unwrap_or(Method::Get);
    let limit = usize::from(*limit_byte) << 19;
    let deadline = Duration::from_millis(u64::from(*status_low));
    let mut builder = Request::builder(method, url.clone());
    for (name, value) in pairs.iter().cloned() {
        builder = builder.header(name, value);
    }
    if selector & 0x10 != 0 {
        builder = builder.response_limit(limit);
    }
    if selector & 0x20 != 0 {
        builder = builder.deadline(deadline);
    }
    if selector & 0x40 != 0 {
        builder = builder.body(rest);
    }
    let rendered = format!("{builder:?}");
    assert!(rendered.contains("body_bytes"));
    match builder.build() {
        Ok(request) => {
            assert!(strict.is_ok());
            assert!(limit <= MAX_RESPONSE_BODY_LIMIT || selector & 0x10 == 0);
            assert_eq!(request.method(), method);
            assert_eq!(request.url(), &url);
            assert_eq!(Some(request.headers()), strict.as_ref().ok());
            let expected_limit = if selector & 0x10 != 0 {
                limit
            } else {
                DEFAULT_RESPONSE_BODY_LIMIT
            };
            assert_eq!(request.response_limit(), expected_limit);
            assert_eq!(request.deadline(), (selector & 0x20 != 0).then_some(deadline));
            assert_eq!(request.body(), (selector & 0x40 != 0).then_some(rest));
            assert!(request.body().is_none_or(|body| body.len() <= MAX_REQUEST_BODY_BYTES));
        }
        Err(HttpError::ResponseLimitTooLarge { requested, .. }) => {
            assert_eq!(requested, limit);
            assert!(limit > MAX_RESPONSE_BODY_LIMIT);
        }
        Err(HttpError::RequestBodyTooLarge { actual, .. }) => assert!(actual > MAX_REQUEST_BODY_BYTES),
        Err(HttpError::Header { .. }) => assert!(strict.is_err()),
        Err(error) => panic!("unexpected request error: {error:?}"),
    }

    // A status a server claimed, and a response carrying the input.
    let code = u16::from_be_bytes([*status_high, *status_low]);
    match StatusCode::new(code) {
        Ok(status) => {
            assert!((100..=599).contains(&code));
            assert_eq!(status.as_u16(), code);
            assert_eq!(status.to_string(), code.to_string());
            let Ok(headers) = strict else { return };
            let response = Response::new(status, headers, rest);
            assert!(response.as_ref().is_ok_and(|response| response.body() == rest));
            let check = usize::from(*limit_byte);
            match response.map(|response| response.within_limit(check)) {
                Ok(Ok(kept)) => assert!(kept.body().len() <= check),
                Ok(Err(HttpError::ResponseBodyTooLarge { limit, actual })) => {
                    assert_eq!((limit, actual), (check, rest.len()));
                    assert!(rest.len() > check);
                }
                other => panic!("unexpected response outcome: {other:?}"),
            }
        }
        Err(error) => {
            assert!(!(100..=599).contains(&code));
            assert!(matches!(error, HttpError::InvalidStatus { status } if status == code));
        }
    }
});
