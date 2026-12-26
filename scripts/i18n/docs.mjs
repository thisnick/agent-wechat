// Docs translations: which pages are missing or out of date, and whether a translated
// page keeps the English page's structure (code, components, links and anchors).
//
// English pages live in docs/src/content/docs/; a translation of `setup/install.mdx`
// lives at `<locale>/setup/install.mdx`. Its frontmatter `sourceHash` records which
// version of the English page it was translated from; when the English page changes,
// the translation is stale. Stale pages are reported, never failed.
import { createHash } from "node:crypto";

export const docs = {
  content: "docs/src/content/docs",
};

/** Short content hash used for `sourceHash`. */
export const hash = (text) => createHash("sha256").update(text).digest("hex").slice(0, 12);

/** Splits a page into its frontmatter fields (top-level `key: value` only) and body. */
export function frontmatter(text) {
  const match = text.match(/^---\n([\s\S]*?)\n---\n?/);
  if (!match) return { fields: {}, body: text };
  const fields = {};
  for (const line of match[1].split("\n")) {
    const field = line.match(/^([A-Za-z]\w*):\s*(.*)$/);
    if (field) fields[field[1]] = field[2].replace(/^(['"])(.*)\1$/, "$2");
  }
  return { fields, body: text.slice(match[0].length) };
}

/**
 * Sets `sourceHash` in a page's frontmatter. The value is quoted because YAML reads
 * a hash such as `685429610874` (all digits) or `123e45678901` as a number, which
 * the docs collection schema rejects.
 */
export function stamp(text, sourceHash) {
  const line = `sourceHash: "${sourceHash}"`;
  const match = text.match(/^---\n([\s\S]*?)\n---\n?/);
  if (!match) return `---\n${line}\n---\n${text}`;
  const lines = match[1].split("\n").filter((line) => !line.startsWith("sourceHash:"));
  return `---\n${[...lines, line].join("\n")}\n---\n${text.slice(match[0].length)}`;
}

const fence = /^(```+|~~~+)([^\n]*)\n([\s\S]*?)^\1[ \t]*$/gm;

/** Fenced code blocks as `{ info, code }`. */
export const codeBlocks = (body) => [...body.matchAll(fence)].map((match) => ({ info: match[2].trim(), code: match[3] }));

/**
 * Code with the parts a translator may change set aside: comments (`# …`, `// …`
 * after whitespace or at line start) and the contents of quoted strings. Commands,
 * flags, keys and identifiers must still match English.
 */
export const codeSkeleton = (code) =>
  code
    .split("\n")
    .map((line) =>
      line
        .replace(/"(?:[^"\\]|\\.)*"/g, '""')
        .replace(/'(?:[^'\\]|\\.)*'/g, "''")
        .replace(/(^|\s)(#|\/\/).*$/, "")
        .trimEnd(),
    )
    .join("\n")
    .trimEnd();

/** Mermaid diagrams and blocks with no language (or `text`) hold prose such as labelled trees and key tables. */
const proseBlock = (info) => ["", "text", "txt", "mermaid"].includes(info.split(/\s/)[0]);

/** The body with code blocks and inline code removed, so prose checks ignore code. */
const prose = (body) => body.replace(fence, "").replace(/`[^`\n]*`/g, "``");

/** `import` lines, with relative paths reduced to their target so `../` depth does not matter. */
export const imports = (body) =>
  prose(body)
    .split("\n")
    .filter((line) => /^import\s/.test(line))
    .map((line) => line.replace(/(['"])(?:\.\.\/)+/, "$1…/"))
    .sort();

/** MDX components used, by name. */
export const components = (body) => [...new Set([...prose(body).matchAll(/<([A-Z][A-Za-z0-9]*)[\s/>]/g)].map((match) => match[1]))].sort();

/**
 * Tag names outside code that `components` doesn't compare, such as `br`, `语言` or `API密钥`. An escaped `\<` is text,
 * not a tag.
 */
export const plainTags = (body) =>
  [...new Set([...prose(body).matchAll(/(?<!\\)<\/?([^\s<>/=!\d][^\s<>/]*)/g)].map((match) => match[1]))]
    .filter((name) => !/^[A-Z][A-Za-z0-9]*$/.test(name))
    .sort();

/** Markdown links as `{ text, url }`, outside code blocks. */
export const links = (body) => [...prose(body).matchAll(/\]\(([^)\s]+)(?:\s+"[^"]*")?\)/g)].map((match) => match[1]);

/**
 * Heading slugs as Astro makes them (github-slugger): lower case, punctuation removed,
 * spaces to hyphens, and `-1`, `-2` … appended to repeats.
 */
function slugger() {
  const seen = new Map();
  return {
    slug(text) {
      const base = text
        .toLowerCase()
        .trim()
        .replace(/[^\p{L}\p{M}\p{N}\p{Pc} -]/gu, "")
        .replace(/ /g, "-");
      let slug = base;
      for (let n = seen.get(base) ?? 0; seen.has(slug); n++) (slug = `${base}-${n + 1}`), seen.set(base, n + 1);
      seen.set(slug, 0);
      return slug;
    },
  };
}

/** Link targets on a page: heading IDs (an explicit `\{#id}` or a slug of the text) and `id="…"` attributes. */
export function headingIds(body) {
  const slugs = slugger();
  const ids = [...prose(body).matchAll(/\sid=["']([^"']+)["']/g)].map((match) => match[1]);
  for (const match of prose(body).matchAll(/^(#{2,6})[ \t]+(.*?)[ \t]*$/gm)) {
    const explicit = match[2].match(/\\?\{#([A-Za-z0-9_-]+)\}$/);
    if (explicit) {
      ids.push(explicit[1]);
      slugs.slug(explicit[1]);
    } else {
      ids.push(slugs.slug(match[2].replace(/`/g, "").replace(/\[([^\]]*)\]\([^)]*\)/g, "$1")));
    }
  }
  return ids;
}

/** Resolves a link from `page` (a path like `setup/install.mdx`) to `{ page, anchor }`, or null if external. */
export function resolveLink(url, page) {
  if (/^[a-z]+:/i.test(url) || url.startsWith("//")) return null;
  const [path, anchor = ""] = url.split("#");
  if (!path) return { page, anchor };
  if (/\.(png|svg|jpe?g|gif|webp|mp4|json|txt)$/i.test(path)) return null;
  let target;
  if (path.startsWith("/")) target = path.replace(/^\/agent-wechat/, "");
  else {
    // Starlight pages are folders: `setup/install.mdx` is served at `/setup/install/`.
    const dir = `/${page.replace(/\.mdx?$/, "").replace(/(^|\/)index$/, "")}/`;
    target = new URL(path, `http://x${dir}`).pathname;
  }
  const slug = target.replace(/^\/|\/$/g, "");
  return { page: slug ? `${slug}.mdx` : "index.mdx", anchor };
}

/**
 * Compares the docs. `pages` maps each content path (relative to the content folder)
 * to its text. Returns `{ status, problems }`: status per locale lists missing, stale,
 * unstamped and orphan pages; problems are structural errors in up-to-date translations.
 */
export function compareDocs(pages, locales) {
  // Generated reference pages (frontmatter `generated: true`) stay English.
  const english = Object.keys(pages).filter(
    (path) => !locales.some((locale) => path.startsWith(`${locale}/`)) && frontmatter(pages[path]).fields.generated !== "true",
  );
  const exists = (page, locale) => (locale ? `${locale}/${page}` in pages : page in pages) || page in pages;
  const status = {};
  const problems = [];
  for (const locale of locales) {
    const entry = { missing: [], stale: [], unstamped: [], orphan: [], current: [] };
    status[locale] = entry;
    for (const page of english) {
      const translated = pages[`${locale}/${page}`];
      if (translated === undefined) {
        entry.missing.push(page);
        continue;
      }
      const { fields, body } = frontmatter(translated);
      const source = pages[page];
      if (!fields.sourceHash) entry.unstamped.push(page);
      else if (fields.sourceHash !== hash(source)) {
        entry.stale.push(page);
        continue;
      } else entry.current.push(page);
      const file = `${docs.content}/${locale}/${page}`;
      const en = frontmatter(source).body;
      const report = (message) => problems.push({ file, message });
      if (!fields.title) report("frontmatter has no title");
      const enCode = codeBlocks(en);
      const code = codeBlocks(body);
      if (enCode.length !== code.length) report(`has ${code.length} code blocks; English has ${enCode.length}`);
      else
        enCode.forEach((block, i) => {
          if (block.info !== code[i].info) report(`code block ${i + 1} is \`${code[i].info}\`; English is \`${block.info}\``);
          // Diagrams and plain-text blocks are prose and may be translated; code only in comments and strings.
          else if (!proseBlock(block.info) && codeSkeleton(block.code) !== codeSkeleton(code[i].code))
            report(`code block ${i + 1} differs from English beyond comments and quoted text`);
        });
      if (imports(en).join("\n") !== imports(body).join("\n")) report("imports differ from English");
      const enComponents = components(en);
      const used = components(body);
      const missingComponents = enComponents.filter((name) => !used.includes(name));
      const extraComponents = used.filter((name) => !enComponents.includes(name));
      if (missingComponents.length || extraComponents.length)
        report(
          `components differ from English (${[...missingComponents.map((n) => `missing <${n}>`), ...extraComponents.map((n) => `extra <${n}>`)].join(", ")})`,
        );
      const enTags = plainTags(en);
      for (const tag of plainTags(body).filter((name) => !enTags.includes(name)))
        report(`tag <${tag}> is not in English; write text in angle brackets as \\<${tag}\\>`);
      for (const url of links(body)) {
        const target = resolveLink(url.replace(new RegExp(`^/(agent-wechat/)?${locale}/`), "/"), page);
        if (!target) continue;
        if (!exists(target.page, locale)) {
          report(`link ${url} points to a page that does not exist`);
          continue;
        }
        if (!target.anchor) continue;
        // An out-of-date target translation (one whose recorded sourceHash no longer
        // matches English) will be replaced, and its headings will follow English, so its
        // anchors are checked against English until then; `status` still lists it as out
        // of date. A translation with no sourceHash is checked as it stands.
        const translatedTarget = pages[`${locale}/${target.page}`];
        const recorded = translatedTarget === undefined ? undefined : frontmatter(translatedTarget).fields.sourceHash;
        const targetStale = recorded !== undefined && pages[target.page] !== undefined && recorded !== hash(pages[target.page]);
        const targetText = translatedTarget === undefined || targetStale ? (pages[target.page] ?? translatedTarget) : translatedTarget;
        if (!headingIds(frontmatter(targetText).body).includes(target.anchor)) report(`link ${url}: no heading with ID #${target.anchor}`);
      }
    }
    for (const path of Object.keys(pages).filter((path) => path.startsWith(`${locale}/`))) {
      const page = path.slice(locale.length + 1);
      if (!(page in pages)) {
        entry.orphan.push(page);
        problems.push({ file: `${docs.content}/${path}`, message: "has no English page (remove it)" });
      }
    }
  }
  return { status, problems };
}

/**
 * Checks docs/sidebar.mjs against the English pages. `groups` is the sidebar's
 * `[{ label, translations, items: [slug] }]`, `pages` the content paths and `langs`
 * the translated languages' tags. Items must be slugs so each page shows its own
 * (translated) title; every group needs a label in every language; every English
 * page except the home page appears exactly once.
 */
export function checkSidebar(groups, pages, langs, file = "docs/sidebar.mjs") {
  const problems = [];
  const report = (message) => problems.push({ file, message });
  const english = new Set(Object.keys(pages).map((path) => path.replace(/\.mdx?$/, "")));
  const seen = new Map();
  for (const group of groups) {
    for (const lang of langs) if (!group.translations?.[lang]?.trim()) report(`group "${group.label}" has no ${lang} label`);
    for (const item of group.items) {
      if (item && typeof item === "object" && typeof item.autogenerate === "string") {
        for (const lang of langs) if (!item.translations?.[lang]?.trim()) report(`group "${item.label}" has no ${lang} label`);
        const pagesIn = [...english].filter((slug) => slug.startsWith(`${item.autogenerate}/`));
        if (!pagesIn.length) report(`group "${item.label}" lists ${item.autogenerate}/, which has no pages`);
        for (const slug of pagesIn) seen.set(slug, (seen.get(slug) ?? 0) + 1);
        continue;
      }
      if (typeof item !== "string") {
        report(`group "${group.label}" has an item that is not a slug; the sidebar shows each page's own title`);
        continue;
      }
      if (!english.has(item)) report(`${item} is not an English page`);
      seen.set(item, (seen.get(item) ?? 0) + 1);
    }
  }
  for (const [slug, count] of seen) if (count > 1) report(`${slug} is listed ${count} times`);
  for (const slug of english) if (slug !== "index" && !seen.has(slug)) report(`${slug} is not in the sidebar`);
  return problems;
}

/** Links in English pages that point to a page or heading that does not exist. */
export function checkEnglishLinks(pages, locales) {
  const english = Object.keys(pages).filter((path) => !locales.some((locale) => path.startsWith(`${locale}/`)));
  const problems = [];
  for (const page of english) {
    for (const url of links(frontmatter(pages[page]).body)) {
      const target = resolveLink(url, page);
      if (!target) continue;
      const file = `${docs.content}/${page}`;
      if (!(target.page in pages)) {
        problems.push({ file, message: `link ${url} points to a page that does not exist` });
        continue;
      }
      if (target.anchor && !headingIds(frontmatter(pages[target.page]).body).includes(target.anchor))
        problems.push({ file, message: `link ${url}: no heading with ID #${target.anchor}` });
    }
  }
  return problems;
}
