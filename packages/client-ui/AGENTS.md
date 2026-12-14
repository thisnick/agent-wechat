# Agent guide for client-ui

These instructions apply to `packages/client-ui/`. Follow the repository's root `AGENTS.md` as well.

## Design system & component library

Read [`DESIGN.md`](./DESIGN.md) before adding or modifying any UI component, icon, animation, dialog, or stylesheet.

- **Reuse existing primitives first:** Check `src/primitives/` (`IconButton`, `CloseButton`, `Spinner`, `ProgressRing`, `ModalHeader`) and `src/ui.tsx` (`Icon`, `Notice`, `Avatar`, `Logo`) before building new controls or CSS.
- **Keep domain logic out of `src/primitives/`:** Put reusable, domain-agnostic controls in `src/primitives/` (with a colocated `.css` file and a guardrail test in `test/`); keep WeChat/session-coupled or single-use bespoke components in feature directories.
- **Preserve the CSS, icon & a11y invariants in `DESIGN.md`:** Respect `main.tsx` stylesheet import order, `padding: 0` + `flex-shrink: 0` on icon buttons, `:hover:not(:disabled)` + `.dark` hover rules, `lucide-react` icons (no new raw SVG path tables), single `@keyframes ui-spinner-rotate`, `prefers-reduced-motion`, and `pointer: coarse` touch targets.
- **No unapproved external UI libraries:** Keep plain semantic CSS + custom properties alongside the existing targeted packages documented in `DESIGN.md`.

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
