# Client UI Design System & Component Guide

This document defines the design principles, organizing boundaries, conventions, and invariants for `packages/client-ui/`. Read it before adding or modifying UI components, icons, animations, dialogs, or stylesheets.

The goal is consistent visual craft and geometry across desktop and narrow/touch viewports without framework bloat: plain semantic CSS with custom properties, a small shared primitive library under `src/primitives/`, and fast static tests that keep drift out.

> **Live catalog rule:** This guide intentionally does **not** maintain a hand-written inventory of every primitive, prop signature, token hex value, or test file. Inspect `src/primitives/`, `src/ui.tsx`, `src/style.css`, `src/onboarding.css`, and `test/` directly for what exists today. Adding a primitive, migrating call sites, tuning a token value, or adding a guardrail test that follows these principles does **not** require updating `DESIGN.md` or `AGENTS.md` — edit them only when changing a design principle, organizing rule, or architectural invariant.

---

## 1. Styling Approach & Libraries

- **Plain semantic CSS + custom properties:** Do not introduce Tailwind, CSS-in-JS, or a general-purpose component framework. Style components with colocated `.css` files using the shared theme tokens below.
- **Reuse existing targeted dependencies:** Check `packages/client-ui/package.json` before reimplementing complex UI behaviors. Standard UI icons use `lucide-react`, and specialized interaction needs (such as chat scroll anchoring, command palette, and media zoom/pan) reuse the focused libraries already installed there.
- **No unapproved external UI kits:** Propose any new UI dependency separately before adding it.

---

## 2. Where to Look First (Component Library)

Before writing bespoke JSX or CSS for a generic control, loader, icon, overlay, scroller, notice, or dialog header, inspect the live code in two places:

- **`src/primitives/` — Shared UI primitives:** List `src/primitives/*.tsx` to see what primitives already exist. Each primitive follows the convention `src/primitives/<kebab-name>.tsx` with a colocated `src/primitives/<kebab-name>.css` imported directly by the `.tsx` module, so callers do not have to remember separate stylesheet imports. The module's exported TypeScript prop types and JSDoc comments are the authoritative API reference. Prefer the `.ui-<name>` class prefix for new primitives (keeping existing shared class names when wrapping established selectors).
- **`src/ui.tsx` — Shared base elements:** Holds thin app-wide base elements such as the typed `<Icon>` / `IconName` registry (`LUCIDE_ICONS`), inline notices/alerts, avatar with fallback, and the brand mark. When `src/ui.tsx` re-exports a primitive or provides a narrow convenience wrapper, prefer importing directly from `src/primitives/` whenever you need its full prop surface (`size`, `variant`, `ref`, etc.).

---

## 3. What Belongs in `src/primitives/` vs. Feature Folders

Use this boundary to keep `src/primitives/` cohesive and prevent feature code from accumulating duplicated chrome:

### Belongs in `src/primitives/`

A component belongs in `src/primitives/` when **all** of these hold:

1. **Domain-agnostic:** Takes plain UI props (plus `t(...)` for generic chrome labels where needed) and has **zero imports** from `connection.ts`, `session.ts`, `@agent-wechat/shared` domain payloads, or feature state hooks.
2. **Reused across 2+ features** (or is recurring chrome any feature may need — buttons, toggles, loaders, progress indicators, media badges, horizontal overflow scrollers, tags/chips, empty states, dialog chrome).
3. **Self-contained styling & accessibility:** Ships with a colocated `<name>.css`, exposes clear semantic/ARIA behavior and `ref` forwarding when callers need focus or DOM access on interactive elements, and handles `.dark`, `:disabled`, `:focus-visible`, `@media (prefers-reduced-motion: reduce)`, and `@media (pointer: coarse)` internally.

### Stays in feature folders (outside `src/primitives/`)

Keep components out of `src/primitives/` when they are:

- Coupled to connections, accounts, WeChat message/contact/group payloads, or hub operations.
- Single-use bespoke product visuals with intentional custom art or layout (for example, red-packet envelope art, call theater layout, or drag-reorder grids). These should still compose `src/primitives/` internally rather than duplicating generic chrome.

### Promotion Rule

- **First use:** Keep local to the feature while still following the CSS, icon, and accessibility invariants below.
- **Second use (or third variant):** Extract or generalize into `src/primitives/<name>.tsx` + `<name>.css` and migrate existing call sites rather than copying CSS rules.

---

## 4. Theme Tokens, Typography & Dark Mode

Base tokens live in `src/style.css` and are themed in `src/onboarding.css` (`:root`, palette overrides via `:root[data-palette="..."]`, and `.dark`). Read those stylesheets for concrete values — use semantic custom properties instead of hard-coding hex values for standard surfaces, borders, and text:

| Token | Semantic Role |
| --- | --- |
| `--surface` | Cards, panels, modals, inputs |
| `--canvas` | Subtle nested fills, hover wells |
| `--app-background` | Outer workspace canvas |
| `--onboarding-bg` | Onboarding / login surfaces |
| `--rail` | Left navigation rail |
| `--ink` | Primary text and strong icons |
| `--muted` | Secondary text, timestamps, subtle icons |
| `--line` | Hairline borders and dividers |
| `--accent` / `--accent-hover` | Primary interactive accent |
| `--accent-soft` / `--accent-ink` | Soft tinted badges / active pills |
| `--bubble` / `--outgoing-ink` | Outgoing chat bubble fill & text |
| `--font` | UI sans font stack |

- Keep neutral surfaces calm; reserve `--accent` for primary actions, active states, unread indicators, and progress indicators.
- Check every custom background, border, or text color in both light mode and `.dark` (including hover and disabled contrast against its immediate parent surface).

---

## 5. Icons

- **Use `lucide-react` (never raw hand-authored SVG path tables):** For shared UI chrome and icon buttons, use `<Icon name="..." />` and add new shared keys to `LUCIDE_ICONS` in `src/ui.tsx` (which automatically extends `IconName`). Direct `lucide-react` imports are fine for feature-specific icons or when custom `size`, `fill`, or `strokeWidth` props are needed.
- **Keep bespoke marks intentional and minimal:** Only product-specific marks without a Lucide equivalent stay bespoke SVG.
- **No text-character UI icons:** Never use raw Unicode characters such as `"×"`, `"←"`, or `"→"` for close/navigation controls; use shared icon primitives or `<Icon>` (or a namespaced `<svg class="icon">` in imperative DOM helpers).
- **Stroke & fill semantics:** Standard `svg.icon` elements inherit `fill: none; stroke: currentColor; stroke-width: 1.7` from `src/style.css`. When a feature needs a filled Lucide icon (such as an active like or star state), pass `fill="currentColor"` on the `lucide-react` component without letting `.icon`'s `fill: none` override it (or override `fill` explicitly in CSS).

---

## 6. CSS Cascade, Specificity & Geometry Invariants

Several subtle bugs in `client-ui` come from bundle import order and browser UA defaults. Follow these invariants in every stylesheet:

1. **Respect `main.tsx` CSS import order:** `src/main.tsx` imports feature components **before** `./style.css` and `./onboarding.css`, so global rules in `style.css` and `onboarding.css` appear **after** feature stylesheets in the compiled bundle.
   - When customizing a shared primitive in a feature stylesheet, qualify both resting and hover overrides with the primitive's base class, guarding hover with `:hover:not(:disabled)` (and `.dark ...:hover:not(:disabled)` when dark hover differs).
   - Never rely on stylesheet load order to win a specificity tie against a primitive size or variant modifier — either pick the matching prop or explicitly out-specify the primitive modifier.
2. **Prevent asymmetric or squished icon buttons:**
   - Prefer the shared icon-button primitive (`display: grid; place-items: center; padding: 0; flex-shrink: 0`).
   - Any standalone fixed-width centered button (`width <= 44px`) that cannot use it **must** explicitly set `padding: 0`, otherwise browser UA button padding (`1px 6px`) shifts or squishes the icon inside `border-box`.
   - Keep `flex-shrink: 0` on button SVGs (`style.css` sets `button svg { flex-shrink: 0; }`).
3. **Never let disabled controls flash hover styles or double-dim:**
   - Guard custom hover rules with `:hover:not(:disabled)` and never add unguarded global `:hover` rules on shared button classes.
   - Avoid stacking reduced opacity on both a disabled `<fieldset>` / container and a disabled primitive control inside it.
4. **One spin keyframe for the whole UI:**
   - Use the shared spinner primitive for loading states. Do not add new `360deg`/`1turn` `@keyframes`, bespoke CSS border-ring spinners, or `Loader2` imports from `lucide-react`.
   - Elements that legitimately spin an icon or SVG must import `primitives/spinner.css` and reuse `@keyframes ui-spinner-rotate`.
5. **Avoid counter-rotating animations and odd-pixel centering:**
   - Never counter-rotate a child inside a rotating parent (it wobbles on subpixel frames). Keep rotating elements and stationary center slots as siblings in a `display: inline-grid; place-items: center` container with matching even dimensions.

---

## 7. Accessibility, Motion & Responsive Breakpoints

- **Semantic controls:** Always give non-submit buttons `type="button"`. Icon-only buttons require a localized `aria-label` via `t(...)` (omit redundant tooltips when noisy, such as chip remove badges). Toggle switches expose `role="switch"` with accurate checked state and keyboard toggling; live inline notices expose `role="status"` or `role="alert"`.
- **Dialogs:** Bind `<dialog aria-labelledby={titleId}>` to the shared modal header's title id. Preserve native `showModal()` / `close()`, Escape, backdrop, and focus-restoration behavior when refactoring dialog chrome.
- **Reduced motion:** Disable continuous looping animations and non-essential transitions inside `@media (prefers-reduced-motion: reduce)`.
- **Touch targets & responsive breakpoints:**
  - Follow the layout breakpoints in `style.css` / `client.css` (wide, tablet/split, narrow single-pane, and compact).
  - On `@media (pointer: coarse)` (touch devices), keep primary dismiss/action targets comfortable (e.g., `44×44` primary modal/action controls, and reveal hover-only row actions).
- **Localization:** Put all user-visible English strings in `packages/client-ui/locales/en.json` and read them with `t(...)`. Never edit translated locale files directly; run `pnpm i18n check`.

---

## 8. Guardrail Tests & Visual Verification

Prose guidelines only hold when CI enforces them. Whenever you add or extend a primitive under `src/primitives/`:

1. **Add a unit + static guardrail test** in `packages/client-ui/test/` (following the `*-primitive*.test.mjs` convention alongside `icon-system.test.mjs`):
   - Test rendered DOM semantics (attributes, `aria-*`, `role`, `ref` forwarding, disabled state) using `test/fixtures/react-dom-harness.mjs`.
   - Add a lightweight static check for the CSS/code invariant the primitive exists to protect (for example: no duplicate spin `@keyframes`, no `Loader2`, no fixed-width centered button without `padding: 0`, all `IconName` keys render valid SVGs).
2. **Verify visually against the simulator:**
   - Pre-seeded interactive local preview: `pnpm client:dev --seed` (or `pnpm --filter @agent-wechat/client-ui dev -- --seed`).
   - Targeted Playwright scenes (which also run post-settle layout invariants in `scenes/invariants.mjs`): `pnpm --filter @agent-wechat/client-ui scenes --grep "<pattern>"`.
   - Add or update a scene in `packages/client-ui/scenes/` when introducing a new screen or state. CI compares screenshots against `main` and waits for the owner's `visual-approved` label.
