//! Shared reading helpers for message XML parsers. Kept `pub(crate)` so the
//! published API exposes no `roxmltree` types.
use roxmltree::Node;

/// The one child element named `name`, without a namespace. None when there is
/// no such child or more than one.
pub(crate) fn only_child<'a, 'input>(
    node: Node<'a, 'input>,
    name: &str,
) -> Option<Node<'a, 'input>> {
    let mut matches = node
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == name);
    let first = matches.next()?;
    (matches.next().is_none() && first.tag_name().namespace().is_none()).then_some(first)
}

/// The text of an element that has no child elements, including CDATA. None when
/// the element has child elements.
pub(crate) fn leaf(node: Node<'_, '_>) -> Option<String> {
    if node.children().any(|n| n.is_element()) {
        return None;
    }
    Some(
        node.children()
            .filter(|n| n.is_text())
            .filter_map(|n| n.text())
            .collect(),
    )
}
