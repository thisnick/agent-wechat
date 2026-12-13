// Post-settle UI invariants run automatically by capture.spec.mjs on every scene,
// viewport, and translation.
//
// Two groups of rules live here:
// - Always-on page rules (horizontal overflow, loaded visible images)
// - Landmark-triggered rules that activate whenever a matching widget is open
//   (dialogs, menus, and `dialog.photo-viewer` lightboxes).
//
// A scene that intentionally tests a violated state (for example, a broken image
// error card) can opt out of specific rules with `skipInvariants: ["loaded-images"]`.

/** Ordered catalog of UI invariant rules validated by scenes/check.mjs and rendered in reports. */
export const INVARIANT_RULES = [
  { id: "no-horizontal-overflow", scope: "Every screen (no horizontal page overflow)" },
  { id: "loaded-images", scope: "Every visible image decoded with non-zero size" },
  { id: "dialog-in-viewport", scope: "Any open modal or dialog fits inside viewport" },
  { id: "menu-in-viewport", scope: "Any open menu fits inside viewport" },
  {
    id: "lightbox-layout",
    scope: "Any open photo viewer: centered media, arrow/header/filmstrip clearance, zero wrapper padding",
  },
];

export const INVARIANT_RULE_IDS = new Set(INVARIANT_RULES.map((rule) => rule.id));

/**
 * Browser-side collector for `dialog.photo-viewer` geometry metrics.
 * Kept self-contained so it can be passed directly to `page.evaluate` or `locator.evaluate`.
 */
export function measureLightboxElement(lightbox) {
  const isVisibleRect = (el) => {
    if (!el || el.getClientRects().length === 0) return false;
    const style = getComputedStyle(el);
    if (style.display === "none" || style.visibility === "hidden" || Number.parseFloat(style.opacity) === 0) return false;
    const rect = el.getBoundingClientRect();
    return rect.width > 0 && rect.height > 0;
  };
  if (!lightbox || !isVisibleRect(lightbox)) return null;
  const head = lightbox.querySelector(".photo-viewer-head");
  const body = lightbox.querySelector(".photo-viewer-body");
  const thumbs = lightbox.querySelector(".photo-thumbnails");
  const prev = lightbox.querySelector(".photo-previous");
  const next = lightbox.querySelector(".photo-next");
  const media = body?.querySelector("img.media-preview") ?? body?.querySelector("video") ?? body?.querySelector(".media-frame");
  const wrapper = lightbox.querySelector(".photo-stage.react-transform-wrapper");
  const content = wrapper?.querySelector(".photo-transform") ?? null;

  const box = (el) => {
    if (!el || !isVisibleRect(el)) return null;
    const r = el.getBoundingClientRect();
    return { x: r.left, y: r.top, width: r.width, height: r.height, right: r.right, bottom: r.bottom };
  };

  let wrapperMetrics = null;
  if (wrapper) {
    if (!content) {
      wrapperMetrics = { missingContent: true };
    } else {
      const style = getComputedStyle(wrapper);
      const wrapperRect = wrapper.getBoundingClientRect();
      const contentRect = content.getBoundingClientRect();
      wrapperMetrics = {
        missingContent: false,
        paddingTop: Number.parseFloat(style.paddingTop) || 0,
        paddingRight: Number.parseFloat(style.paddingRight) || 0,
        paddingBottom: Number.parseFloat(style.paddingBottom) || 0,
        paddingLeft: Number.parseFloat(style.paddingLeft) || 0,
        borderTop: Number.parseFloat(style.borderTopWidth) || 0,
        borderRight: Number.parseFloat(style.borderRightWidth) || 0,
        borderBottom: Number.parseFloat(style.borderBottomWidth) || 0,
        borderLeft: Number.parseFloat(style.borderLeftWidth) || 0,
        clientWidth: wrapper.clientWidth,
        contentOffsetWidth: content.offsetWidth,
        clientHeight: wrapper.clientHeight,
        contentOffsetHeight: content.offsetHeight,
        contentShiftX: contentRect.left + contentRect.width / 2 - (wrapperRect.left + wrapperRect.width / 2),
        contentShiftY: contentRect.top + contentRect.height / 2 - (wrapperRect.top + wrapperRect.height / 2),
      };
    }
  }

  return {
    head: box(head),
    body: box(body),
    thumbs: box(thumbs),
    prev: box(prev),
    next: box(next),
    media: box(media),
    wrapper: wrapperMetrics,
  };
}

/** Measures page-level overflow, visible images (via IntersectionObserver), and open dialogs/menus. */
async function collectPageMetrics(page) {
  return page.evaluate(async () => {
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const isVisibleRect = (el) => {
      if (!el || el.getClientRects().length === 0) return false;
      const style = getComputedStyle(el);
      if (style.display === "none" || style.visibility === "hidden" || Number.parseFloat(style.opacity) === 0) return false;
      const rect = el.getBoundingClientRect();
      return rect.width > 0 && rect.height > 0;
    };
    const shortLabel = (el) => {
      const tag = el.tagName.toLowerCase();
      const cls = typeof el.className === "string" ? el.className.trim().split(/\s+/).filter(Boolean).slice(0, 2).join(".") : "";
      const role = el.getAttribute("role");
      const label = el.getAttribute("aria-label");
      return `${tag}${cls ? `.${cls}` : ""}${role ? `[role=${role}]` : ""}${label ? `("${label.slice(0, 40)}")` : ""}`;
    };
    const checkViewportBounds = (elements) => {
      const issues = [];
      for (const el of elements) {
        const r = el.getBoundingClientRect();
        if (r.left < -1 || r.top < -1 || r.right > vw + 1 || r.bottom > vh + 1) {
          issues.push(
            `${shortLabel(el)} rect=[${Math.round(r.left)},${Math.round(r.top)}..${Math.round(r.right)},${Math.round(r.bottom)}] outside viewport ${vw}x${vh}`,
          );
        }
      }
      return issues;
    };

    const docScrollWidth = Math.ceil(document.documentElement.scrollWidth);
    const bodyScrollWidth = Math.ceil(document.body.scrollWidth);
    const overflowIssues = [];
    if (docScrollWidth > vw + 1) overflowIssues.push(`documentElement.scrollWidth=${docScrollWidth} > innerWidth=${vw}`);
    if (bodyScrollWidth > vw + 1) overflowIssues.push(`body.scrollWidth=${bodyScrollWidth} > innerWidth=${vw}`);

    // Use IntersectionObserver (matching settle.mjs / capture.spec.mjs) so images clipped
    // outside a scroll container are not falsely counted as visible in the viewport.
    const candidateImgs = [...document.querySelectorAll("img")].filter((img) => {
      const style = getComputedStyle(img);
      return style.display !== "none" && style.visibility !== "hidden" && Number.parseFloat(style.opacity) > 0 && img.getClientRects().length > 0;
    });
    const visibleImgs = candidateImgs.length
      ? await new Promise((resolve) => {
          const observer = new IntersectionObserver((entries) => {
            observer.disconnect();
            resolve(entries.filter((entry) => entry.isIntersecting).map((entry) => entry.target));
          });
          for (const img of candidateImgs) observer.observe(img);
        })
      : [];
    const brokenImages = [];
    for (const img of visibleImgs) {
      const rect = img.getBoundingClientRect();
      if (!img.complete || img.naturalWidth === 0 || rect.width === 0 || rect.height === 0) {
        brokenImages.push(
          `${shortLabel(img)} (complete=${img.complete}, natural=${img.naturalWidth}x${img.naturalHeight}, rect=${Math.round(rect.width)}x${Math.round(rect.height)})`,
        );
      }
    }

    const dialogs = [...document.querySelectorAll('dialog[open], [role="dialog"]')].filter(isVisibleRect);
    const menus = [...document.querySelectorAll('[role="menu"]')].filter(isVisibleRect);
    return {
      overflowIssues,
      brokenImages,
      dialogCount: dialogs.length,
      dialogIssues: checkViewportBounds(dialogs),
      menuCount: menus.length,
      menuIssues: checkViewportBounds(menus),
    };
  });
}

/**
 * Evaluates all applicable UI invariants on a settled page and returns a JSON-serializable
 * result for `<name>.json` under `.scenes/invariants/`.
 */
export async function collectSceneInvariants(page, scene, { name, viewport, language = "en" }) {
  const skipped = new Set(scene.skipInvariants ?? []);
  const raw = await collectPageMetrics(page);
  const lightbox = page.locator("dialog.photo-viewer[open]").first();
  const lightboxData = (await lightbox.count()) > 0 ? await lightbox.evaluate(measureLightboxElement) : null;

  const checks = [];
  const record = (rule, applicable, issues) => {
    if (!applicable) return;
    if (skipped.has(rule)) {
      checks.push({ rule, status: "skipped" });
      return;
    }
    if (issues.length) {
      checks.push({ rule, status: "failed", detail: issues.join("; ") });
    } else {
      checks.push({ rule, status: "passed" });
    }
  };

  record("no-horizontal-overflow", true, raw.overflowIssues);
  record("loaded-images", true, raw.brokenImages);
  record("dialog-in-viewport", raw.dialogCount > 0, raw.dialogIssues);
  record("menu-in-viewport", raw.menuCount > 0, raw.menuIssues);
  record("lightbox-layout", lightboxData !== null, lightboxData ? evaluateLightboxIssues(lightboxData) : []);

  return { name, scene: scene.name, viewport, language, checks };
}

/** Pure evaluator for `lightbox-layout` metrics collected in the browser. */
export function evaluateLightboxIssues(data) {
  const issues = [];
  const { head, body, thumbs, prev, next, media, wrapper } = data;
  if (!head) issues.push("missing visible .photo-viewer-head");
  if (!body) issues.push("missing visible .photo-viewer-body");
  if (!media) issues.push("missing visible stage media inside .photo-viewer-body");
  if (head && body && media) {
    if (media.y < head.bottom - 1) {
      issues.push(`media top (${media.y.toFixed(1)}px) overlaps header bottom (${head.bottom.toFixed(1)}px)`);
    }
    if (media.bottom > body.bottom + 1) {
      issues.push(`media bottom (${media.bottom.toFixed(1)}px) extends below body (${body.bottom.toFixed(1)}px)`);
    }
    if (thumbs && media.bottom > thumbs.y + 1) {
      issues.push(`media bottom (${media.bottom.toFixed(1)}px) overlaps filmstrip top (${thumbs.y.toFixed(1)}px)`);
    }
    if (prev && media.x < prev.right - 1) {
      issues.push(`media left (${media.x.toFixed(1)}px) overlaps .photo-previous right (${prev.right.toFixed(1)}px)`);
    }
    if (next && media.right > next.x + 1) {
      issues.push(`media right (${media.right.toFixed(1)}px) overlaps .photo-next left (${next.x.toFixed(1)}px)`);
    }
    const shiftX = media.x + media.width / 2 - (body.x + body.width / 2);
    const shiftY = media.y + media.height / 2 - (body.y + body.height / 2);
    if (Math.abs(shiftX) > 3) {
      issues.push(`media center shifted ${shiftX >= 0 ? "+" : ""}${shiftX.toFixed(1)}px horizontally in .photo-viewer-body (max ±3px)`);
    }
    if (Math.abs(shiftY) > 3) {
      issues.push(`media center shifted ${shiftY >= 0 ? "+" : ""}${shiftY.toFixed(1)}px vertically in .photo-viewer-body (max ±3px)`);
    }
  }
  if (wrapper) {
    if (wrapper.missingContent) {
      issues.push(".photo-stage.react-transform-wrapper is missing .photo-transform child");
      return issues;
    }
    const pads = [wrapper.paddingTop, wrapper.paddingRight, wrapper.paddingBottom, wrapper.paddingLeft];
    if (pads.some((value) => value !== 0)) {
      issues.push(`.photo-stage wrapper has non-zero padding (${pads.join("px ")}px)`);
    }
    const borders = [wrapper.borderTop, wrapper.borderRight, wrapper.borderBottom, wrapper.borderLeft];
    if (borders.some((value) => value !== 0)) {
      issues.push(`.photo-stage wrapper has non-zero border (${borders.join("px ")}px)`);
    }
    if (wrapper.clientWidth !== wrapper.contentOffsetWidth || wrapper.clientHeight !== wrapper.contentOffsetHeight) {
      issues.push(
        `.photo-stage client (${wrapper.clientWidth}x${wrapper.clientHeight}) != .photo-transform offset (${wrapper.contentOffsetWidth}x${wrapper.contentOffsetHeight})`,
      );
    }
    if (Math.abs(wrapper.contentShiftX) > 1 || Math.abs(wrapper.contentShiftY) > 1) {
      issues.push(`.photo-transform center shifted (${wrapper.contentShiftX.toFixed(1)}px, ${wrapper.contentShiftY.toFixed(1)}px) inside .photo-stage`);
    }
  }
  return issues;
}
