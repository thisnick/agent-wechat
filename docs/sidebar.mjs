/**
 * Docs sidebar. Read by astro.config.mjs and checked by `pnpm i18n check`.
 *
 * - Items are slugs only. The sidebar shows each page's own `title`, so a translated
 *   page shows its translated title; never add a `label` to an item. The one
 *   exception is a nested group listing a folder of generated reference pages:
 *   `{ label, translations, autogenerate: 'reference/cli' }`.
 * - Every group needs a translation for every locale in locales.mjs.
 * - Every English page except the home page appears exactly once.
 *
 * What belongs in each section is described in docs/AGENTS.md.
 */
export const sidebar = [
  {
    label: 'Get started',
    translations: { 'zh-CN': '开始使用' },
    items: [
      'start/requirements',
      'start/desktop',
      'start/install',
      'start/connect',
      'start/openclaw',
      'start/openclaw-modes',
      'start/run',
      'start/remote',
    ],
  },
  {
    label: 'Use it',
    translations: { 'zh-CN': '使用指南' },
    items: [
      'use/read',
      'use/send',
      'use/media',
      'use/quality',
      'use/stickers',
      'use/contacts',
      'use/groups',
      'use/calls',
      'use/settings',
      'use/maintain',
      'use/migrate',
      'use/troubleshooting',
    ],
  },
  {
    label: 'OpenClaw agents',
    translations: { 'zh-CN': 'OpenClaw 智能体' },
    items: [
      'openclaw/tools',
      'openclaw/access',
      'openclaw/read-receipts',
      'openclaw/media',
      'openclaw/stickers',
      'openclaw/calling',
      'openclaw/call-memory',
    ],
  },
  {
    label: 'Build on the API',
    translations: { 'zh-CN': '基于 API 开发' },
    items: [
      'api/overview',
      'api/tokens',
      'api/stickers',
      'api/calls',
      'api/call-media',
      'api/rust',
    ],
  },
  {
    label: 'How it works',
    translations: { 'zh-CN': '工作原理' },
    items: [
      'how-it-works/architecture',
      'how-it-works/rust-crates',
      'how-it-works/wechat',
      'how-it-works/sends',
      'how-it-works/message-types',
      'how-it-works/storage',
    ],
  },
  {
    label: 'Reference',
    translations: { 'zh-CN': '参考文档' },
    items: [
      'reference/cli',
      { label: 'CLI commands', translations: { 'zh-CN': 'CLI 命令' }, autogenerate: 'reference/cli' },
      'reference/http',
      { label: 'HTTP API resources', translations: { 'zh-CN': 'HTTP API 资源' }, autogenerate: 'reference/http' },
      'reference/calls-websocket',
      'reference/configuration',
      'reference/openclaw-config',
      'reference/openclaw-tools',
      'reference/rust-crates',
    ],
  },
  {
    label: 'Contribute',
    translations: { 'zh-CN': '参与贡献' },
    items: [
      'contribute/build',
      'contribute/translate',
      'contribute/translations',
    ],
  },
];

/** The sidebar in Starlight's format. */
export const starlightSidebar = sidebar.map(({ label, translations, items }) => ({
  label,
  translations,
  items: items.map((item) =>
    typeof item === 'string'
      ? { slug: item }
      : { label: item.label, translations: item.translations, collapsed: true, autogenerate: { directory: item.autogenerate } },
  ),
}));
