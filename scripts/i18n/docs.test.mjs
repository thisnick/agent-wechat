import test from "node:test";
import assert from "node:assert/strict";
import { codeSkeleton, compareDocs, frontmatter, hash, headingIds, resolveLink, stamp } from "./docs.mjs";

const en = `---
title: Install
---

import { Aside } from '@astrojs/starlight/components';
import shot from '../../assets/shot.svg';

Read [the API](/use/api/#routes) and [run it](../run/).

## Install it

\`\`\`bash
wx serve   # start the daemon
wx send --text "Hello"
\`\`\`

<Aside>Note</Aside>
`;
const api = "---\ntitle: API\n---\n\n## Routes\n";
const run = '---\ntitle: Run\n---\n\n<TabItem label="Docker" id="docker-compose">x</TabItem>\n';
const good = `---
title: 安装
sourceHash: ${hash(en)}
---

import { Aside } from '@astrojs/starlight/components';
import shot from '../../../assets/shot.svg';

阅读 [API](/use/api/#routes)，然后[运行](../run/#docker-compose)。

## 安装 \\{#install-it}

\`\`\`bash
wx serve   # 启动守护进程
wx send --text "你好"
\`\`\`

<Aside>注意</Aside>
`;
const pages = { "setup/install.mdx": en, "use/api.mdx": api, "setup/run.mdx": run };

test("a faithful translation passes; comments, quoted text and import depth may differ", () => {
  const { status, problems } = compareDocs({ ...pages, "zh-cn/setup/install.mdx": good }, ["zh-cn"]);
  assert.deepEqual(problems, []);
  assert.deepEqual(status["zh-cn"].current, ["setup/install.mdx"]);
  assert.deepEqual(status["zh-cn"].missing, ["use/api.mdx", "setup/run.mdx"]);
});

test("changed commands, components, links and anchors fail", () => {
  const bad = good
    .replace("wx serve", "wx start")
    .replace("<Aside>注意</Aside>", "注意")
    .replace("/use/api/#routes", "/use/api/#路由")
    .replace("../run/#docker-compose", "/use/nothing/");
  const { problems } = compareDocs({ ...pages, "zh-cn/setup/install.mdx": bad }, ["zh-cn"]);
  assert.deepEqual(
    problems.map((problem) => problem.message),
    [
      "code block 1 differs from English beyond comments and quoted text",
      "components differ from English (missing <Aside>)",
      "link /use/api/#路由: no heading with ID #路由",
      "link /use/nothing/ points to a page that does not exist",
    ],
  );
});

test("text in angle brackets must stay escaped in a translation", () => {
  const source = en.replace("Read [the API]", "Open **Translate to \\<language\\>**<br/>. Read [the API]");
  const translate = (label) => good.replace(hash(en), hash(source)).replace("阅读 [API]", `打开**翻译为 ${label}**<br/>。运行 \`wx <命令>\`。阅读 [API]`);
  const check = (label) => compareDocs({ ...pages, "setup/install.mdx": source, "zh-cn/setup/install.mdx": translate(label) }, ["zh-cn"]).problems;
  assert.deepEqual(check("\\<语言\\>"), []);
  assert.deepEqual(
    check("<语言>").map((problem) => problem.message),
    ["tag <语言> is not in English; write text in angle brackets as \\<语言\\>"],
  );
  assert.deepEqual(
    check("<API密钥>").map((problem) => problem.message),
    ["tag <API密钥> is not in English; write text in angle brackets as \\<API密钥\\>"],
  );
});

test("a stale translation is reported, not checked; an orphan page fails", () => {
  const stale = good.replace(`sourceHash: ${hash(en)}`, "sourceHash: 000000000000").replace("wx serve", "wx start");
  const { status, problems } = compareDocs({ ...pages, "zh-cn/setup/install.mdx": stale, "zh-cn/gone.mdx": "---\ntitle: x\n---\n" }, ["zh-cn"]);
  assert.deepEqual(status["zh-cn"].stale, ["setup/install.mdx"]);
  assert.deepEqual(status["zh-cn"].orphan, ["gone.mdx"]);
  assert.deepEqual(
    problems.map((problem) => problem.message),
    ["has no English page (remove it)"],
  );
});

test("an unstamped translation is checked and reported as unrecorded", () => {
  const unstamped = good.replace(/sourceHash: .*\n/, "");
  const { status, problems } = compareDocs({ ...pages, "zh-cn/setup/install.mdx": unstamped }, ["zh-cn"]);
  assert.deepEqual(status["zh-cn"].unstamped, ["setup/install.mdx"]);
  assert.deepEqual(problems, []);
});

test("stamped hashes stay strings in YAML, even when they are all digits", () => {
  // Unquoted, YAML reads 685429610874 as a number and the docs schema rejects the page.
  for (const text of ['---\ntitle: A\nsourceHash: "old"\n---\nbody', "body"]) {
    const stamped = stamp(text, "685429610874");
    assert.match(stamped, /^sourceHash: "685429610874"$/m);
    assert.equal(stamped.match(/^sourceHash:/gm).length, 1);
    assert.equal(frontmatter(stamped).fields.sourceHash, "685429610874");
  }
});

test("helpers", () => {
  assert.deepEqual(frontmatter('---\ntitle: "A"\nsourceHash: abc\n---\nbody').fields, { title: "A", sourceHash: "abc" });
  assert.equal(frontmatter(stamp("---\ntitle: A\nsourceHash: old\n---\nbody", "new")).fields.sourceHash, "new");
  assert.deepEqual(headingIds('## Hello World\n## Hello World\n## 联系人 \\{#contacts}\n<a id="x"></a>'), ["x", "hello-world", "hello-world-1", "contacts"]);
  assert.equal(codeSkeleton("wx send --text \"Hi\" # note\n// comment\nrun('a')"), "wx send --text \"\"\n\nrun('')");
  assert.deepEqual(resolveLink("../run/#tabs", "setup/install.mdx"), { page: "setup/run.mdx", anchor: "tabs" });
  assert.deepEqual(resolveLink("/agent-wechat/", "setup/install.mdx"), { page: "index.mdx", anchor: "" });
  assert.equal(resolveLink("https://example.com", "index.mdx"), null);
});

test("the sidebar lists every page once by slug, with group labels in every language", async () => {
  const { checkSidebar } = await import("./docs.mjs");
  const ok = [{ label: "Set up", translations: { "zh-CN": "安装" }, items: ["setup/install", "setup/run", "use/api"] }];
  assert.deepEqual(checkSidebar(ok, pages, ["zh-CN"]), []);
  const bad = [{ label: "Set up", translations: {}, items: ["setup/install", { slug: "setup/run", label: "Run" }, "setup/install", "gone"] }];
  const messages = checkSidebar(bad, pages, ["zh-CN"]).map((problem) => problem.message);
  assert.deepEqual(
    messages.sort(),
    [
      "gone is not an English page",
      'group "Set up" has an item that is not a slug; the sidebar shows each page\'s own title',
      'group "Set up" has no zh-CN label',
      "setup/install is listed 2 times",
      "setup/run is not in the sidebar",
      "use/api is not in the sidebar",
    ].sort(),
  );
});

test("English links must point to existing pages and headings", async () => {
  const { checkEnglishLinks } = await import("./docs.mjs");
  assert.deepEqual(checkEnglishLinks(pages, ["zh-cn"]), []);
  const broken = { ...pages, "setup/install.mdx": en.replace("/use/api/#routes", "/use/gone/").replace("../run/", "../run/#nope") };
  assert.deepEqual(
    checkEnglishLinks(broken, ["zh-cn"]).map((problem) => problem.message),
    ["link /use/gone/ points to a page that does not exist", "link ../run/#nope: no heading with ID #nope"],
  );
});

test("an anchor into an out-of-date translation is checked against English", () => {
  const api2 = "---\ntitle: API\n---\n\n## Receive messages\n";
  const oldZhApi = `---\ntitle: API\nsourceHash: ${hash(api)}\n---\n\n## 路由 \\{#routes}\n`;
  const en2 = "---\ntitle: Install\n---\n\nSee [receiving](/use/api/#receive-messages).\n";
  const zh2 = `---\ntitle: 安装\nsourceHash: ${hash(en2)}\n---\n\n参见[接收](/use/api/#receive-messages)。\n`;
  const { problems } = compareDocs({ "setup/install.mdx": en2, "use/api.mdx": api2, "zh-cn/setup/install.mdx": zh2, "zh-cn/use/api.mdx": oldZhApi }, ["zh-cn"]);
  assert.deepEqual(problems, []);
});

test("an anchor into an unstamped translation is checked against that translation", () => {
  const zhApi = "---\ntitle: API\n---\n\n## 路由\n";
  const en2 = "---\ntitle: Install\n---\n\nSee [routes](/use/api/#routes).\n";
  const zh2 = `---\ntitle: 安装\nsourceHash: ${hash(en2)}\n---\n\n参见[路由](/use/api/#路由)。\n`;
  const { problems } = compareDocs({ ...pages, "setup/install.mdx": en2, "zh-cn/setup/install.mdx": zh2, "zh-cn/use/api.mdx": zhApi }, ["zh-cn"]);
  assert.deepEqual(problems, []);
});
