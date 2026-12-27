//! What this crate relies on from the XML parser for messages other people send. The parser is
//! a dependency, so an update could change either behaviour.
use crate::sync_projection::app_fields;

/// More levels than a 2 MiB stack holds when each one is a function call. `app_fields` accepts
/// up to 20,000 elements, so it parses all of them before it refuses the depth.
const LEVELS: usize = 19_000;

/// The readers check the depth only after parsing, so the parser itself must not use the stack
/// for each level: running out of it stops the whole daemon, not only the reading of that
/// message.
#[test]
fn a_very_deeply_nested_app_message_is_refused() {
    let nested = format!("{}x{}", "<a>".repeat(LEVELS), "</a>".repeat(LEVELS));
    let content =
        format!("<msg><appmsg><title>Deep</title><type>5</type><des>{nested}</des></appmsg></msg>");
    assert!(app_fields(content.as_bytes()).is_err());
}

/// Two references to the halves of a surrogate pair, as some software writes an emoji, are not
/// allowed in XML. The message must still be readable. `roxmltree` 0.21.3 refuses it.
#[test]
fn references_to_half_a_character_do_not_make_a_message_unreadable() {
    let content = "<msg><appmsg><title>Hi &#xD83D;&#xDE00;!</title><type>5</type></appmsg></msg>";
    assert_eq!(
        app_fields(content.as_bytes()).unwrap(),
        (5, Some("Hi \u{fffd}\u{fffd}!".into()))
    );
}
