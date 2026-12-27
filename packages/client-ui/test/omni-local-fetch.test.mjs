import assert from "node:assert/strict";
import test from "node:test";
import { fetchUntitledFavoriteDetails, isUntitledCompleteFavorite } from "../src/favorites/favorites-state.ts";
import { fetchLocalSourcePage } from "../src/omni-search/omni-local-fetch.ts";

function untitledNote(id) {
  return {
    id,
    type: "note",
    typeCode: 18,
    title: null,
    description: null,
    starred: false,
    tags: [],
    source: { from: "sim_self", chat: null, sourceId: `n${id}` },
    createdAt: 1700000000 + id,
    updatedAt: 1700000000 + id,
    status: "complete",
  };
}

test("fetchLocalSourcePage enriches untitled complete favorites (notes and locations) without affecting titled or pending rows", async () => {
  const detailCalls = [];
  const noteSummary = {
    ...untitledNote(101),
    tags: [{ id: 1, name: "Travel" }],
  };
  const locationSummary = {
    id: 102,
    type: "location",
    typeCode: 6,
    title: null,
    description: null,
    starred: false,
    tags: [{ id: 1, name: "Travel" }],
    source: { from: "sim_mei", chat: "sim_mei", sourceId: "l1" },
    createdAt: 1700000200,
    updatedAt: 1700000200,
    status: "complete",
  };
  const titledSummary = {
    id: 103,
    type: "file",
    typeCode: 8,
    title: "Kyoto-Ryokan-Receipt.pdf",
    description: null,
    starred: false,
    tags: [{ id: 2, name: "Receipts" }],
    source: { from: "sim_self", chat: null, sourceId: "f1" },
    createdAt: 1700000300,
    updatedAt: 1700000300,
    status: "complete",
  };
  const pendingSummary = {
    ...untitledNote(104),
    starred: null,
    status: "pending",
  };
  const failingSummary = untitledNote(105);

  const connection = {
    session: {
      client: {
        favorites: async () => ({
          items: [noteSummary, locationSummary, titledSummary, pendingSummary, failingSummary],
          nextCursor: null,
          usage: null,
          scanComplete: true,
          synced: true,
          pendingDetailsCount: 1,
        }),
        favorite: async (_account, id) => {
          detailCalls.push(id);
          if (id === 101) {
            return {
              ...noteSummary,
              link: null,
              location: null,
              dataItems: [
                { type: "text", typeCode: 1, title: null, description: "Kyoto autumn checklist\n• ICOCA card on phone wallet", format: null, size: null },
              ],
              chatHistory: null,
              channels: null,
            };
          }
          if (id === 102) {
            return {
              ...locationSummary,
              link: null,
              location: { poiName: "Tennessee Valley Trailhead", label: "591 Tennessee Valley Rd, Mill Valley, CA", latitude: 37.86, longitude: -122.53 },
              dataItems: [],
              chatHistory: null,
              channels: null,
            };
          }
          throw new Error("transient read failure");
        },
      },
    },
  };

  const result = await fetchLocalSourcePage({
    connection,
    account: "acct1",
    source: "favorites",
    search: "kyoto",
    limit: 20,
    signal: new AbortController().signal,
  });

  // Only complete items lacking both title and description read detail (never titled or pending rows).
  assert.deepEqual(detailCalls, [101, 102, 105]);
  assert.equal(result.rows[0].name, "Kyoto autumn checklist");
  assert.equal(result.rows[0].subtitle, "• ICOCA card on phone wallet");
  assert.equal(result.rows[1].name, "Tennessee Valley Trailhead");
  assert.equal(result.rows[1].subtitle, "591 Tennessee Valley Rd, Mill Valley, CA");
  assert.equal(result.rows[2].name, "Kyoto-Ryokan-Receipt.pdf");
  assert.equal(result.rows[3].name, "Loading details…");
  assert.equal(result.rows[4].name, "Note");
});

test("fetchLocalSourcePage batches untitled favorite enrichment in groups of 6 and stops immediately on abort", async () => {
  const items = Array.from({ length: 10 }, (_, idx) => untitledNote(200 + idx));
  let inFlight = 0;
  let maxConcurrency = 0;
  const completedIds = [];

  const fullConnection = {
    session: {
      client: {
        favorites: async () => ({
          items,
          nextCursor: null,
          usage: null,
          scanComplete: true,
          synced: true,
          pendingDetailsCount: 0,
        }),
        favorite: async (_account, id) => {
          inFlight += 1;
          maxConcurrency = Math.max(maxConcurrency, inFlight);
          await Promise.resolve();
          inFlight -= 1;
          completedIds.push(id);
          return {
            ...untitledNote(id),
            link: null,
            location: null,
            dataItems: [{ type: "text", typeCode: 1, title: null, description: `Note title ${id}`, format: null, size: null }],
            chatHistory: null,
            channels: null,
          };
        },
      },
    },
  };

  const full = await fetchLocalSourcePage({
    connection: fullConnection,
    account: "acct1",
    source: "favorites",
    search: "note",
    limit: 20,
    signal: new AbortController().signal,
  });
  assert.equal(maxConcurrency, 6);
  assert.equal(completedIds.length, 10);
  assert.equal(full.rows[9].name, "Note title 209");

  // Aborting during batch 1 must prevent batch 2 from ever starting and reject with AbortError.
  const controller = new AbortController();
  const abortedCalls = [];
  const abortingConnection = {
    session: {
      client: {
        favorites: async () => ({
          items,
          nextCursor: null,
          usage: null,
          scanComplete: true,
          synced: true,
          pendingDetailsCount: 0,
        }),
        favorite: async (_account, id, signal) => {
          abortedCalls.push(id);
          if (abortedCalls.length === 3) {
            controller.abort(new DOMException("cancelled", "AbortError"));
          }
          if (signal.aborted) {
            throw signal.reason;
          }
          return {
            ...untitledNote(id),
            link: null,
            location: null,
            dataItems: [{ type: "text", typeCode: 1, title: null, description: `Note ${id}`, format: null, size: null }],
            chatHistory: null,
            channels: null,
          };
        },
      },
    },
  };

  await assert.rejects(
    fetchLocalSourcePage({
      connection: abortingConnection,
      account: "acct1",
      source: "favorites",
      search: "note",
      limit: 20,
      signal: controller.signal,
    }),
    (err) => err?.name === "AbortError",
  );
  assert.deepEqual(abortedCalls, [200, 201, 202, 203, 204, 205]);
});

test("fetchUntitledFavoriteDetails trims whitespace titles, skips unchanged cached details, respects types, and returns empty when stale", async () => {
  const whitespaceNote = { ...untitledNote(301), title: "   ", description: "\n\t" };
  const cachedNote = untitledNote(302);
  const locationItem = { ...untitledNote(303), type: "location", typeCode: 6 };
  assert.equal(isUntitledCompleteFavorite(whitespaceNote), true);
  assert.equal(isUntitledCompleteFavorite({ ...untitledNote(304), title: "Has title" }), false);

  const requested = [];
  const client = {
    favorite: async (_account, id) => {
      requested.push(id);
      return { ...untitledNote(id), link: null, location: null, dataItems: [], chatHistory: null, channels: null };
    },
  };

  const loaded = await fetchUntitledFavoriteDetails(client, "acct1", [whitespaceNote, cachedNote, locationItem], {
    knownDetails: { 302: { ...cachedNote, link: null, location: null, dataItems: [], chatHistory: null, channels: null } },
    types: new Set(["note"]),
  });
  assert.deepEqual(requested, [301]);
  assert.deepEqual(
    loaded.map((item) => item.id),
    [301],
  );

  let stale = false;
  const staleResult = await fetchUntitledFavoriteDetails(
    {
      favorite: async (_account, id) => {
        stale = true;
        return { ...untitledNote(id), link: null, location: null, dataItems: [], chatHistory: null, channels: null };
      },
    },
    "acct1",
    [whitespaceNote],
    { isStale: () => stale },
  );
  assert.deepEqual(staleResult, []);
});
