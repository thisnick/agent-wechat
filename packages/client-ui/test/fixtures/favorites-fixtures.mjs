export function makeAsset(overrides = {}) {
  return {
    id: "asset_1",
    accountId: "acc1",
    messageId: null,
    favoriteId: 1001,
    itemId: "d1",
    kind: "image",
    variant: "original",
    actualVariant: null,
    state: "pending",
    contentType: null,
    byteLength: null,
    advertisedByteLength: 1024,
    autoDownloadAllowed: true,
    sha256: null,
    filename: "photo.jpg",
    expiresAt: null,
    reason: null,
    retryable: true,
    jobId: null,
    contentUrl: null,
    animationFrames: null,
    officialWriteback: "pending",
    ...overrides,
  };
}

export function makeJob(overrides = {}) {
  return {
    id: "job_1",
    accountId: "acc1",
    kind: "download",
    state: "available",
    phase: "completed",
    attempts: 1,
    cancelRequested: false,
    retryable: false,
    reason: null,
    assetId: "asset_1",
    sourceId: null,
    threadId: null,
    serverMessageId: null,
    completedBytes: 1024,
    totalBytes: 1024,
    result: null,
    createdAt: "2026-12-09T00:00:00Z",
    updatedAt: "2026-12-09T00:00:00Z",
    ...overrides,
  };
}

const unusedRpc = async () => {
  throw new Error("unused");
};

export function makeMediaClient(overrides = {}) {
  return {
    favoriteItemMedia: unusedRpc,
    transferFavoriteItemMedia: unusedRpc,
    job: unusedRpc,
    cancelJob: unusedRpc,
    retryJob: unusedRpc,
    mediaContent: unusedRpc,
    ...overrides,
  };
}

export function makeNote(overrides = {}) {
  return {
    id: 2001,
    type: "note",
    typeCode: 18,
    title: null,
    description: null,
    tags: [],
    source: { from: "wxid_self", chat: null, sourceId: "src_1" },
    createdAt: 1700000000,
    updatedAt: 1700000000,
    status: "complete",
    link: null,
    location: null,
    dataItems: [
      { dataId: "body_1", htmlId: "WeNoteHtmlFile", type: "file", typeCode: 8, title: "body.htm", description: null, format: ".htm", size: 120 },
      { dataId: "text_1", htmlId: "-1", type: "text", typeCode: 1, title: null, description: "Hello note", format: null, size: null },
    ],
    chatHistory: null,
    ...overrides,
  };
}
