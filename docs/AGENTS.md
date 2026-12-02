# Writing the docs site

Read this before you add or change anything under `docs/src/content/docs/`. Most doc changes should add a row, a step or a tab to a page that already exists. A new page is rare.

## Sections

The sidebar is defined in `docs/sidebar.mjs`, and every page belongs to exactly one section. Each section answers one question. Use the "Not here" column to keep sections from overlapping.

| Section (folder) | Answers | Belongs here | Not here |
| --- | --- | --- | --- |
| Get started (`start/`) | "I know nothing about this. How do I get it running?" | One path per way of running it, in order: desktop app, CLI on one machine, OpenClaw, daemon on a server, reaching it from other machines | Every option and flag; troubleshooting; anything after the first message works |
| Use it (`use/`) | "How do I do X?" | Pages by **scenario** (reading chats, sending, media, contacts, groups, calls, settings, maintenance, troubleshooting). Show the app, CLI and API ways side by side with `<Tabs syncKey="client">` | A page per interface or per small feature; internal states, error plumbing, protocol detail |
| OpenClaw agents (`openclaw/`) | "How do I set up and shape my agent?" | Which chats the agent answers, what it can do, voice notes and media, stickers, calls, memory | Installing OpenClaw or the plugin (Get started); tool parameter lists (Reference) |
| Build on the API (`api/`) | "How do I write my own client?" | An overview (tokens, resources, events, idempotency), then a few scenarios: receive events, send reliably, calls over WebSocket, using the Rust crates | Every route and field (Reference) |
| How it works (`how-it-works/`) | "Why does it work this way?" | Architecture, data flow, storage layout, design reasons | Steps to follow; flag or route lists |
| Reference (`reference/`) | "What exactly does this flag, route or key do?" | One page per interface: CLI, HTTP API, configuration, OpenClaw tools, Rust crates. Sorted by interface only, never by scenario | Tutorials and scenarios |
| Contribute (`contribute/`) | "How do I build or translate it?" | Building from source, translating, the translation bot | User-facing behavior |

## Where a topic goes

Find the page that owns the topic and add to it.

| Topic | Page |
| --- | --- |
| Which way to run it, platforms, what works | `start/requirements` |
| Desktop app and its local hub | `start/desktop` |
| Install `wx`, first login, profiles at setup | `start/install`, `start/connect` |
| OpenClaw install, managed or external daemon | `start/openclaw`, `start/openclaw-modes` |
| Running the daemon on a server: Docker Compose, `wx daemon`, systemd | `start/run` |
| Network listener, TLS, Tailscale, connecting remote clients | `start/remote` |
| Listing, reading, searching, pinning, muting, following, marking read | `use/read` |
| Text, quoted replies, mentions, shared links, recall, other message kinds (contact cards, locations…) | `use/send` |
| Files, images, video, voice notes; limits and downloads | `use/media` |
| Image and video send quality | `use/quality` |
| Stickers for a person | `use/stickers` |
| Contacts, friend requests, privacy | `use/contacts` |
| Groups, members, mentions | `use/groups` |
| Voice and video calls from the CLI or app | `use/calls` |
| Language, notifications, automatic downloads | `use/settings` |
| Backups, upgrades, sign out or remove a profile, tokens, data location | `use/maintain` |
| Upgrading from the old container | `use/migrate` |
| Something doesn't work | `use/troubleshooting` |
| What the agent can do | `openclaw/tools` |
| Which chats the agent answers, read receipts | `openclaw/access`, `openclaw/read-receipts` |
| Attachments, transcription and voice notes for the agent | `openclaw/media` |
| Agent stickers, calls, call memory | `openclaw/stickers`, `openclaw/calling`, `openclaw/call-memory` |
| First request, resources, events, idempotency for API clients | `api/overview` |
| Tokens and scopes | `api/tokens` |
| Stickers, call control and call media over the API | `api/stickers`, `api/calls`, `api/call-media` |
| Using the Rust crates for a task | `api/rust` |
| Hand-written configuration (daemon, CLI, installer, common OpenClaw settings) | `reference/configuration` |
| Every command, route, socket message, OpenClaw tool and setting, crate | Generated `reference/` pages: change the code's help text or doc comment, or add a note in `docs/reference-notes/` |

A new page needs a new **scenario**, not a new feature: sending a contact card is a row in the sending page, not its own page. Ask the owner before you add a page or a sidebar group. When you do add one, list it in `docs/sidebar.mjs` and in the table above.

## How much detail

- **Use it and OpenClaw pages:** what to do and what the reader will see. One short example per interface. Edge cases go in a "Good to know" aside at the end, a few bullets at most.
- **Don't hand-write lists of flags, routes, payload fields or config keys.** They come from the code. `docs/scripts/generate-reference.mjs` builds the reference pages from `interfaces/` before every docs build; they aren't committed or translated. To improve them, write the help text, doc comment or description in the code. To add an example or context above a generated page, add `docs/reference-notes/<page>.md` (for example `cli/messages.md` or `http/contacts.md`).
- **How it works:** only mechanism that explains what a user sees or has to do. Leave out implementation history, PR and issue numbers, internal type names, test evidence and CI details. Those belong in `RELEASING.md`, `deploy/native/README.md` or the code.
- Don't describe stubs, unverified or planned behavior as working.

## Style

- Start each page with the task or the answer. Use numbered steps and show the command's output.
- Write plain sentences for a reader who hasn't seen the code. Avoid "explicit", "bounded", "durable", "custody", "projection" and similar internal terms unless the page defines them.
- Prefer a table, a diagram (a `mermaid` code block, rendered at build time) or an example to a paragraph.
- Keep task pages to roughly 600 words. If a page grows past that, split it by scenario, not by interface.
- Page titles are short task phrases ("Manage groups", "Send and download attachments"). The sidebar shows each page's `title`, so choose one that also works as a sidebar label. Keep product terms such as CLI, HTTP API, OpenClaw and Rust in English.

## Mechanics

- Write only the English pages. Translations under `docs/src/content/docs/<locale>/` and their `sourceHash` are maintained by translators and the translation bot (`contribute/translate`). One exception: when you move a page, move its translations with `git mv`, update their links the same way, and re-stamp the ones that were current before (`pnpm i18n stamp zh-CN <page>`).
- Moving or renaming a page needs an entry in `moved` in `docs/astro.config.mjs`, so old links keep working.
- Link to other pages with absolute slugs, such as `/use/media/#download-files`.
- Run `pnpm i18n check`. It fails when an English link points to a missing page or heading, when a page is missing from `docs/sidebar.mjs` or listed twice, when an item has its own label, or when a sidebar group lacks a translated label.
- Documentation-only changes don't need a changeset.
