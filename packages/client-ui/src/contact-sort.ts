const pinyinCollator = new Intl.Collator("zh-Hans-CN", {
  sensitivity: "base",
  numeric: true,
});

const exactCollator = new Intl.Collator("zh-Hans-CN", {
  sensitivity: "variant",
  numeric: true,
});

function sortBucket(label: string): number {
  const first = label.charAt(0);
  if (!first) return 1;
  // Match backend contact_sort.rs: Latin letters (including folded diacritics)
  // and Han ideographs (sorted via pinyin) belong to bucket 0 (A–Z); digits,
  // symbols, emoji, and other scripts (Cyrillic, Greek, kana, Hangul) go in #.
  if (/^\p{Script=Han}/u.test(first)) return 0;
  const folded = first.normalize("NFD").replace(/\p{Diacritic}/gu, "");
  return /^[A-Za-z]/.test(folded) ? 0 : 1;
}

/**
 * Compare two display labels for client-merged lists (such as OmniSearch
 * "Other people" combining non-contacts, unknown rows and contact requests).
 * Letters and CJK names sort before digits, punctuation and symbols (`#`),
 * using pinyin collation for Chinese and case-insensitive order for Latin,
 * with deterministic tie-breaking on exact label and code-unit ID.
 */
export function compareContactLabels(leftLabel: string, rightLabel: string, leftId: string, rightId: string): number {
  const left = leftLabel.trim();
  const right = rightLabel.trim();
  const bucketDiff = sortBucket(left) - sortBucket(right);
  if (bucketDiff !== 0) return bucketDiff;
  const primaryDiff = pinyinCollator.compare(left, right);
  if (primaryDiff !== 0) return primaryDiff;
  const exactDiff = exactCollator.compare(left, right);
  if (exactDiff !== 0) return exactDiff;
  return leftId < rightId ? -1 : leftId > rightId ? 1 : 0;
}

export interface MergeableHit<TRequest> {
  id: string;
  name: string;
  subtitle?: string;
  kind: "contacts" | "groups" | "messages" | "favorites" | "moments" | "officialAccounts" | "articles" | "otherPeople" | "discovery";
  request?: TRequest;
}

export interface MergeableRequest {
  peerId: string;
  displayName: string;
  isContact: boolean;
}

/**
 * Merge paginated OmniSearch hits with matching contact requests while keeping
 * saved contacts in their backend-sorted positions and never dropping a peer
 * whose request status drifted from its cached contact hit.
 */
export function mergeOmniHits<TRequest extends MergeableRequest, THit extends MergeableHit<TRequest>>(
  hits: THit[],
  visibleRequests: TRequest[],
  toRequestHit: (request: TRequest) => THit,
): THit[] {
  const requestById = new Map<string, TRequest>();
  for (const request of visibleRequests) requestById.set(request.peerId, request);
  const replaced = new Set<string>();
  const merged: THit[] = [];
  for (const hit of hits) {
    const request = requestById.get(hit.id);
    if (request && (hit.kind === "contacts" || hit.kind === "otherPeople")) {
      const targetKind = request.isContact ? "contacts" : "otherPeople";
      if (hit.kind === "contacts" && targetKind === "contacts") {
        replaced.add(hit.id);
        merged.push(toRequestHit(request));
      }
      // Otherwise skip the stale hit without marking replaced so the request
      // loop below emits it once in its target section.
      continue;
    }
    merged.push(hit);
  }
  for (const request of visibleRequests) {
    if (replaced.has(request.peerId)) continue;
    merged.push(toRequestHit(request));
  }
  return merged;
}
