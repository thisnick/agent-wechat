import assert from "node:assert/strict";
import test from "node:test";
import { channelsVideoSourceLine, channelsVideoTitle, formatChannelsDuration } from "../src/channels-card-helpers.ts";

test("formatChannelsDuration formats positive durations as m:ss and hides invalid values", () => {
  assert.equal(formatChannelsDuration(undefined), undefined);
  assert.equal(formatChannelsDuration(null), undefined);
  assert.equal(formatChannelsDuration(0), undefined);
  assert.equal(formatChannelsDuration(-5), undefined);
  assert.equal(formatChannelsDuration(0.4), undefined);
  assert.equal(formatChannelsDuration(9), "0:09");
  assert.equal(formatChannelsDuration(96), "1:36");
  assert.equal(formatChannelsDuration(96.8), "1:36");
  assert.equal(formatChannelsDuration(3661), "61:01");
});

test("channelsVideoTitle prefers trimmed title, then publisher, then fallback", () => {
  assert.equal(channelsVideoTitle("  Coastal Fog  ", "Field Notes", "WeChat Channels"), "Coastal Fog");
  assert.equal(channelsVideoTitle("   ", "Field Notes", "WeChat Channels"), "Field Notes");
  assert.equal(channelsVideoTitle("", " ", "WeChat Channels"), "WeChat Channels");
  assert.equal(channelsVideoTitle(null, undefined, "WeChat Channels"), "WeChat Channels");
});

test("channelsVideoSourceLine puts duration in footer only when non-playable", () => {
  assert.equal(channelsVideoSourceLine("WeChat Channels", "Studio", "1:36", true), "WeChat Channels · Studio");
  assert.equal(channelsVideoSourceLine("WeChat Channels", "Studio", "1:36", false), "WeChat Channels · Studio · 1:36");
  assert.equal(channelsVideoSourceLine("WeChat Channels", null, "1:36", false), "WeChat Channels · 1:36");
  assert.equal(channelsVideoSourceLine("WeChat Channels", "  ", undefined, false), "WeChat Channels");
});
