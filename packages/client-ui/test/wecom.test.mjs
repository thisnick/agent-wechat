import test from "node:test";
import assert from "node:assert/strict";
import { isWeComContact, isWeComContactId, isWeComGroupId, preferredOpenImLangId, safeOpenImActionHref, weComCompanyName } from "../src/wecom.ts";

test("WeCom contact and group ID detection covers @openim, @kefu.openim, and @im.chatroom", () => {
  assert.equal(isWeComContactId("sim_wecom@openim"), true);
  assert.equal(isWeComContactId("support@kefu.openim"), true);
  assert.equal(isWeComContactId("sim_mei"), false);
  assert.equal(isWeComContactId("room@chatroom"), false);
  assert.equal(isWeComGroupId("room@im.chatroom"), true);
  assert.equal(isWeComGroupId("room@chatroom"), false);
  assert.equal(
    isWeComContact({ id: "plain", classification: { category: "openim", namespace: "openim", businessType: null, businessKind: null, openIm: null } }),
    true,
  );
  assert.equal(isWeComContact({ id: "sim_mei" }), false);
});

test("preferredOpenImLangId follows Rust openim_resource::language_id (1=zh_CN, 2=zh_TW, 3=other)", () => {
  assert.equal(preferredOpenImLangId("zh-CN"), 1);
  assert.equal(preferredOpenImLangId("zh_CN"), 1);
  assert.equal(preferredOpenImLangId("zh-TW"), 2);
  assert.equal(preferredOpenImLangId("zh-HK"), 2);
  assert.equal(preferredOpenImLangId("en"), 3);
  assert.equal(preferredOpenImLangId("en-US"), 3);
});

test("weComCompanyName prefers matching locale, falls back to zh_CN (1), then first wording, then fallback", () => {
  const openIm = {
    appId: "app",
    wordingId: "w",
    wordings: [
      { languageId: 1, text: "Acme 中文" },
      { languageId: 3, text: "Acme Corp" },
    ],
    applications: [],
    customInfo: [],
    channelsUsername: null,
  };
  assert.equal(weComCompanyName(openIm, "en", "WeCom"), "Acme Corp");
  assert.equal(weComCompanyName(openIm, "zh-CN", "WeCom"), "Acme 中文");
  assert.equal(weComCompanyName({ ...openIm, wordings: [{ languageId: 1, text: "Acme 中文" }] }, "en", "WeCom"), "Acme 中文");
  assert.equal(weComCompanyName({ ...openIm, wordings: [] }, "en", "WeCom"), "WeCom");
  assert.equal(weComCompanyName(null, "en", "WeCom"), "WeCom");
});

test("safeOpenImActionHref permits only http(s), mailto, and tel actions and rejects unsafe schemes", () => {
  assert.deepEqual(safeOpenImActionHref({ type: 1, url: "https://acme.example/about", tel: null, mailTo: null, name: null, pagePath: null }), {
    href: "https://acme.example/about",
    external: true,
  });
  assert.deepEqual(safeOpenImActionHref({ type: 3, url: null, tel: null, mailTo: "lin@acme.example", name: null, pagePath: null }), {
    href: "mailto:lin@acme.example",
    external: false,
  });
  assert.deepEqual(safeOpenImActionHref({ type: 2, url: null, tel: "+1 (555) 010-2000", mailTo: null, name: null, pagePath: null }), {
    href: "tel:+15550102000",
    external: false,
  });
  assert.equal(safeOpenImActionHref({ type: 1, url: "javascript:alert(1)", tel: null, mailTo: null, name: null, pagePath: null }), null);
  assert.equal(safeOpenImActionHref({ type: 1, url: "data:text/html,hi", tel: null, mailTo: null, name: null, pagePath: null }), null);
  assert.equal(safeOpenImActionHref({ type: 3, url: null, tel: null, mailTo: "bad email\n@example", name: null, pagePath: null }), null);
});
