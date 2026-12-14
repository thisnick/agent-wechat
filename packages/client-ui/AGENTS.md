# Agent guide for client-ui

These instructions apply to `packages/client-ui/`. Follow the repository's root `AGENTS.md` as well.

## Design system & component library

All design principles, styling conventions, primitive boundaries, theme tokens, icon/CSS/accessibility invariants, and guardrail test expectations live in [`DESIGN.md`](./DESIGN.md). Read it before adding or modifying any UI component, icon, animation, dialog, or stylesheet.

- Inspect `src/primitives/` and `src/ui.tsx` directly before adding new shared controls or CSS; the code is the live catalog.
- Changes that follow the established design principles (such as adding a primitive, migrating call sites, tuning a token value, or adding a guardrail test) do **not** require editing `DESIGN.md` or this file — update them only when a design principle, organizing rule, or invariant changes.

## Localization & routes

- Add or update user-visible English strings only in `locales/en.json` and show them via `t()`. Run `pnpm i18n check`.
- Keep UI routes listed in `interfaces/ui/routes.txt` up to date by running `pnpm interfaces`.

## Commands & verification

Run from the repository root (see [`README.md`](./README.md) for simulator controls, scenes, and journey videos):

- Unit & guardrail tests: `pnpm --filter @agent-wechat/client-ui test`
- Typecheck & production bundle: `pnpm --filter @agent-wechat/client-ui build`
- Pre-seeded interactive preview: `pnpm client:dev --seed`
- Targeted visual scenes (with layout invariants): `pnpm --filter @agent-wechat/client-ui scenes --grep "<pattern>"`
- Repo checks before pushing: `pnpm format`, `pnpm lint`, `pnpm code-size`, `pnpm i18n check`, `pnpm interfaces --check`
