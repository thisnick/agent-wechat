//! Turns an Official Account article page into Markdown.
//!
//! The page is parsed as HTML and never run: scripts, styles, embedded players and hidden
//! elements are dropped. The body is the `#js_content` element; title, author, account name
//! and publish time come from the elements and the one script variable the page carries
//! them in.
use scraper::{ElementRef, Html, Node, Selector};

/// Nesting beyond this is read as plain text, so a hostile page cannot exhaust the stack.
const MAX_DEPTH: usize = 200;

/// What an article page says about itself, its body as Markdown, and its visible media.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ArticlePage {
    pub title: Option<String>,
    pub author: Option<String>,
    pub account_name: Option<String>,
    /// Publish time in seconds since the Unix epoch.
    pub published_at: Option<i64>,
    pub markdown: String,
    pub media: Vec<crate::article_media::ArticleMedia>,
}

/// Why an HTTP 200 article page produced no readable article content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ArticleParseError {
    /// The page has no `#js_content` container.
    BodyMissing,
    /// The page has `#js_content`, but it contains no readable Markdown or visible media.
    BodyEmpty,
}

/// Read an article page. Returns [`ArticleParseError::BodyMissing`] when `#js_content` is
/// absent and [`ArticleParseError::BodyEmpty`] when `#js_content` yields no readable content.
pub(crate) fn convert(html: &str) -> Result<ArticlePage, ArticleParseError> {
    let document = Html::parse_document(html);
    let body = first(&document, "#js_content").ok_or(ArticleParseError::BodyMissing)?;
    let markdown = blocks(body, 0).join("\n\n");
    let media = crate::article_media::extract(body);
    if markdown.is_empty() && media.is_empty() {
        return Err(ArticleParseError::BodyEmpty);
    }
    Ok(ArticlePage {
        title: text_of(&document, "#activity-name")
            .or_else(|| meta(&document, "meta[property=\"og:title\"]")),
        author: text_of(&document, "#js_author_name")
            .or_else(|| meta(&document, "meta[name=\"author\"]")),
        account_name: text_of(&document, "#js_name"),
        published_at: publish_time(&document),
        markdown,
        media,
    })
}

fn first<'a>(document: &'a Html, selector: &str) -> Option<ElementRef<'a>> {
    let selector = Selector::parse(selector).ok()?;
    document.select(&selector).next()
}

fn text_of(document: &Html, selector: &str) -> Option<String> {
    let text = collapse(&first(document, selector)?.text().collect::<String>());
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn meta(document: &Html, selector: &str) -> Option<String> {
    let content = collapse(first(document, selector)?.value().attr("content")?);
    let content = content.trim();
    (!content.is_empty()).then(|| content.to_owned())
}

/// The page fills its visible publish time from `var ct = "<seconds>"` in a script.
fn publish_time(document: &Html) -> Option<i64> {
    let scripts = Selector::parse("script").ok()?;
    document.select(&scripts).find_map(|script| {
        let source = script.text().collect::<String>();
        let rest = source.split("var ct = \"").nth(1)?;
        let digits = rest.split('"').next()?;
        let seconds = digits.parse::<i64>().ok()?;
        (digits.len() <= 12 && seconds > 0).then_some(seconds)
    })
}

/// Runs of white space become one space; a run at either end is kept as one space, so
/// neighbouring pieces of a sentence stay apart. Other control characters are removed.
fn collapse(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut gap = false;
    for c in text.chars() {
        if c.is_whitespace() || matches!(c, '\u{200b}' | '\u{feff}') {
            gap = true;
        } else if c.is_control() {
            // Never text: a page cannot put terminal or other control codes in the output.
        } else {
            if gap {
                out.push(' ');
            }
            gap = false;
            out.push(c);
        }
    }
    if gap {
        out.push(' ');
    }
    out
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '*' | '`' | '[' | ']' | '<') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn dropped(element: ElementRef<'_>) -> bool {
    let name = element.value().name();
    if matches!(
        name,
        "script"
            | "style"
            | "noscript"
            | "iframe"
            | "svg"
            | "template"
            | "link"
            | "meta"
            | "head"
            | "object"
            | "embed"
            | "form"
            | "input"
            | "button"
            | "select"
            | "textarea"
            | "audio"
            | "video"
            | "canvas"
            | "mpvoice"
            | "mpvideo"
            | "qqmusic"
    ) || name.starts_with("mp-")
    {
        return true;
    }
    element.value().attr("style").is_some_and(|style| {
        let style: String = style
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_ascii_lowercase();
        style.contains("display:none")
    })
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "p" | "div"
            | "section"
            | "article"
            | "figure"
            | "figcaption"
            | "center"
            | "header"
            | "footer"
            | "main"
            | "aside"
            | "details"
            | "summary"
            | "dl"
            | "dt"
            | "dd"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "ul"
            | "ol"
            | "li"
            | "blockquote"
            | "pre"
            | "table"
            | "hr"
    )
}

/// A paragraph that would otherwise read as a heading, quote or list item keeps its text.
fn paragraph(run: &str) -> Option<String> {
    let lines: Vec<String> = run
        .lines()
        .map(|line| {
            line.split(' ')
                .filter(|word| !word.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|line| !line.is_empty())
        .collect();
    if lines.is_empty() {
        return None;
    }
    Some(
        lines
            .iter()
            .map(|line| literal_line(line))
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

/// A line of text that starts like a heading, quote, list item or rule gets a backslash, so
/// it stays text.
fn literal_line(line: &str) -> String {
    let rule = line.len() >= 3
        && ["-", "=", "_"]
            .iter()
            .any(|mark| line.replace(' ', "").replace(mark, "").is_empty());
    let marker =
        line.starts_with(['#', '>']) || line.starts_with("- ") || line.starts_with("+ ") || rule;
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let numbered = digits > 0 && line[digits..].starts_with(". ");
    if marker {
        format!("\\{line}")
    } else if numbered {
        format!("{}\\{}", &line[..digits], &line[digits..])
    } else {
        line.to_owned()
    }
}

/// Add a piece of inline Markdown to a run. A bold run that directly follows another, as
/// the editor writes when it splits one bold phrase into several elements, joins it.
fn push_inline(run: &mut String, piece: &str) {
    match piece.strip_prefix("**") {
        Some(rest) if run.ends_with("**") && !rest.starts_with('*') => {
            run.truncate(run.len() - 2);
            run.push_str(rest);
        }
        _ => run.push_str(piece),
    }
}

/// The Markdown blocks of an element's children: runs of inline content become paragraphs,
/// and block elements between them contribute their own blocks.
fn blocks(element: ElementRef<'_>, depth: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut run = String::new();
    for child in element.children() {
        match child.value() {
            Node::Text(text) => run.push_str(&escape(&collapse(text))),
            Node::Element(value) => {
                let Some(child) = ElementRef::wrap(child) else {
                    continue;
                };
                if dropped(child) {
                    continue;
                }
                if !is_block(value.name()) {
                    push_inline(&mut run, &inline(child, depth + 1));
                    continue;
                }
                out.extend(paragraph(&run));
                run.clear();
                out.extend(block(child, depth + 1));
            }
            _ => {}
        }
    }
    out.extend(paragraph(&run));
    out
}

fn block(element: ElementRef<'_>, depth: usize) -> Vec<String> {
    if depth > MAX_DEPTH {
        let text = escape(&collapse(&element.text().collect::<String>()));
        return paragraph(&text).into_iter().collect();
    }
    let name = element.value().name();
    match name {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let level = usize::from(name.as_bytes()[1] - b'0');
            let text = inline(element, depth).replace('\n', " ");
            let text = text.trim();
            if text.is_empty() {
                Vec::new()
            } else {
                vec![format!("{} {text}", "#".repeat(level))]
            }
        }
        "ul" | "ol" => list(element, name == "ol", depth),
        "blockquote" => {
            let inner = blocks(element, depth).join("\n\n");
            if inner.is_empty() {
                return Vec::new();
            }
            let quoted: Vec<String> = inner
                .lines()
                .map(|line| {
                    if line.is_empty() {
                        ">".to_owned()
                    } else {
                        format!("> {line}")
                    }
                })
                .collect();
            vec![quoted.join("\n")]
        }
        "pre" => code_block(element).into_iter().collect(),
        "table" => table(element, depth),
        "hr" => vec!["---".to_owned()],
        _ => blocks(element, depth),
    }
}

fn list(element: ElementRef<'_>, ordered: bool, depth: usize) -> Vec<String> {
    let mut items: Vec<String> = Vec::new();
    for child in element.children() {
        // Text or an element placed straight inside the list, such as a nested list
        // outside any item, belongs to the item before it.
        let (inner, item) = match child.value() {
            Node::Text(text) => (
                paragraph(&escape(&collapse(text))).unwrap_or_default(),
                false,
            ),
            Node::Element(value) => {
                let Some(child) = ElementRef::wrap(child) else {
                    continue;
                };
                if dropped(child) {
                    continue;
                }
                if value.name() == "li" {
                    (blocks(child, depth + 1).join("\n\n"), true)
                } else if is_block(value.name()) {
                    (block(child, depth + 1).join("\n\n"), false)
                } else {
                    (
                        paragraph(&inline(child, depth + 1)).unwrap_or_default(),
                        false,
                    )
                }
            }
            _ => continue,
        };
        // The line numbers beside a code block are a list of empty items.
        if inner.is_empty() {
            continue;
        }
        let marker = if ordered {
            format!("{}. ", items.len() + 1)
        } else {
            "- ".to_owned()
        };
        let indent = " ".repeat(marker.len());
        let continues = !item && !items.is_empty();
        let mut text = String::new();
        for (index, line) in inner.lines().enumerate() {
            if index > 0 {
                text.push('\n');
            }
            if index == 0 && !continues {
                text.push_str(&marker);
            } else if !line.is_empty() {
                text.push_str(&indent);
            }
            text.push_str(line);
        }
        match items.last_mut() {
            Some(last) if continues => {
                last.push('\n');
                last.push_str(&text);
            }
            _ => items.push(text),
        }
    }
    if items.is_empty() {
        Vec::new()
    } else {
        vec![items.join("\n")]
    }
}

/// The text of code, with a new line for each `br`.
fn code_text(element: ElementRef<'_>) -> String {
    let mut text = String::new();
    for node in element.descendants() {
        match node.value() {
            Node::Text(piece) => text.push_str(piece),
            Node::Element(value) if value.name() == "br" => text.push('\n'),
            _ => {}
        }
    }
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

/// A code block. The editor writes each line as its own `code` element; other tools write
/// one element with a `br` between lines.
fn code_block(element: ElementRef<'_>) -> Option<String> {
    let lines: Vec<String> = element
        .children()
        .filter_map(ElementRef::wrap)
        .filter(|child| child.value().name() == "code")
        .map(code_text)
        .collect();
    let code = if lines.len() > 1 {
        lines.join("\n")
    } else {
        code_text(element)
    };
    let code = code.replace('\u{a0}', " ");
    let code = code.trim_matches('\n');
    if code.trim().is_empty() {
        return None;
    }
    let language: String = element
        .value()
        .attr("data-lang")
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '#'))
        .take(24)
        .collect();
    let longest = code
        .lines()
        .map(|line| line.trim_start().chars().take_while(|c| *c == '`').count())
        .max()
        .unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    Some(format!("{fence}{language}\n{code}\n{fence}"))
}

fn rows(element: ElementRef<'_>) -> Vec<ElementRef<'_>> {
    let mut found = Vec::new();
    for child in element.children().filter_map(ElementRef::wrap) {
        match child.value().name() {
            "tr" => found.push(child),
            "thead" | "tbody" | "tfoot" => found.extend(rows(child)),
            _ => {}
        }
    }
    found
}

fn cells(row: ElementRef<'_>) -> Vec<ElementRef<'_>> {
    row.children()
        .filter_map(ElementRef::wrap)
        .filter(|cell| matches!(cell.value().name(), "td" | "th"))
        .collect()
}

/// A Markdown table when every row has the same number of plain cells; a table used for
/// layout, with merged cells or blocks inside, is read cell by cell instead.
fn table(element: ElementRef<'_>, depth: usize) -> Vec<String> {
    let grid: Vec<Vec<ElementRef<'_>>> = rows(element).into_iter().map(cells).collect();
    let width = grid.first().map_or(0, Vec::len);
    let merged = |cell: &ElementRef<'_>| {
        ["rowspan", "colspan"].iter().any(|name| {
            cell.value()
                .attr(name)
                .is_some_and(|span| span.trim() != "1")
        })
    };
    let nested = |cell: &ElementRef<'_>| {
        cell.descendants()
            .skip(1)
            .filter_map(ElementRef::wrap)
            .any(|inner| {
                matches!(
                    inner.value().name(),
                    "table" | "ul" | "ol" | "pre" | "blockquote" | "img"
                )
            })
    };
    let simple = width > 1
        && grid.len() > 1
        && grid
            .iter()
            .all(|row| row.len() == width && !row.iter().any(|cell| merged(cell) || nested(cell)));
    if !simple {
        return grid
            .into_iter()
            .flatten()
            .flat_map(|cell| blocks(cell, depth + 1))
            .collect();
    }
    let mut lines = Vec::new();
    for (index, row) in grid.iter().enumerate() {
        let texts: Vec<String> = row
            .iter()
            .map(|cell| {
                inline(*cell, depth + 1)
                    .replace('\n', " ")
                    .replace('|', "\\|")
                    .trim()
                    .to_owned()
            })
            .collect();
        lines.push(format!("| {} |", texts.join(" | ")));
        if index == 0 {
            lines.push(format!("|{}", " --- |".repeat(width)));
        }
    }
    vec![lines.join("\n")]
}

fn web_address(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let full = if let Some(rest) = raw.strip_prefix("//") {
        format!("https://{rest}")
    } else {
        raw.to_owned()
    };
    let parsed = url::Url::parse(&full).ok()?;
    (matches!(parsed.scheme(), "http" | "https") && parsed.host_str().is_some())
        .then(|| String::from(parsed).replace('(', "%28").replace(')', "%29"))
}

/// The page shows a placeholder in `src` and keeps the picture's address in `data-src`.
fn image(element: ElementRef<'_>) -> String {
    let value = element.value();
    let Some(address) = ["data-src", "src"]
        .iter()
        .find_map(|name| value.attr(name).and_then(web_address))
    else {
        return String::new();
    };
    let alt = escape(collapse(value.attr("alt").unwrap_or_default()).trim());
    format!("![{alt}]({address})")
}

fn wrapped(marker: &str, inner: &str) -> String {
    let text = inner.trim();
    if text.is_empty() || text.contains('\n') {
        return inner.to_owned();
    }
    let lead = &inner[..inner.len() - inner.trim_start().len()];
    let tail = &inner[inner.trim_end().len()..];
    format!("{lead}{marker}{text}{marker}{tail}")
}

/// Inline Markdown for an element and everything inside it.
fn inline(element: ElementRef<'_>, depth: usize) -> String {
    if depth > MAX_DEPTH {
        return escape(&collapse(&element.text().collect::<String>()));
    }
    let name = element.value().name();
    match name {
        "br" => return "\n".to_owned(),
        "img" => return image(element),
        "code" | "kbd" | "samp" => {
            let code = collapse(&element.text().collect::<String>());
            let code = code.trim();
            return if code.is_empty() {
                String::new()
            } else if code.contains('`') {
                format!("`` {code} ``")
            } else {
                format!("`{code}`")
            };
        }
        _ => {}
    }
    let mut inner = String::new();
    for child in element.children() {
        match child.value() {
            Node::Text(text) => inner.push_str(&escape(&collapse(text))),
            Node::Element(value) => {
                let Some(child) = ElementRef::wrap(child) else {
                    continue;
                };
                if dropped(child) {
                    continue;
                }
                let block = is_block(value.name());
                if block && !inner.is_empty() && !inner.ends_with('\n') {
                    inner.push('\n');
                }
                push_inline(&mut inner, &inline(child, depth + 1));
                if block && !inner.ends_with('\n') {
                    inner.push('\n');
                }
            }
            _ => {}
        }
    }
    match name {
        "strong" | "b" => wrapped("**", &inner),
        "em" | "i" => wrapped("*", &inner),
        "a" => {
            let address = element.value().attr("href").and_then(web_address);
            let text = inner.trim();
            match address {
                Some(address) if !text.is_empty() && !text.contains('\n') => {
                    format!("[{text}]({address})")
                }
                _ => inner,
            }
        }
        _ => inner,
    }
}

#[cfg(test)]
#[path = "article_markdown_tests.rs"]
mod tests;
