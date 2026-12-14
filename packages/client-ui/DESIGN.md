# Client UI Design System & Component Guide

This document is the design reference for `packages/client-ui/`. Read it before adding or modifying UI components, icons, animations, dialogs, or stylesheets.

The goal is consistent visual craft and geometry across desktop and narrow/touch viewports without framework bloat: plain semantic CSS with custom properties, a small shared primitive library under `src/primitives/`, and fast static tests that keep drift out.

---

## 1. Styling Approach & Libraries

- **Plain semantic CSS + custom properties:** Do not introduce Tailwind, CSS-in-JS, or a general-purpose component framework. Style components with colocated `.css` files using the shared theme tokens below.
- **Targeted libraries already installed (reuse instead of reimplementing):**
  - `lucide-react` — all standard UI icons (via `<Icon>` in `src/ui.tsx` for shared chrome and `<IconButton>`, or direct `lucide-react` imports for feature-specific icons and custom `size`/`fill`/`strokeWidth`).
  - `@shadcn/react/message-scroller` — chat history scroll anchoring (`src/conversation-scroll.tsx`, `src/conversation-navigation.tsx`).
  - `cmdk` — command palette / omni-search (`src/omni-search.tsx`).
  - `react-zoom-pan-pinch` — image/media lightbox zoom and pan (`src/media-lightbox.tsx`).
- **No unapproved external UI kits:** Propose any new UI dependency separately before adding it.

---

## 2. Where to Look First (Component Library)

Before writing bespoke JSX or CSS for a control, loader, icon, notice, or dialog header, check `src/primitives/` and `src/ui.tsx`.

### `src/primitives/` — Shared UI Primitives

| Component | Module | Purpose & Key Props |
| --- | --- | --- |
| `<IconButton>` | `src/primitives/icon-button.tsx` (also re-exported from `src/ui.tsx`) | Square or circular icon-only `<button type="button">` with zero UA padding and non-shrinking centered SVG geometry. Props: `icon?: IconName`, `children?`, `label` (`aria-label`), `title?: string \| false` (defaults to `label`; `false` omits tooltip), `size?: "2xs" \| "xs" \| "sm" \| "md" \| "lg"` (18 / 20 / 24 / 34 / 40px, default `"md"`), `shape?: "rounded" \| "circle"` (default `"rounded"`), `variant?: "ghost" \| "overlay" \| "surface"` (default `"ghost"`), `ref`. |
| `<CloseButton>` | `src/primitives/icon-button.tsx` (also re-exported from `src/ui.tsx`) | Standardized close / dismiss / remove (`X`) button built on `<IconButton icon="close" />`. Accepts all `IconButtonProps` except `icon` and `children`. |
| `<Spinner>` | `src/primitives/spinner.tsx` | Single loading spinner across the UI. Props: `size?: "xs" \| "sm" \| "md" \| "lg"` (14 / 18 / 24 / 32px, default `"sm"`), `tone?: "current" \| "accent" \| "light"` (default `"current"`), `label?: string` (omitted -> `aria-hidden="true"`; non-empty -> `role="status"` + `aria-label`), `className`, `style`. Owns `@keyframes ui-spinner-rotate`. |
| `<ProgressRing>` | `src/primitives/progress-ring.tsx` (also re-exported from `src/ui.tsx`) | Even `24×24` SVG ring for determinate (`progress?: 0..100`) or indeterminate (`progress === undefined`) transfer progress with an optional stationary `children` center slot (e.g. a cancel `X` icon) that never rotates with the arc, plus optional `className`. Reuses `@keyframes ui-spinner-rotate`. |
| `<ModalHeader>` | `src/primitives/modal-header.tsx` | Standardized modal/dialog header bar with a centered `32×32` close button (`44×44` on coarse pointers) rendered when `onClose` is provided. Props: `title`, `titleId` (for `<dialog aria-labelledby>`), `headingLevel?: "h2" \| "h3"` (default `"h2"`), `subtitle`, `leading`, `actions`, `onClose`, `closeLabel` (defaults to `t("contactsUi.close")`), `closeDisabled`, `closeButtonRef`, `className`. |

### `src/ui.tsx` — Shared Base Elements

| Component / Type | Purpose |
| --- | --- |
| `<Icon name={...} className? />` & `IconName` | Typed `lucide-react` icon lookup (`LUCIDE_ICONS`) plus the bespoke WeChat `"moments"` aperture mark. Always renders `<svg class="icon" aria-hidden="true" strokeWidth={1.7} />`. |
| `<Button>` | Convenience wrapper around `<IconButton>` (`icon`, `label`, `onClick`, `className`, `disabled`, `title`). Prefer `<IconButton>` or `<CloseButton>` for new code when you need `size`, `shape`, `variant`, `ref`, or `title={false}`. |
| `<Notice>`, `<NoticeTitle>`, `<NoticeDescription>`, `<NoticeAction>` | Inline status (`role="status"`) or error (`tone="error"`, `role="alert"`) banner with optional trailing/stacked action slot. |
| `<ErrorNotice>` | Compact alert row (`.connection-error`) for inline form/connection failures. |
| `<Avatar>` | User/group avatar image with initials fallback (`ref` supported). |
| `<Logo>` | Custom AgentWechat brand mark SVG. |

---

## 3. What Belongs in `src/primitives/` vs. Feature Folders

Use this boundary to keep `src/primitives/` cohesive and prevent feature code from accumulating duplicated chrome:

### Belongs in `src/primitives/`

A component belongs in `src/primitives/` when **all** of these hold:

1. **Domain-agnostic:** Takes plain UI props (`label`, `size`, `checked`, `onClose`, `children`) and has **zero imports** from `connection.ts`, `session.ts`, `@agent-wechat/shared` domain payloads, or feature state hooks.
2. **Reused across 2+ features** (or is a recurring chrome primitive that every new feature will need):
   - **Existing:** `IconButton`, `CloseButton`, `Spinner`, `ProgressRing`, `ModalHeader`.
   - **Good candidates when next touched or standardized:** `<Switch>` (toggle controls across settings, notifications, Moments), `<PlayBadge>` (circular video play overlay across chat, Moments, Favorites), `<HorizontalScroller>` (pill/tab bar with overflow fade and chevron buttons), `<Chip>` / `<Tag>`, `<EmptyState>`, `<Dialog>` shell (shared `<dialog>` framing around `<ModalHeader>`).
3. **Self-contained styling & accessibility:** Ships with a sibling `<name>.css`, handles `.dark`, `:disabled`, `:focus-visible`, `@media (prefers-reduced-motion: reduce)`, and `@media (pointer: coarse)` internally.

### Stays in feature folders (`src/`, `src/calls/`, `src/favorites/`, `src/moments/`)

Keep components out of `src/primitives/` when they are:

- Coupled to `Connection`, `Account`, WeChat message kinds, or hub operations (e.g. `Message`, `ConversationRow`, `ForwardMessagesDialog`, `MomentComposerDialog`, `FavoriteDetail`).
- Single-use bespoke product visuals with intentional custom art or layout (e.g. `RedPacketDialog`'s envelope cover, `CallStage`'s theater layout, `StickerPicker`'s drag-reorder grid). These should still compose `src/primitives/` internally (for example, `RedPacketDialog` uses `<CloseButton>` and `<Spinner>`).

### Promotion Rule

- **First use:** Keep local to the feature, while still following the CSS, icon, and a11y rules below.
- **Second use (or third variant):** Extract or generalize into `src/primitives/<name>.tsx` + `<name>.css` and migrate existing call sites rather than copying CSS rules.

---

## 4. Theme Tokens, Typography & Dark Mode

Base tokens live in `src/style.css` and are themed in `src/onboarding.css` (`:root`, `:root[data-palette="orange" | "rose"]`, and `.dark`). Use tokens instead of hard-coding hex values for standard surfaces and text:

| Token | Role | Light default (`onboarding.css`) | Dark (`.dark`) |
| --- | --- | --- | --- |
| `--surface` | Cards, panels, modals, inputs | `#fff` | `#30312f` |
| `--canvas` | Subtle nested fills, hover wells | `#f4f4f1` | `#272826` |
| `--app-background` | Outer workspace canvas | `#eaeae7` | `#20211f` |
| `--onboarding-bg` | Onboarding / login surfaces | `#fafaf8` | `#242523` |
| `--rail` | Left navigation rail | `#252628` | `#252628` |
| `--ink` | Primary text and strong icons | `#25262a` | `#edeeeb` |
| `--muted` | Secondary text, timestamps, subtle icons | `#77797f` | `#a0a29e` |
| `--line` | Hairline borders and dividers | `#e5e5e2` | `#424340` |
| `--accent` / `--accent-hover` | Primary interactive accent | `#bd5721` / `#a44715` | `#bd5721` / `#a44715` |
| `--accent-soft` / `--accent-ink` | Soft tinted badges / active pills | `#fcf0e7` / `#a64b1a` | `#45392f` / `#f2b387` |
| `--bubble` / `--outgoing-ink` | Outgoing chat bubble fill & text | `#f7eadd` / `#382c24` | `#44372f` / `#f7e4d4` |
| `--font` | UI sans font stack | `Inter, -apple-system, ...` | inherited |

- Keep neutral surfaces calm; reserve `--accent` for primary actions, active states, unread indicators, and progress arcs.
- Every custom background or text color you add must be checked in both light mode and `.dark` (including hover contrast against its immediate parent surface).

---

## 5. Icons

- **Use `lucide-react` (never raw hand-authored SVG path tables):** For shared UI chrome and `<IconButton>`, use `<Icon name="..." />` and add new shared keys to `LUCIDE_ICONS` in `src/ui.tsx` (which automatically extends `IconName`). Direct `lucide-react` imports are fine for feature-specific icons or when custom `size`, `fill`, or `strokeWidth` props are needed.
- **Keep bespoke marks intentional and minimal:** Only product-specific marks without a Lucide equivalent stay bespoke SVG (`<Logo>` and `<Icon name="moments" />`).
- **No text-character UI icons:** Never use raw Unicode characters such as `"×"`, `"←"`, or `"→"` for close/navigation buttons; use `<CloseButton>` or `<Icon>` (or a namespaced `<svg class="icon">` in imperative DOM helpers like `src/mention-editor-dom.ts`).
- **Stroke & fill semantics:** Standard `.icon` SVGs inherit `fill: none; stroke: currentColor; stroke-width: 1.7` from `src/style.css`. When a feature needs a filled Lucide icon (such as an active like or star state), pass `fill="currentColor"` on the `lucide-react` component (without applying `.icon`'s `fill: none` override, or explicitly override `fill` in CSS).

---

## 6. CSS Cascade, Specificity & Geometry Rules

Several subtle bugs in `client-ui` come from bundle import order and browser UA defaults. Follow these invariants in every stylesheet:

1. **Respect `main.tsx` CSS import order:** `src/main.tsx` imports feature components **before** `./style.css` and `./onboarding.css`. That means global rules in `style.css` (`.icon-btn` at `(0,1,0)`) and `onboarding.css` (`.icon-btn:hover:where(:not(:disabled))` at `(0,2,0)`, `.dark .icon-btn:hover:where(:not(:disabled))` at `(0,3,0)`) appear **after** feature stylesheets in the compiled bundle.
   - When customizing a migrated `.icon-btn` / `<CloseButton>` in a feature stylesheet, qualify resting rules with `.icon-btn` (e.g. `.foo-close.icon-btn`) and hover rules with `:hover:not(:disabled)` (and `.dark .foo-close.icon-btn:hover:not(:disabled)` when dark hover differs).
   - Never rely on stylesheet load order to win a specificity tie against a primitive size preset (`.icon-btn.icon-btn-xs`, `.icon-btn.icon-btn-sm`, etc.). Either pick the matching `size` prop or qualify the override explicitly (e.g. `.foo.icon-btn.icon-btn-xs` at `(0,3,0)`).
2. **Prevent asymmetric or squished icon buttons:**
   - Prefer `<IconButton>` / `<CloseButton>`, which set `display: grid; place-items: center; padding: 0; flex-shrink: 0`.
   - Any standalone fixed-width centered button (`width <= 44px`) that cannot use `.icon-btn` **must** explicitly set `padding: 0`, otherwise browser UA button padding (`1px 6px`) shifts or squishes the icon inside `border-box`.
   - Keep `flex-shrink: 0` on button SVGs (`style.css` sets `button svg { flex-shrink: 0; }`).
3. **Never let disabled buttons flash hover styles:**
   - Guard custom hover rules with `:hover:not(:disabled)` (and never add unguarded `.icon-btn:hover` rules in global stylesheets).
4. **One spin keyframe for the whole UI:**
   - Use `<Spinner>` for loading states. Do not add new `360deg`/`1turn` `@keyframes` or bespoke CSS border-ring spinners, and do not import `Loader2` from `lucide-react`.
   - Elements that legitimately spin an icon or SVG (such as refresh buttons or `<ProgressRing>`) must import `primitives/spinner.css` and reuse `@keyframes ui-spinner-rotate`.
5. **Avoid counter-rotating animations and odd-pixel centering:**
   - Never counter-rotate a child inside a rotating parent (it wobbles on subpixel frames). Keep rotating arcs and stationary icons as siblings in a `display: inline-grid; place-items: center` container with matching even dimensions (see `ProgressRing`).

---

## 7. Accessibility, Motion & Responsive Breakpoints

- **Semantic controls:** Always give non-submit buttons `type="button"`. Icon-only buttons require a localized `aria-label` (via `t(...)`). Use `title={false}` on `<IconButton>`/`<CloseButton>` when a tooltip would be noisy or redundant (for example, chip remove badges).
- **Dialogs:** Bind `<dialog aria-labelledby={titleId}>` to `<ModalHeader titleId={titleId} />`. Preserve existing `showModal()` / `close()`, Escape, backdrop, and focus-restoration behavior when refactoring dialog chrome.
- **Reduced motion:** Every new CSS animation or transition that loops continuously must be disabled inside `@media (prefers-reduced-motion: reduce)`.
- **Touch targets & responsive breakpoints:**
  - Standard layout breakpoints in `style.css` / `client.css`: `1500px` (wide), `1150px` / `980px` (tablet / split), `720px` (narrow / single-pane), `640px` (compact).
  - On `@media (pointer: coarse)` (touch devices), keep primary dismiss/action targets comfortable (e.g. `44×44` in `modal-header.css`, and reveal hover-only row actions).
- **Localization:** Put all user-visible English strings in `packages/client-ui/locales/en.json` and read them with `t(...)`. Never edit translated locale files directly; run `pnpm i18n check`.

---

## 8. Guardrail Tests & Visual Verification

Prose guidelines only hold when CI enforces them. Whenever you add or extend a primitive under `src/primitives/`:

1. **Add a unit + static guardrail test** in `packages/client-ui/test/` (following `spinner-primitive.test.mjs`, `icon-button-primitives.test.mjs`, `icon-system.test.mjs`, and `modal-header-primitive.test.mjs`):
   - Test rendered DOM semantics (attributes, `aria-*`, `role`, `ref` forwarding, disabled state) using `test/fixtures/react-dom-harness.mjs`.
   - Add a lightweight static check for the CSS/code invariant the primitive exists to protect (for example: no duplicate spin `@keyframes`, no `Loader2`, no fixed-width centered button without `padding: 0`, all `IconName` keys render valid SVGs).
2. **Verify visually against the simulator:**
   - Interactive local preview with pre-seeded chats, video media, Favorites, and Moments: `pnpm client:dev --seed` (or `pnpm --filter @agent-wechat/client-ui dev -- --seed`).
   - Targeted Playwright scenes (which also run post-settle layout invariants in `scenes/invariants.mjs`): `pnpm --filter @agent-wechat/client-ui scenes --grep "<pattern>"`.
   - Add or update a scene in `packages/client-ui/scenes/` when introducing a new screen or state. CI compares screenshots against `main` and waits for the owner's `visual-approved` label.
