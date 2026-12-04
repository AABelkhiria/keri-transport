//! Properties of URLs, headers, requests, responses and status codes.

use core::time::Duration;
use std::error::Error;

use keri_http::error::HttpError;
use keri_http::header::{
    HeaderError, HeaderName, HeaderValue, Headers, MAX_HEADER_NAME_BYTES, MAX_HEADER_VALUE_BYTES, MAX_HEADERS,
};
use keri_http::message::{
    DEFAULT_RESPONSE_BODY_LIMIT, MAX_REQUEST_BODY_BYTES, MAX_RESPONSE_BODY_LIMIT, Method, Request, Response, StatusCode,
};
use keri_http::url::{MAX_URL_BYTES, RequestUrl};
use proptest::prelude::*;

fn fail(error: impl core::fmt::Display) -> TestCaseError {
    TestCaseError::fail(error.to_string())
}

/// Scheme, authority, path and query a URL should split into, or `None` when it should be refused.
type Parts<'a> = (&'a str, &'a str, &'a str, Option<&'a str>);

fn expected_parts(text: &str) -> Option<Parts<'_>> {
    if text.is_empty() || text.len() > MAX_URL_BYTES || !text.bytes().all(|byte| byte.is_ascii_graphic()) {
        return None;
    }
    if text.contains('#') {
        return None;
    }
    let (scheme, rest) = if let Some(rest) = text.strip_prefix("http://") {
        ("http", rest)
    } else {
        ("https", text.strip_prefix("https://")?)
    };
    let (authority, after) = rest.split_at_checked(rest.find(['/', '?']).unwrap_or(rest.len()))?;
    if authority.is_empty() {
        return None;
    }
    let (path, query) = match after.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (after, None),
    };
    Some((scheme, authority, if path.is_empty() { "/" } else { path }, query))
}

fn is_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}

fn is_field_scalar(scalar: char) -> bool {
    matches!(scalar, '\t' | '\u{20}'..='\u{7e}' | '\u{a0}'..='\u{ff}')
}

/// Text drawn mostly from `accepted` with an occasional character from `refused`.
fn text_from(
    (accepted, refused): (&'static [char], &'static [char]),
    length: core::ops::Range<usize>,
) -> impl Strategy<Value = String> {
    let scalar = prop_oneof![15 => prop::sample::select(accepted), 1 => prop::sample::select(refused)];
    prop::collection::vec(scalar, length).prop_map(String::from_iter)
}

const URL_ALPHABET: (&[char], &[char]) = (
    &['a', 'Z', '0', '.', '-', ':', '/', '/', '?', '=', '&', '%', '@', '~'],
    &['#', ' ', '\t', '\n', '\r', '\0', '\u{7f}', 'ñ'],
);

const NAME_ALPHABET: (&[char], &[char]) = (
    &['a', 'Z', '0', '-', '!', '#', '|', '~', '`', '^'],
    &['@', ' ', ':', '"', '(', '/', '\n', 'é'],
);

const VALUE_ALPHABET: (&[char], &[char]) = (
    &['a', '~', ' ', '\t', '"', '\u{a0}', 'é', 'ÿ'],
    &['\n', '\r', '\0', '\u{7f}', '\u{85}', 'Ā', '世'],
);

/// Flips the ASCII case of each byte for which `flips` holds.
fn recase(text: &str, flips: &[bool]) -> String {
    text.chars()
        .zip(flips.iter().chain(core::iter::repeat(&false)))
        .map(|(scalar, flip)| {
            if !flip {
                scalar
            } else if scalar.is_ascii_lowercase() {
                scalar.to_ascii_uppercase()
            } else {
                scalar.to_ascii_lowercase()
            }
        })
        .collect()
}

/// Distinct lowercase header names, in random order.
fn distinct_names(count: core::ops::Range<usize>) -> impl Strategy<Value = Vec<String>> {
    prop::collection::btree_set("x-[a-z0-9]{1,8}", count)
        .prop_map(|names| names.into_iter().collect::<Vec<_>>())
        .prop_shuffle()
}

fn pairs_of(names: &[String], values: &[String]) -> Result<Vec<(HeaderName, HeaderValue)>, TestCaseError> {
    names
        .iter()
        .zip(values.iter().chain(core::iter::repeat(&String::new())))
        .map(|(name, value)| {
            Ok((
                HeaderName::new(name.as_str()).map_err(fail)?,
                HeaderValue::new(value).map_err(fail)?,
            ))
        })
        .collect()
}

fn method() -> impl Strategy<Value = Method> {
    prop::sample::select(Method::ALL)
}

fn url() -> Result<RequestUrl, TestCaseError> {
    RequestUrl::new("https://agent.example/identifiers").map_err(fail)
}

/// `[success, redirection, client error, server error]`.
fn classes_of(status: StatusCode) -> [bool; 4] {
    [
        status.is_success(),
        status.is_redirection(),
        status.is_client_error(),
        status.is_server_error(),
    ]
}

/// The class HTTP assigns by hundreds; a 1xx code is in none of the four.
fn expected_classes(code: u16) -> [bool; 4] {
    match code / 100 {
        2 => [true, false, false, false],
        3 => [false, true, false, false],
        4 => [false, false, true, false],
        5 => [false, false, false, true],
        _ => [false; 4],
    }
}

proptest! {
    #[test]
    fn urls_are_preserved_and_decompose(
        authority in "[a-zA-Z0-9.-]{1,24}(:[0-9]{1,5})?",
        path in "(/[A-Za-z0-9._~%!$&'()*+,;=:@-]{0,16}){0,4}",
        query in proptest::option::of("[A-Za-z0-9._~%!$&'()*+,;=:@/?-]{0,32}"),
        secure in any::<bool>(),
    ) {
        let scheme = if secure { "https" } else { "http" };
        let text = match &query {
            Some(query) => format!("{scheme}://{authority}{path}?{query}"),
            None => format!("{scheme}://{authority}{path}"),
        };

        let url = RequestUrl::new(text.clone()).map_err(fail)?;
        prop_assert_eq!(url.as_str(), text.as_str());
        prop_assert_eq!(url.to_string(), text.as_str());
        prop_assert_eq!(url.scheme(), scheme);
        prop_assert_eq!(url.authority(), authority.as_str());
        prop_assert_eq!(url.query(), query.as_deref());
        prop_assert_eq!(url.path(), if path.is_empty() { "/" } else { path.as_str() });
    }

    /// Accepted URLs split into scheme, authority, path and query with nothing rewritten.
    #[test]
    fn urls_are_accepted_exactly_when_well_formed(
        prefix in prop::sample::select(&["https://", "http://", "HTTPS://", "ftp://", "https:/", "https://", ""][..]),
        rest in text_from(URL_ALPHABET, 0..40),
    ) {
        let text = format!("{prefix}{rest}");
        match (RequestUrl::new(text.as_str()), expected_parts(&text)) {
            (Ok(url), Some((scheme, authority, path, query))) => {
                prop_assert_eq!(url.as_str(), text.as_str());
                prop_assert_eq!(url.scheme(), scheme);
                prop_assert_eq!(url.authority(), authority);
                prop_assert_eq!(url.path(), path);
                prop_assert_eq!(url.query(), query);
                prop_assert!(path.starts_with('/'));
                prop_assert!(!authority.contains(['/', '?']));

                let head = format!("{scheme}://{authority}");
                let tail = text.strip_prefix(head.as_str()).ok_or_else(|| fail("no head"))?;
                let tail_path = tail.split_once('?').map_or(tail, |(path, _)| path);
                prop_assert!(tail_path == path || (tail_path.is_empty() && path == "/"));
            }
            (Err(error), None) => {
                let is_invalid = matches!(error, HttpError::InvalidUrl { .. });
                prop_assert!(is_invalid);
                prop_assert!(!error.to_string().is_empty());
            }
            (outcome, expected) => {
                return Err(fail(format!("{text:?}: got {outcome:?}, expected {expected:?}")));
            }
        }
    }

    /// A non-visible-ASCII byte or a fragment is refused at any position.
    #[test]
    fn urls_with_forbidden_bytes_are_refused(
        path in "[a-z/]{0,16}",
        query in proptest::option::of("[a-z=&]{0,16}"),
        forbidden in prop_oneof![
            prop::sample::select(&[' ', '\t', '\n', '\r', '\0', '\u{7f}', '#', 'ñ'][..]),
            any::<char>().prop_filter("visible ASCII other than #", |scalar| !scalar.is_ascii_graphic()),
        ],
        position in any::<prop::sample::Index>(),
    ) {
        let mut text = match query {
            Some(query) => format!("https://agent.example/{path}?{query}"),
            None => format!("https://agent.example/{path}"),
        };
        prop_assert!(RequestUrl::new(text.as_str()).is_ok());
        text.insert(position.index(text.len() + 1), forbidden);
        let refused = RequestUrl::new(text);
        let is_invalid = matches!(refused, Err(HttpError::InvalidUrl { .. }));
        prop_assert!(is_invalid);
    }

    /// The bound is inclusive.
    #[test]
    fn the_url_length_bound_is_exact(length in (MAX_URL_BYTES - 8)..=(MAX_URL_BYTES + 8)) {
        let prefix = "https://witness.example/";
        let text = format!("{prefix}{}", "a".repeat(length - prefix.len()));
        prop_assert_eq!(RequestUrl::new(text).is_ok(), length <= MAX_URL_BYTES);
    }

    /// Accepted exactly when a bounded non-empty token; spelling kept, case ignored on match.
    #[test]
    fn header_names_are_tokens_that_ignore_case(
        text in text_from(NAME_ALPHABET, 0..12),
        flips in prop::collection::vec(any::<bool>(), 12),
    ) {
        let valid = !text.is_empty() && text.len() <= MAX_HEADER_NAME_BYTES && text.bytes().all(is_token_byte);
        match HeaderName::new(text.as_str()) {
            Ok(name) => {
                prop_assert!(valid);
                prop_assert_eq!(name.as_str(), text.as_str());
                prop_assert_eq!(name.to_string(), text.as_str());
                prop_assert!(!name.as_str().starts_with('@'));
                let variant = recase(&text, &flips);
                prop_assert!(name.matches(&variant));
                prop_assert_eq!(&name, &HeaderName::new(variant).map_err(fail)?);
            }
            Err(error) => {
                prop_assert!(!valid);
                let is_name_error = matches!(
                    error,
                    HeaderError::EmptyName | HeaderError::NameTooLong { .. } | HeaderError::InvalidName { .. }
                );
                prop_assert!(is_name_error);
            }
        }
    }

    /// The bound is inclusive.
    #[test]
    fn the_header_name_bound_is_exact(length in (MAX_HEADER_NAME_BYTES - 4)..=(MAX_HEADER_NAME_BYTES + 4)) {
        prop_assert_eq!(HeaderName::new("n".repeat(length)).is_ok(), length <= MAX_HEADER_NAME_BYTES);
    }

    /// Trimmed, then accepted exactly when bounded and free of refused characters; idempotent.
    #[test]
    fn header_values_are_trimmed_and_control_free(text in text_from(VALUE_ALPHABET, 0..16)) {
        let trimmed = text.trim_matches([' ', '\t']);
        let valid = trimmed.chars().all(is_field_scalar);
        match HeaderValue::new(text.as_str()) {
            Ok(value) => {
                prop_assert!(valid);
                prop_assert_eq!(value.as_str(), trimmed);
                prop_assert!(!value.as_str().contains(['\r', '\n', '\0']));
                prop_assert_eq!(&HeaderValue::new(value.as_str()).map_err(fail)?, &value);
                prop_assert_eq!(value.to_string(), trimmed);
            }
            Err(error) => {
                prop_assert!(!valid);
                let is_invalid = matches!(error, HeaderError::InvalidValue { .. });
                prop_assert!(is_invalid);
            }
        }
    }

    /// The bound applies after trimming and is inclusive.
    #[test]
    fn the_header_value_bound_is_exact(length in (MAX_HEADER_VALUE_BYTES - 4)..=(MAX_HEADER_VALUE_BYTES + 4)) {
        let text = format!(" \t{} \t", "v".repeat(length));
        prop_assert_eq!(HeaderValue::new(text).is_ok(), length <= MAX_HEADER_VALUE_BYTES);
    }

    #[test]
    fn headers_keep_order_and_ignore_case(
        names in distinct_names(0..24),
        values in prop::collection::vec("[ -~]{0,16}", 24),
        flips in prop::collection::vec(any::<bool>(), 12),
    ) {
        let headers = Headers::from_pairs(pairs_of(&names, &values)?).map_err(fail)?;
        prop_assert_eq!(headers.len(), names.len());
        prop_assert_eq!(headers.is_empty(), names.is_empty());
        let kept: Vec<&str> = headers.iter().map(|(name, _)| name.as_str()).collect();
        prop_assert_eq!(&kept, &names);
        prop_assert_eq!((&headers).into_iter().count(), names.len());
        for ((name, value), (expected_name, expected_value)) in headers.iter().zip(pairs_of(&names, &values)?) {
            prop_assert_eq!(name, &expected_name);
            prop_assert_eq!(value, &expected_value);
            prop_assert_eq!(headers.get(&recase(name.as_str(), &flips)), Some(expected_value.as_str()));
            prop_assert!(headers.contains(&name.as_str().to_ascii_uppercase()));
        }
        prop_assert!(!headers.contains("y-absent"));
    }

    /// A refused duplicate (any case) leaves the collection unchanged.
    #[test]
    fn duplicate_headers_are_refused(
        names in distinct_names(1..16),
        repeat in any::<prop::sample::Index>(),
        flips in prop::collection::vec(any::<bool>(), 12),
    ) {
        let pairs = pairs_of(&names, &[])?;
        let mut headers = Headers::from_pairs(pairs.clone()).map_err(fail)?;
        let before = headers.clone();
        let original = repeat.get(&names);
        let refused = headers.insert(
            HeaderName::new(recase(original, &flips)).map_err(fail)?,
            HeaderValue::new("other").map_err(fail)?,
        );
        let is_duplicate = matches!(refused, Err(HeaderError::DuplicateHeader { .. }));
        prop_assert!(is_duplicate);
        prop_assert_eq!(&headers, &before);

        let mut repeated = pairs;
        repeated.push((HeaderName::new(recase(original, &flips)).map_err(fail)?, HeaderValue::new("x").map_err(fail)?));
        let is_duplicate = matches!(Headers::from_pairs(repeated), Err(HeaderError::DuplicateHeader { .. }));
        prop_assert!(is_duplicate);
    }

    /// Refusing one past the bound leaves the collection unchanged.
    #[test]
    fn the_header_count_bound_is_exact(count in (MAX_HEADERS - 2)..=(MAX_HEADERS + 2)) {
        let mut headers = Headers::new();
        for index in 0..count {
            let outcome = headers.insert(
                HeaderName::new(format!("x-{index}")).map_err(fail)?,
                HeaderValue::new("1").map_err(fail)?,
            );
            if index < MAX_HEADERS {
                prop_assert!(outcome.is_ok());
            } else {
                let is_too_many = matches!(outcome, Err(HeaderError::TooManyHeaders { maximum }) if maximum == MAX_HEADERS);
                prop_assert!(is_too_many);
            }
        }
        prop_assert_eq!(headers.len(), count.min(MAX_HEADERS));
    }

    #[test]
    fn received_headers_drop_every_repeated_name(
        picks in prop::collection::vec(
            (
                prop::sample::select(&["Accept", "Range", "Content-Type", "Signature", "X-A", "x-b"][..]),
                prop::collection::vec(any::<bool>(), 12),
                "[ -~]{0,8}",
            ),
            0..12,
        ),
    ) {
        let pairs: Vec<(String, String)> =
            picks.iter().map(|(name, flips, value)| (recase(name, flips), value.clone())).collect();
        let received = Headers::received(pairs.iter().map(|(name, value)| (name.as_str(), value.as_str())));

        let occurrences = |name: &str| pairs.iter().filter(|(other, _)| other.eq_ignore_ascii_case(name)).count();
        let expected: Vec<(&str, &str)> = pairs
            .iter()
            .filter(|(name, _)| occurrences(name) == 1)
            .map(|(name, value)| (name.as_str(), value.trim_matches([' ', '\t'])))
            .collect();
        let kept: Vec<(&str, &str)> = received.iter().map(|(name, value)| (name.as_str(), value.as_str())).collect();
        prop_assert_eq!(kept, expected);
    }

    /// Received headers are unique and an in-order selection of the input, values trimmed.
    #[test]
    fn received_headers_are_a_bounded_selection_of_the_input(
        pairs in prop::collection::vec((text_from(NAME_ALPHABET, 0..6), text_from(VALUE_ALPHABET, 0..8)), 0..40),
    ) {
        let received = Headers::received(pairs.iter().map(|(name, value)| (name.as_str(), value.as_str())));
        prop_assert!(received.len() <= MAX_HEADERS);
        let mut remaining = pairs.iter();
        for (index, (name, value)) in received.iter().enumerate() {
            let found = remaining.any(|(input_name, input_value)| {
                input_name == name.as_str() && input_value.trim_matches([' ', '\t']) == value.as_str()
            });
            prop_assert!(found, "{} is not from the input, in order", name);
            prop_assert!(!received.iter().skip(index + 1).any(|(other, _)| other == name));
            prop_assert_eq!(pairs.iter().filter(|(other, _)| name.matches(other)).count(), 1);
        }
    }

    #[test]
    fn distinct_received_headers_match_a_strict_collection(extra in 0_usize..8) {
        let pairs: Vec<(String, String)> =
            (0..MAX_HEADERS + extra).map(|index| (format!("x-{index}"), format!(" {index} "))).collect();
        let received = Headers::received(pairs.iter().map(|(name, value)| (name.as_str(), value.as_str())));
        let mut strict = Vec::new();
        for (name, value) in pairs.iter().take(MAX_HEADERS) {
            strict.push((HeaderName::new(name.as_str()).map_err(fail)?, HeaderValue::new(value).map_err(fail)?));
        }
        prop_assert_eq!(received, Headers::from_pairs(strict).map_err(fail)?);
    }

    /// Includes the default limit, an optional deadline, and absent versus empty bodies.
    #[test]
    fn requests_carry_what_they_were_given(
        method in method(),
        names in distinct_names(0..8),
        values in prop::collection::vec("[ -~]{0,16}", 8),
        body in proptest::option::of(prop::collection::vec(any::<u8>(), 0..256)),
        limit in proptest::option::of(0_usize..=MAX_RESPONSE_BODY_LIMIT),
        deadline in proptest::option::of(any::<u64>().prop_map(Duration::from_nanos)),
    ) {
        let url = url()?;
        let pairs = pairs_of(&names, &values)?;
        let mut builder = Request::builder(method, url.clone());
        for (name, value) in pairs.clone() {
            builder = builder.header(name, value);
        }
        if let Some(limit) = limit {
            builder = builder.response_limit(limit);
        }
        if let Some(deadline) = deadline {
            builder = builder.deadline(deadline);
        }
        if let Some(body) = &body {
            builder = builder.body(body.clone());
        }
        let request = builder.build().map_err(fail)?;

        prop_assert_eq!(request.method(), method);
        prop_assert_eq!(request.url(), &url);
        prop_assert_eq!(request.response_limit(), limit.unwrap_or(DEFAULT_RESPONSE_BODY_LIMIT));
        prop_assert_eq!(request.deadline(), deadline);
        prop_assert_eq!(request.body(), body.as_deref());
        prop_assert_eq!(request.headers(), &Headers::from_pairs(pairs).map_err(fail)?);
    }

    /// A name repeated across `headers` and `header`, in any case, is refused at build.
    #[test]
    fn request_headers_are_ordered_and_unique(
        names in distinct_names(1..12),
        split in any::<prop::sample::Index>(),
        repeat in any::<prop::sample::Index>(),
        flips in prop::collection::vec(any::<bool>(), 12),
    ) {
        let pairs = pairs_of(&names, &[])?;
        let (first, second) = pairs.split_at(split.index(pairs.len() + 1));
        let collection = Headers::from_pairs(first.to_vec()).map_err(fail)?;
        let mut builder = Request::builder(Method::Post, url()?).headers(&collection);
        for (name, value) in second.iter().cloned() {
            builder = builder.header(name, value);
        }
        let request = builder.clone().build().map_err(fail)?;
        let kept: Vec<&str> = request.headers().iter().map(|(name, _)| name.as_str()).collect();
        prop_assert_eq!(&kept, &names);

        let repeated = builder
            .header(HeaderName::new(recase(repeat.get(&names), &flips)).map_err(fail)?, HeaderValue::new("again").map_err(fail)?)
            .build();
        let is_duplicate = matches!(
            &repeated,
            Err(HttpError::Header { source }) if matches!(**source, HeaderError::DuplicateHeader { .. })
        );
        prop_assert!(is_duplicate);
        let has_source = repeated.err().and_then(|error| error.source().map(ToString::to_string)).is_some();
        prop_assert!(has_source);
    }

    /// Covers both the request body bound and the response limit bound.
    #[test]
    fn request_bounds_hold_exactly(over in 0_usize..64) {
        let url = url()?;
        let accepted = Request::builder(Method::Post, url.clone())
            .body(vec![0_u8; MAX_REQUEST_BODY_BYTES - over])
            .response_limit(MAX_RESPONSE_BODY_LIMIT - over)
            .build();
        prop_assert!(accepted.is_ok());

        let refused = Request::builder(Method::Post, url.clone())
            .body(vec![0_u8; MAX_REQUEST_BODY_BYTES + over + 1])
            .build();
        let is_too_large = matches!(
            refused,
            Err(HttpError::RequestBodyTooLarge { maximum, actual })
                if maximum == MAX_REQUEST_BODY_BYTES && actual == MAX_REQUEST_BODY_BYTES + over + 1
        );
        prop_assert!(is_too_large);

        let limit_refused = Request::builder(Method::Get, url)
            .response_limit(MAX_RESPONSE_BODY_LIMIT + over + 1)
            .build();
        let limit_too_large = matches!(limit_refused, Err(HttpError::ResponseLimitTooLarge { .. }));
        prop_assert!(limit_too_large);
    }

    #[test]
    fn debug_never_shows_header_values_or_body(
        method in method(),
        secret in "hdr[a-z]{8}",
        body in proptest::option::of("bdy[a-z]{8}"),
    ) {
        let mut builder = Request::builder(method, url()?)
            .header(HeaderName::new("Authorization").map_err(fail)?, HeaderValue::new(secret.as_str()).map_err(fail)?);
        if let Some(body) = &body {
            builder = builder.body(body.as_bytes());
        }
        let size = format!("body_bytes: {:?}", body.as_ref().map(String::len));
        for rendered in [format!("{builder:?}"), format!("{:?}", builder.clone().build().map_err(fail)?)] {
            prop_assert!(!rendered.contains(&secret), "{}", rendered);
            if let Some(body) = &body {
                prop_assert!(!rendered.contains(body.as_str()), "{}", rendered);
            }
            prop_assert!(rendered.contains(&size), "{}", rendered);
            prop_assert!(rendered.contains("agent.example/identifiers"), "{}", rendered);
        }
    }

    /// A status lands in at most one class and orders and prints as its number.
    #[test]
    fn statuses_are_ranged_and_classified(code in any::<u16>(), other in 100_u16..=599) {
        match StatusCode::new(code) {
            Ok(status) => {
                prop_assert!((100..=599).contains(&code));
                prop_assert_eq!(status.as_u16(), code);
                prop_assert_eq!(status.to_string(), code.to_string());
                prop_assert_eq!(classes_of(status), expected_classes(code));
                let other_status = StatusCode::new(other).map_err(fail)?;
                prop_assert_eq!(status.cmp(&other_status), code.cmp(&other));
                prop_assert_eq!(status == other_status, code == other);
            }
            Err(error) => {
                prop_assert!(!(100..=599).contains(&code));
                let is_invalid = matches!(error, HttpError::InvalidStatus { status } if status == code);
                prop_assert!(is_invalid);
            }
        }
    }

    #[test]
    fn responses_carry_what_they_were_given(
        code in 100_u16..=599,
        names in distinct_names(0..8),
        body in prop::collection::vec(any::<u8>(), 0..256),
    ) {
        let headers = Headers::from_pairs(pairs_of(&names, &[])?).map_err(fail)?;
        let response = Response::new(StatusCode::new(code).map_err(fail)?, headers.clone(), body.clone()).map_err(fail)?;
        prop_assert_eq!(response.status().as_u16(), code);
        prop_assert_eq!(response.headers(), &headers);
        prop_assert_eq!(response.body(), body.as_slice());
        prop_assert_eq!(response.into_body(), body);
    }

    #[test]
    fn the_response_limit_is_enforced_exactly(size in 0_usize..512, limit in 0_usize..512) {
        let response = Response::new(StatusCode::new(200).map_err(fail)?, Headers::new(), vec![7_u8; size]).map_err(fail)?;
        match response.within_limit(limit) {
            Ok(response) => {
                prop_assert!(size <= limit);
                prop_assert_eq!(response.body().len(), size);
            }
            Err(error) => {
                prop_assert!(size > limit);
                let is_too_large =
                    matches!(error, HttpError::ResponseBodyTooLarge { limit: seen, actual } if seen == limit && actual == size);
                prop_assert!(is_too_large);
            }
        }
    }
}

#[test]
fn every_class_boundary_lands_in_its_class() -> Result<(), HttpError> {
    for (code, expected) in [
        (100, [false; 4]),
        (199, [false; 4]),
        (200, [true, false, false, false]),
        (299, [true, false, false, false]),
        (300, [false, true, false, false]),
        (399, [false, true, false, false]),
        (400, [false, false, true, false]),
        (499, [false, false, true, false]),
        (500, [false, false, false, true]),
        (599, [false, false, false, true]),
    ] {
        assert_eq!(classes_of(StatusCode::new(code)?), expected, "{code}");
    }
    Ok(())
}

#[test]
fn methods_have_distinct_uppercase_spellings() {
    for (index, method) in Method::ALL.iter().enumerate() {
        assert_eq!(method.to_string(), method.as_str());
        assert_eq!(method.as_str(), method.as_str().to_ascii_uppercase());
        assert!(
            Method::ALL
                .iter()
                .skip(index + 1)
                .all(|other| other.as_str() != method.as_str())
        );
    }
}

#[test]
fn a_response_body_is_bounded_regardless_of_any_request() -> Result<(), Box<dyn Error>> {
    let status = StatusCode::new(200)?;
    let mut body = vec![0_u8; MAX_RESPONSE_BODY_LIMIT];
    let accepted = Response::new(status, Headers::new(), body.clone())?;
    assert_eq!(accepted.body().len(), MAX_RESPONSE_BODY_LIMIT);

    body.push(0);
    assert!(matches!(
        Response::new(status, Headers::new(), body),
        Err(HttpError::ResponseBodyTooLarge { limit, actual })
            if limit == MAX_RESPONSE_BODY_LIMIT && actual == MAX_RESPONSE_BODY_LIMIT + 1
    ));
    Ok(())
}
