//! The content types and header names KERI uses over HTTP.

/// Content type of one KERI message sent as a request body, its attachments in a header.
pub const CESR_JSON: &str = "application/cesr+json";

/// Content type of a CESR stream of JSON messages with their attachments.
pub const JSON_CESR: &str = "application/json+cesr";

/// Content type of a JSON body.
pub const JSON: &str = "application/json";

/// Content type of a JSON schema.
pub const SCHEMA_JSON: &str = "application/schema+json";

/// Content type of a server-sent event stream.
pub const EVENT_STREAM: &str = "text/event-stream";

/// Header carrying the attachments of the message in the body.
pub const CESR_ATTACHMENT: &str = "CESR-ATTACHMENT";

/// Header naming the identifier a message is addressed to.
pub const CESR_DESTINATION: &str = "CESR-DESTINATION";

/// Header naming the identifier an OOBI answer is about.
pub const KERI_AID: &str = "KERI-AID";
