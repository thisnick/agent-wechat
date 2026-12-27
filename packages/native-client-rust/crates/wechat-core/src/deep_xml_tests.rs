//! The sender of a message decides how deeply its XML is nested. The readers check the depth
//! only after parsing, so the parser itself must not use the stack for each level: running out
//! of it stops the whole daemon, not only the reading of that message.

/// More levels than a 2 MiB stack holds when each one is a function call. `app_fields` accepts
/// up to 20,000 elements, so it parses all of them before it refuses the depth.
const LEVELS: usize = 19_000;

#[test]
fn a_very_deeply_nested_app_message_is_refused() {
    let nested = format!("{}x{}", "<a>".repeat(LEVELS), "</a>".repeat(LEVELS));
    let content =
        format!("<msg><appmsg><title>Deep</title><type>5</type><des>{nested}</des></appmsg></msg>");
    assert!(crate::sync_projection::app_fields(content.as_bytes()).is_err());
}
