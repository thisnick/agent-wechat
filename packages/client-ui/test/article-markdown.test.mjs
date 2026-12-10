import test from "node:test";
import assert from "node:assert/strict";
import { MAX_BLOCK_DEPTH, MAX_INLINE_DEPTH, parseArticleMarkdown, parseInline, webAddress } from "../src/article-markdown.ts";

const text = (value) => ({ kind: "text", text: value });
const paragraph = (...children) => ({ kind: "paragraph", children });

/** Every node of a tree, blocks and inline alike. */
function nodes(tree) {
  const found = [];
  const visit = (node) => {
    if (Array.isArray(node)) return node.forEach(visit);
    if (!node || typeof node !== "object") return;
    found.push(node);
    for (const key of ["children", "items", "head", "rows"]) visit(node[key]);
  };
  visit(tree);
  return found;
}

// The Markdown the daemon's converter is tested to produce for its synthetic article page
// (wechat-core, article_markdown_tests.rs), so this reads the daemon's output, not ours.
const DAEMON_MARKDOWN =
  String.raw`![](https://img.example.invalid/cover/640?wx_fmt=png&from=appmsg)

## First heading

Opening sentence, with a second part and 2 \* 3 \[note\].

Plain start **bold words** then *stressed* then [a link](https://example.invalid/read?a=1&b=%282%29).

First line
second line

1\. not a list

![A \[chart\]](https://img.example.invalid/body/1?wx_fmt=jpeg)

- First item
- Second item

  1. Nested one
  2. Nested two

> Quoted line one
>
> Quoted line two

` +
  '```python\ndef greet(name):\n    return f"hi {name}" * 2\nprint(greet("a"))\n```' +
  String.raw`

| Name | Value |
| --- | --- |
| alpha | 1 \| 2 |

![](https://img.example.invalid/layout/1)

Left cell

Right cell

---

Inline ` +
  "`let x = 1;`" +
  ` ends.

Not a real link`;

test("the daemon's article Markdown becomes the blocks it describes", () => {
  assert.deepEqual(parseArticleMarkdown(DAEMON_MARKDOWN), [
    paragraph({ kind: "image", src: "https://img.example.invalid/cover/640?wx_fmt=png&from=appmsg", alt: "" }),
    { kind: "heading", level: 2, children: [text("First heading")] },
    paragraph(text("Opening sentence, with a second part and 2 * 3 [note].")),
    paragraph(
      text("Plain start "),
      { kind: "strong", children: [text("bold words")] },
      text(" then "),
      { kind: "emphasis", children: [text("stressed")] },
      text(" then "),
      { kind: "link", href: "https://example.invalid/read?a=1&b=%282%29", children: [text("a link")] },
      text("."),
    ),
    paragraph(text("First line"), { kind: "break" }, text("second line")),
    paragraph(text("1. not a list")),
    paragraph({ kind: "image", src: "https://img.example.invalid/body/1?wx_fmt=jpeg", alt: "A [chart]" }),
    {
      kind: "list",
      ordered: false,
      items: [
        [paragraph(text("First item"))],
        [paragraph(text("Second item")), { kind: "list", ordered: true, items: [[paragraph(text("Nested one"))], [paragraph(text("Nested two"))]] }],
      ],
    },
    { kind: "quote", children: [paragraph(text("Quoted line one")), paragraph(text("Quoted line two"))] },
    { kind: "code", language: "python", text: 'def greet(name):\n    return f"hi {name}" * 2\nprint(greet("a"))' },
    { kind: "table", head: [[text("Name")], [text("Value")]], rows: [[[text("alpha")], [text("1 | 2")]]] },
    paragraph({ kind: "image", src: "https://img.example.invalid/layout/1", alt: "" }),
    paragraph(text("Left cell")),
    paragraph(text("Right cell")),
    { kind: "rule" },
    paragraph(text("Inline "), { kind: "code", text: "let x = 1;" }, text(" ends.")),
    paragraph(text("Not a real link")),
  ]);
});

test("text the converter escaped stays text", () => {
  assert.deepEqual(parseArticleMarkdown("\\# not a heading\n\\> not a quote\n\\- not an item\n\\---"), [
    paragraph(text("# not a heading"), { kind: "break" }, text("> not a quote"), { kind: "break" }, text("- not an item"), { kind: "break" }, text("---")),
  ]);
  assert.deepEqual(parseInline("a \\*b\\* \\`c\\` \\<i\\> \\\\ end\\"), [text("a *b* `c` <i> \\ end\\")]);
});

test("raw HTML is never anything but text", () => {
  const hostile =
    '<script>alert(1)</script>\n\n<img src=x onerror="alert(1)">\n\n<a href="javascript:alert(1)">x</a> <iframe src="https://example.invalid"></iframe>';
  const tree = parseArticleMarkdown(hostile);
  assert.deepEqual(
    nodes(tree).map((node) => node.kind),
    ["paragraph", "text", "paragraph", "text", "paragraph", "text"],
  );
  assert.equal(tree[0].children[0].text, "<script>alert(1)</script>");
  assert.equal(tree[1].children[0].text, '<img src=x onerror="alert(1)">');
});

test("links and images keep only plain web addresses", () => {
  assert.equal(webAddress("https://example.invalid/a?b=1"), "https://example.invalid/a?b=1");
  assert.equal(webAddress("HTTP://example.invalid/"), "http://example.invalid/");
  for (const address of [
    "javascript:alert(1)",
    "JaVaScRiPt:alert(1)",
    "data:text/html,<script>alert(1)</script>",
    "vbscript:x",
    "file:///etc/passwd",
    "blob:https://example.invalid/1",
    "//example.invalid/x",
    "/relative",
    "https://user:secret@example.invalid/",
    "weixin://dl/chat",
    "",
  ]) {
    assert.equal(webAddress(address), null, address);
    for (const source of [`[label](${address})`, `![label](${address})`])
      assert.ok(!nodes(parseInline(source)).some((node) => node.kind === "link" || node.kind === "image"), source);
  }
  assert.deepEqual(parseInline("[go](javascript:alert) and ![shot](data:image/png;base64,AAAA) and ![](javascript:x)"), [text("go and shot and ")]);
  // A tab or new line inside the address is not an address at all.
  assert.deepEqual(parseInline("[x](java\tscript:alert)"), [text("[x](java\tscript:alert)")]);
  const tree = parseArticleMarkdown(
    "[a](https://example.invalid/1) ![b](http://example.invalid/2.png) [![c](https://example.invalid/3.png)](https://example.invalid/4)",
  );
  assert.deepEqual(
    nodes(tree)
      .filter((node) => node.kind === "link" || node.kind === "image")
      .map((node) => node.href ?? node.src),
    ["https://example.invalid/1", "http://example.invalid/2.png", "https://example.invalid/4", "https://example.invalid/3.png"],
  );
});

test("emphasis nests, joins a word and stays literal when it never closes", () => {
  const strong = (...children) => ({ kind: "strong", children });
  const emphasis = (...children) => ({ kind: "emphasis", children });
  assert.deepEqual(parseInline("***both***"), [strong(emphasis(text("both")))]);
  assert.deepEqual(parseInline("*a **b***"), [emphasis(text("a "), strong(text("b")))]);
  assert.deepEqual(parseInline("**a *b***"), [strong(text("a "), emphasis(text("b")))]);
  assert.deepEqual(parseInline("**open and *also open"), [text("**open and *also open")]);
  assert.deepEqual(parseInline("2 * 3 ** 4"), [text("2 * 3 ** 4")]);
  // An empty bold element reaches the Markdown as a bare run beside the text; it is left out.
  assert.deepEqual(parseInline("**a**b****"), [strong(text("a")), text("b")]);
  assert.deepEqual(parseInline("****a****"), [strong(strong(text("a")))]);
  assert.deepEqual(parseInline("**[bold link](https://example.invalid/)**"), [
    strong({ kind: "link", href: "https://example.invalid/", children: [text("bold link")] }),
  ]);
  // Emphasis does not reach across a link's edge.
  assert.deepEqual(parseInline("*a [b* c](https://example.invalid/)"), [
    text("*a "),
    { kind: "link", href: "https://example.invalid/", children: [text("b c")] },
  ]);
});

test("code keeps its text as written", () => {
  assert.deepEqual(parseInline("`a*b*[c](d)`"), [{ kind: "code", text: "a*b*[c](d)" }]);
  assert.deepEqual(parseInline("`` a`b ``"), [{ kind: "code", text: "a`b" }]);
  assert.deepEqual(parseInline("`never closed"), [text("`never closed")]);
  const fenced = parseArticleMarkdown("````\n```\n<b>**not bold**</b>\n\n- not a list\n```\n````\n\nafter");
  assert.deepEqual(fenced, [{ kind: "code", language: "", text: "```\n<b>**not bold**</b>\n\n- not a list\n```" }, paragraph(text("after"))]);
  // A fence that never closes takes the rest and ends there.
  assert.deepEqual(parseArticleMarkdown("```\nleft open"), [{ kind: "code", language: "", text: "left open" }]);
});

test("a list item holds its own blocks, and a block right after a text line starts there", () => {
  const tree = parseArticleMarkdown("1. First\n\n   > quoted\n\n   ```\n   code\n\n   more\n   ```\n2. Second\n   - inner\n\nAfter");
  assert.deepEqual(tree, [
    {
      kind: "list",
      ordered: true,
      items: [
        [paragraph(text("First")), { kind: "quote", children: [paragraph(text("quoted"))] }, { kind: "code", language: "", text: "code\n\nmore" }],
        [paragraph(text("Second")), { kind: "list", ordered: false, items: [[paragraph(text("inner"))]] }],
      ],
    },
    paragraph(text("After")),
  ]);
});

test("a table pads short rows, keeps escaped backslashes before pipes, and ignores extra cells", () => {
  const [table] = parseArticleMarkdown("| A | B |\n| --- | --- |\n| 1 |\n| 2 | 3 | 4 |\n| a\\\\\\|b | end\\\\|");
  assert.deepEqual(table.rows, [
    [[text("1")], []],
    [[text("2")], [text("3")]],
    [[text("a\\|b")], [text("end\\")]],
  ]);
  // Without its divider line, a row of bars is a paragraph.
  assert.equal(parseArticleMarkdown("| A | B |\n| 1 | 2 |")[0].kind, "paragraph");
});

test("nesting past the limits is kept as text, not followed", () => {
  const depth = 5000;
  const quoted = parseArticleMarkdown(`${"> ".repeat(depth)}deep`);
  let levels = 0;
  let node = quoted[0];
  while (node.kind === "quote") {
    levels += 1;
    node = node.children[0];
  }
  assert.equal(levels, MAX_BLOCK_DEPTH + 1);
  assert.equal(node.kind, "paragraph");
  assert.ok(node.children[0].text.endsWith("deep"));

  const listed = parseArticleMarkdown(Array.from({ length: 200 }, (_, level) => `${"  ".repeat(level)}- item ${level}`).join("\n"));
  assert.ok(nodes(listed).filter((entry) => entry.kind === "list").length <= MAX_BLOCK_DEPTH + 1);

  const linked = parseInline(`${"[".repeat(depth)}x${"](https://example.invalid/)".repeat(depth)}`);
  let links = 0;
  let inner = linked[0];
  while (inner?.kind === "link") {
    links += 1;
    inner = inner.children[0];
  }
  assert.equal(links, MAX_INLINE_DEPTH + 1);
  assert.equal(inner.kind, "text");
});

test("older http WeChat article image hosts are upgraded to https while other hosts stay unchanged", () => {
  const tree = parseArticleMarkdown(
    "![](http://mmbiz.qpic.cn/mmbiz_png/abc/0?wx_fmt=png)\n\n![](http://mmbiz.qlogo.cn/mmbiz_jpg/def/0)\n\n![](http://example.invalid/pic.png)",
  );
  assert.deepEqual(
    nodes(tree)
      .filter((entry) => entry.kind === "image")
      .map((entry) => entry.src),
    ["https://mmbiz.qpic.cn/mmbiz_png/abc/0?wx_fmt=png", "https://mmbiz.qlogo.cn/mmbiz_jpg/def/0", "http://example.invalid/pic.png"],
  );
});

test("long hostile input is read in one pass", () => {
  const size = 200_000;
  for (const input of [
    "[".repeat(size),
    "](".repeat(size),
    "*".repeat(size),
    "`a``b".repeat(size / 5),
    "![".repeat(size),
    "\\".repeat(size),
    "| a |\n".repeat(size / 6),
    "- ".repeat(size),
  ]) {
    const tree = parseArticleMarkdown(input);
    assert.ok(Array.isArray(tree));
    assert.ok(!nodes(tree).some((node) => node.kind === "link" || node.kind === "image"));
  }
});
