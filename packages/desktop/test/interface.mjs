// Native WebView regression checks against synthetic HTTP data, never WeChat.
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import { createHash } from "node:crypto";
import { crc32 } from "node:zlib";
import { browserNavigationAcceptance } from "./browser-navigation.mjs";
import { reloadPage } from "./webdriver-navigation.mjs";

export async function interfaceAcceptance({ script, invoke, until, resize, capture }) {
  const png = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAgAAAAICAIAAABLbSncAAAAFElEQVR4nGPUrZjGgA0wYRUdtBIA+kEBS3hZwQIAAAAASUVORK5CYII=", "base64");
  // Multi-chunk (> 256 KiB) valid PNG carrying arbitrary binary bytes in an
  // ancillary chunk so native WebView downloads exercise raw IPC framing.
  const largePayloadLen = 300 * 1024 + 17;
  const largePng = (() => {
    const payload = Buffer.alloc(largePayloadLen);
    for (let i = 0; i < largePayloadLen; i++) payload[i] = (i ^ (i >>> 9) ^ (i >>> 17)) & 0xff;
    const type = Buffer.from("awXt");
    const length = Buffer.alloc(4);
    length.writeUInt32BE(largePayloadLen, 0);
    const crc = Buffer.alloc(4);
    crc.writeUInt32BE(crc32(Buffer.concat([type, payload])) >>> 0, 0);
    return Buffer.concat([png.subarray(0, -12), length, type, payload, crc, png.subarray(-12)]);
  })();
  const peers = ["first", "second"];
  const threads = peers.map((id) => ({
    id,
    accountId: "fixture",
    peerId: id,
    kind: "direct",
    displayName: id,
    unreadCount: 0,
    muted: false,
    readStateVersion: "0",
    history: {},
  }));
  threads.push({
    ...threads[0],
    id: "fixture@chatroom",
    peerId: "fixture@chatroom",
    kind: "group",
    displayName: "Test group",
    avatarMembers: peers.map((id) => ({ id, displayName: id })),
  });
  let avatarReads = 0;
  let originalLookups = 0;
  const base = {
    accountId: "fixture",
    threadId: "first",
    senderId: "first",
    direction: "incoming",
    createdAt: "2026-10-26T12:00:00Z",
    media: [],
  };
  const link = {
    title: "Shared video title",
    description: "Card description",
    url: "https://example.com/article",
    sourceName: "Example",
  };
  const messages = [
    {
      ...base,
      id: "link-original",
      serverId: "101",
      type: 49,
      appMessageType: 4,
      link,
    },
    {
      ...base,
      id: "link-reply",
      serverId: "102",
      type: 49,
      appMessageType: 57,
      body: "About this link",
      quote: {
        serverId: "101",
        type: 49,
        appMessageType: 4,
        state: "embedded",
        senderId: "first",
        embeddedLink: link,
      },
    },
    {
      ...base,
      id: "sticker-original",
      serverId: "103",
      type: 49,
      appMessageType: 8,
    },
    {
      ...base,
      id: "sticker-reply",
      serverId: "104",
      type: 49,
      appMessageType: 57,
      body: "About this sticker",
      quote: {
        serverId: "103",
        type: 49,
        appMessageType: 8,
        state: "embedded",
        senderId: "first",
        embeddedSticker: true,
      },
    },
  ];
  const assets = messages.map((message, i) => {
    const bytes = i === 0 ? largePng : png;
    return {
      id: "fixture-asset-" + i,
      messageId: message.id,
      accountId: "fixture",
      kind: i < 2 ? "image" : "sticker",
      variant: i < 2 ? "thumbnail" : "original",
      actualVariant: i < 2 ? "thumbnail" : "original",
      state: "available",
      contentType: "image/png",
      byteLength: bytes.length,
      sha256: createHash("sha256").update(bytes).digest("hex"),
      retryable: false,
    };
  });
  const backend = createServer(async (req, res) => {
    const path = new URL(req.url, "http://localhost").pathname;
    if (path === "/browser" || /^\/assets\/[\w.-]+$/.test(path)) {
      const file = path === "/browser" ? "/index.html" : path;
      res.setHeader("Content-Type", path === "/browser" ? "text/html" : path.endsWith(".css") ? "text/css" : "text/javascript");
      return res.end(await readFile(new URL("../../client-ui/dist" + file, import.meta.url)));
    }
    res.setHeader("Content-Type", "application/json");
    const json = (value) => res.end(JSON.stringify(value));
    if (path === "/v1/status")
      return json({
        serverId: "interface-fixture",
        version: { backend: "native" },
      });
    if (path === "/v1/accounts")
      return json({
        items: [{ id: "fixture", alias: "Interface fixture", authenticated: true }],
      });
    if (path === "/v1/accounts/fixture") return json({ authenticated: true, contactSyncReady: true });
    if (path.endsWith("/capabilities")) return json({});
    if (path.endsWith("/threads")) return json({ items: threads, nextCursor: null, asOfEventCursor: "0" });
    if (path.endsWith("/threads/first/messages")) return json({ items: messages, nextCursor: null, asOfEventCursor: "0" });
    if (path.endsWith("/contacts") || path.endsWith("/messages")) return json({ items: [], nextCursor: null, asOfEventCursor: "0" });
    if (/\/messages\/[^/]+$/.test(path)) originalLookups++;
    if (path.endsWith("/read-state")) return json({});
    const messageAssets = assets.filter((asset) => path.endsWith(`/messages/${asset.messageId}/media`));
    if (messageAssets.length) return json({ items: messageAssets });
    const contentAsset = assets.find((asset) => path.endsWith(`/media/${asset.id}/content`));
    if (contentAsset) {
      res.setHeader("Content-Type", "image/png");
      return res.end(contentAsset.id === "fixture-asset-0" ? largePng : png);
    }
    if (path.endsWith("/events/stream")) {
      res.setHeader("Content-Type", "text/event-stream");
      res.write(": ready\n\n");
      return;
    }
    if (peers.some((id) => path.endsWith("/avatars/" + id))) {
      avatarReads++;
      res.setHeader("Content-Type", "image/png");
      return res.end(png);
    }
    const thread = threads.find((item) => path.endsWith("/threads/" + item.id));
    if (thread) return json(thread);
    res.statusCode = 404;
    json({ error: { code: "not_found" } });
  });
  let connection;
  const click = (text) => script(`[...document.querySelectorAll('button')].find(b => b.textContent.trim() === ${JSON.stringify(text)}).click(); return true`);
  const avatars = "return [...document.querySelectorAll('.conversation-avatar img')].map(im => im.naturalWidth)";
  const imagesReady = (widths) => widths.length >= 2 && widths.every((width) => width === 8);
  try {
    await new Promise((resolve) => backend.listen(0, "127.0.0.1", resolve));
    connection = await invoke("desktop_remote", {
      name: "Interface fixture hub",
      endpoint: "http://127.0.0.1:" + backend.address().port,
      key: "a".repeat(64),
      certificate: null,
    });
    await reloadPage(script, until);
    await until("return Boolean(document.querySelector('.login-account'))", Boolean);
    await script("document.querySelector('.login-account').click(); return true");
    await until(avatars, imagesReady);
    assert.equal(avatarReads, 2);
    // Displaying an object URL does not mean the optional IndexedDB write has
    // committed. Establish the persisted-cache precondition before reloading.
    await until(
      `return new Promise((resolve, reject) => {
        const open = indexedDB.open('agent-wechat-cache');
        open.onerror = () => reject(open.error);
        open.onsuccess = () => {
          const db = open.result, tx = db.transaction('avatars', 'readonly');
          const request = tx.objectStore('avatars').getAll();
          request.onerror = () => reject(request.error);
          request.onsuccess = () => resolve(request.result.filter(row =>
            row.key[2] === 'fixture' && ${JSON.stringify(peers)}.includes(row.key[3]) &&
            row.data.content?.byteLength === ${png.length}
          ).length);
          tx.oncomplete = () => db.close();
        };
      })`,
      (count) => count === peers.length,
    );
    await reloadPage(script, until);
    await until(avatars, imagesReady);
    assert.equal(avatarReads, 2, "restart must reuse readable local image bytes");
    // Recreate the older storage format to check upgrade recovery in real WebKit.
    await script(`return new Promise((resolve, reject) => {
      const open = indexedDB.open('agent-wechat-cache');
      open.onerror = () => reject(open.error);
      open.onsuccess = () => {
        const db = open.result, tx = db.transaction('avatars', 'readwrite');
        const request = tx.objectStore('avatars').getAll();
        request.onsuccess = () => {
          for (const row of request.result) {
            if (!row.data.content) continue;
            row.data.blob = new Blob([row.data.content], { type: row.data.contentType });
            delete row.data.content; delete row.data.contentType;
            tx.objectStore('avatars').put(row);
          }
        };
        tx.oncomplete = () => { db.close(); resolve(true); };
        tx.onabort = () => reject(tx.error);
      };
    })`);
    await reloadPage(script, until);
    await until(avatars, imagesReady);
    assert.ok(avatarReads <= 4, "legacy recovery must fetch cached bytes at most once per avatar");
    await resize(1200, 1000);
    await script("document.querySelector('.chat-row').click(); return true");
    await until("return [...document.querySelectorAll('article[data-message-id]')].map(el => el.dataset.messageId)", (ids) =>
      messages.every((message) => ids.includes(message.id)),
    );
    for (const id of messages.map((message) => message.id)) {
      await script(`document.querySelector('[data-message-id="${id}"]').scrollIntoView({block:'center'}); return true`);
      await until(
        `return document.querySelector('[data-message-id="${id}"] img.media-preview, [data-message-id="${id}"] .shared-link-art img')?.naturalWidth`,
        (width) => width === 8,
      );
    }
    await until(
      `return new Promise((resolve, reject) => {
        const open = indexedDB.open('agent-wechat-cache');
        open.onerror = () => reject(open.error);
        open.onsuccess = () => {
          const db = open.result, tx = db.transaction('media', 'readonly');
          const request = tx.objectStore('media').getAll();
          request.onerror = () => reject(request.error);
          request.onsuccess = () => resolve(request.result.some(row => {
            const buf = row.data?.content;
            if (!buf || buf.byteLength !== ${largePng.length}) return false;
            const view = new Uint8Array(buf);
            for (let i = 0; i < ${largePayloadLen}; i++) {
              if (view[${png.length - 4} + i] !== ((i ^ (i >>> 9) ^ (i >>> 17)) & 0xff)) return false;
            }
            return true;
          }));
          tx.oncomplete = () => db.close();
        };
      })`,
      Boolean,
    );
    const compact = await script(`const card = document.querySelector('.compact-link-card');
      return {text:card.innerText, links:document.querySelectorAll('.quote-preview a, .quote-preview button').length,
      width:card.getBoundingClientRect().width, bubble:card.closest('.bubble').getBoundingClientRect().width,
      stickers:document.querySelectorAll('.sticker-card img').length};`);
    assert.ok(compact.text.includes(link.title) && compact.text.includes("example.com"));
    assert.ok(!compact.text.includes(link.description) && !compact.text.includes(link.url));
    assert.equal(compact.links, 0, "quote previews must have a single navigation target");
    assert.ok(compact.width <= compact.bubble, "compact cards must fit their reply bubble");
    assert.equal(compact.stickers, 2, "shared sticker and embedded quote must both render");
    assert.equal(originalLookups, 0, "rendering quotes must not fetch original messages");
    if (capture) await capture();
    await resize(420, 820);
    const headerAvatars = `return [...document.querySelectorAll('.chat-header .conversation-avatar img')].map(img => {
      const rect = img.getBoundingClientRect();
      const frame = img.closest('.conversation-avatar').getBoundingClientRect();
      return { loaded: img.naturalWidth === 8, visible: rect.width > 0 && rect.height > 0,
        contained: rect.left >= frame.left && rect.right <= frame.right && rect.top >= frame.top && rect.bottom <= frame.bottom };
    });`;
    const headerReady = (count) => (avatars) => avatars.length === count && avatars.every((avatar) => avatar.loaded && avatar.visible && avatar.contained);
    await until(headerAvatars, headerReady(1));
    const readsBeforeGroup = avatarReads;
    await script("document.querySelector('button[aria-label=\"Back to conversations\"]').click(); return true");
    await script("[...document.querySelectorAll('.chat-row')].find(row => row.querySelector('.chat-name')?.textContent === 'Test group').click(); return true");
    await until(headerAvatars, headerReady(2));
    assert.equal(avatarReads, readsBeforeGroup, "mobile group headers reuse the same visible members' cached avatars");
    await script("document.querySelector('button[aria-label=\"Back to conversations\"]').click(); return true");
    await script("document.querySelector('.chat-row').click(); return true");
    await until(headerAvatars, headerReady(1));
    await until("return document.querySelectorAll('.quote-preview').length", (count) => count === 2);
    const bounds = await script(`return [...document.querySelectorAll('.quote-preview')].map(el => {
      const rect = el.getBoundingClientRect(); return {right:rect.right, width:innerWidth}; });`);
    assert.ok(
      bounds.every((rect) => rect.right <= rect.width),
      "quote previews must fit narrow windows",
    );
    await resize(1200, 1000);
    await script("document.querySelector('[data-message-id=link-reply] .quote-preview').click(); return true");
    await until("return document.querySelector('.quote-target')?.dataset.messageId", (id) => id === "link-original");
    await script("document.querySelector('button[aria-label=\"Settings\"]').click(); return true");
    const clickSettingsTab = (name) =>
      script(
        `[...document.querySelectorAll('dialog.settings-dialog [role="tab"]')].find(tab => tab.textContent.trim().startsWith(${JSON.stringify(name)})).click(); return true`,
      );
    const masterToggle = 'document.querySelector(\'.desktop-preferences [role="switch"][aria-label="Message notifications"]\')';
    await until(`return ${masterToggle} && !${masterToggle}.disabled`, Boolean);
    assert.equal(
      await script("return [...document.querySelectorAll('.desktop-preferences button')].some(button => button.textContent.trim() === 'Preview')"),
      false,
    );
    await until("return Boolean(document.querySelector('.desktop-update-settings'))", Boolean);
    assert.equal(await script("return getComputedStyle(document.querySelector('.desktop-update-settings')).borderBottomWidth"), "0px");
    await clickSettingsTab("Accounts");
    const accountToggle = "document.querySelector('.account-settings .setting [role=\"switch\"]')";
    await until(`return ${accountToggle} && !${accountToggle}.disabled`, Boolean);
    assert.equal(await script(`return ${accountToggle}.getAttribute('aria-checked') === 'true'`), true);
    const accountScope = { connectionId: connection.id, serverId: "interface-fixture", accountId: "fixture" };
    for (const enabled of [false, true]) {
      await script(`${accountToggle}.click(); return true`);
      await until(`return ${accountToggle}.disabled`, (value) => !value);
      assert.equal((await invoke("notifications_account_settings", accountScope)).enabled, enabled);
    }
    await clickSettingsTab("General");
    await until(`return ${masterToggle} && !${masterToggle}.disabled`, Boolean);
    await script(`${masterToggle}.click(); return true`);
    await until(`return ${masterToggle}.disabled`, (value) => !value);
    await clickSettingsTab("Accounts");
    await until("return document.querySelector('.account-settings')?.innerText.includes('Desktop notifications are turned off.')", Boolean);
    assert.equal(await script(`return ${accountToggle}.getAttribute('aria-checked') === 'true'`), true, "the master switch must preserve account preferences");
    await click("Turn on in General");
    await until(`return ${masterToggle} && !${masterToggle}.disabled`, Boolean);
    await script(`${masterToggle}.click(); return true`);
    await until(`return ${masterToggle}.disabled`, (value) => !value);
    await clickSettingsTab("Accounts");
    await until(
      "return document.querySelector('.account-settings') && !document.querySelector('.account-settings').innerText.includes('Desktop notifications are turned off.')",
      Boolean,
    );
    await clickSettingsTab("Hubs");
    await click("Switch hub");
    await until("return document.body.innerText", (text) => text.includes("Welcome to AgentWechat"));
    await click("Desktop settings");
    await until("return document.body.innerText", (text) => text.includes("Interface fixture hub"));
    let graphicHeight;
    for (const width of [900, 1200]) {
      await resize(width, 650);
      const layout = await script(`const panel = document.querySelector('.onboarding-main');
        panel.scrollTop = panel.scrollHeight;
        const scrollable = panel.scrollHeight > panel.clientHeight && panel.scrollTop > 0;
        // Back sits above the heading, so returning to the top must bring it into view.
        panel.scrollTop = 0;
        const rect = panel.querySelector('.step-back').getBoundingClientRect();
        return { scrollable, top: rect.top, bottom: rect.bottom, height: innerHeight, graphic: document.querySelector('.app-illustration').getBoundingClientRect().height };`);
      assert.ok(layout.scrollable, "long settings must scroll inside their panel");
      assert.ok(layout.top >= 0 && layout.bottom <= layout.height, "Back must be reachable");
      if (graphicHeight !== undefined) assert.ok(Math.abs(layout.graphic - graphicHeight) < 1, "illustration size must follow height, not width");
      graphicHeight = layout.graphic;
    }
    await script(
      "[...document.querySelectorAll('.setting')].find(row => row.textContent.includes('Interface fixture hub')).querySelector('button').click(); return true",
    );
    await until("return document.body.innerText", (text) => !text.includes("Interface fixture hub"));
    await click("Back");
    await until(
      "return [...document.querySelectorAll('.desktop-choices button')].map(b => b.textContent)",
      (labels) => labels.length > 0 && !labels.some((label) => label.includes("Interface fixture hub")),
    );
    await click("Connect to another hub");
    assert.equal(await script("return Boolean(document.querySelector('.desktop-certificate'))"), false);
    const borders = await script(
      "const input = document.querySelector('input[type=url]'); return {width:getComputedStyle(input).borderTopWidth,background:getComputedStyle(input).backgroundColor}",
    );
    assert.equal(borders.width, "1px");
    assert.notEqual(borders.background, "rgba(0, 0, 0, 0)");
    await script(
      "const input=document.querySelector('input[type=url]'); Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(input,'https://hub.example'); input.dispatchEvent(new Event('input',{bubbles:true})); return true",
    );
    await until("return Boolean(document.querySelector('.desktop-certificate:not([open])'))", Boolean);
    await click("Back");
    await invoke("desktop_select", { id: "local" });
    await reloadPage(script, until);
    await until("return document.body.innerText", (text) => text.includes("Add WeChat account"));
    await browserNavigationAcceptance("http://127.0.0.1:" + backend.address().port);
    console.log(
      "Native interface: cached avatars survive reload and remain visible in mobile direct/group headers, forgotten hubs refresh, settings scroll and certificate fields stay optional",
    );
  } finally {
    if (connection) await invoke("desktop_forget", { id: connection.id }).catch(() => {});
    backend.closeAllConnections();
    await new Promise((resolve) => backend.close(resolve));
  }
}
