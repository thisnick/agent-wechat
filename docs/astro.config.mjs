import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';
import { remarkBasePath } from './plugins/remark-base-path.mjs';
import { remarkHeadingIds } from './plugins/remark-heading-ids.mjs';
import { locales, translatedLocales } from './locales.mjs';
import { starlightSidebar } from './sidebar.mjs';
import { remarkMermaid } from './plugins/remark-mermaid.mjs';
import { ogImage } from './plugins/og-image-integration.mjs';

const base = '/agent-wechat';
const site = 'https://thisnick.github.io';

// Pages from the previous layout, kept working for existing links.
const moved = {
  'use/mentions': 'use/groups#mention-group-members',
  'use/video': 'use/quality',
  'use/contact-privacy': 'use/contacts#privacy',
  'getting-started/overview': '',
  'getting-started/quickstart': 'start/install',
  'getting-started/native-client': 'start/requirements',
  'getting-started/migration': 'use/migrate',
  'getting-started/cli/installation': 'start/install',
  'getting-started/cli/commands': 'reference/cli',
  'getting-started/building-from-source': 'contribute/build',
  'hosting/requirements': 'start/requirements',
  'hosting/self-hosting': 'start/run',
  'hosting/docker-compose': 'start/run',
  'hosting/distribution': 'start/install',
  'integrations/openclaw/setup': 'start/openclaw',
  'integrations/openclaw/configuration': 'openclaw/access',
  'operations/tokens': 'api/tokens',
  'operations/data': 'how-it-works/storage',
  'operations/restarting': 'how-it-works/sends',
  'reference/api': 'api/overview',
  'use/quoted-replies': 'use/send#quote-a-message',
  'use/downloads': 'use/settings',
  'reference/environment-vars': 'reference/configuration',
  'reference/rust-protocol': 'api/rust#send-one-text-message',
  'reference/rust-profile': 'api/rust#profile-writes',
  'reference/calls-architecture': 'how-it-works/rust-crates',
  'reference/conference-calls': 'use/calls#conference-calls',
  'openclaw/call-conversation': 'openclaw/calling#models-and-behavior',
  // 2026-12 reorganization into Get started, Use it, OpenClaw agents, Build on the API, Reference and Contribute.
  'setup/requirements': 'start/requirements',
  'setup/desktop': 'start/desktop',
  'setup/install': 'start/install',
  'setup/connect': 'start/connect',
  'setup/run': 'start/run',
  'openclaw/setup': 'start/openclaw',
  'openclaw/modes': 'start/openclaw-modes',
  'setup/migrate': 'use/migrate',
  'reference/calls': 'use/calls',
  'reference/troubleshooting': 'use/troubleshooting',
  'use/api': 'api/overview',
  'reference/tokens': 'api/tokens',
  'reference/calls-api': 'api/calls',
  'reference/calls-media': 'api/call-media',
  'reference/stickers': 'api/stickers',
  'reference/rust-libraries': 'api/rust',
  'reference/build': 'contribute/build',
  'reference/translate': 'contribute/translate',
  'how-it-works/translations': 'contribute/translations',
  'use/cli': 'use/read',
};

export default defineConfig({
  site,
  base,
  redirects: Object.fromEntries(
    Object.entries(moved).flatMap(([from, to]) => {
      const [path, fragment] = to.split('#');
      const target = (prefix) => `${base}${prefix}/${path}${path ? '/' : ''}${fragment ? `#${fragment}` : ''}`;
      return ['', ...translatedLocales.map((locale) => `/${locale}`)].map((prefix) => [`${prefix}/${from}`, target(prefix)]);
    }),
  ),
  markdown: {
    remarkPlugins: [remarkBasePath(base, translatedLocales), remarkHeadingIds(), remarkMermaid()],
  },
  integrations: [
    ogImage(),
    starlight({
      title: 'agent-wechat',
      description: 'Run WeChat on a server and connect it to AI agents.',
      defaultLocale: 'root',
      locales,
      customCss: ['./src/styles/custom.css'],
      components: {
        Head: './src/components/Head.astro',
        MarkdownContent: './src/components/MarkdownContent.astro',
      },
      social: {
        github: 'https://github.com/thisnick/agent-wechat',
      },
      sidebar: starlightSidebar,
    }),
  ],
});
