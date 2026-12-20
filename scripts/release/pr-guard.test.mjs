import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { resolve } from "node:path";
import test from "node:test";
import { releaseRepository } from "../../packages/cli/scripts/native-runtime.mjs";
import { closeStaleReleasePrs, isCurrentBranchHead } from "./pr-guard.mjs";

const root = resolve(import.meta.dirname, "../..");
const commitA = "a".repeat(40);
const commitB = "b".repeat(40);
const token = "fixture-token";
const repo = { full_name: releaseRepository };

function openReleasePr(number = 1355, overrides = {}) {
  return {
    number,
    state: "open",
    base: { ref: "main", repo },
    head: { ref: "changeset-release/main", repo },
    ...overrides,
  };
}

test("isCurrentBranchHead reports whether refs/heads/main has moved past the workflow commit", async () => {
  const headResponse = (sha) => Response.json({ ref: "refs/heads/main", object: { type: "commit", sha } });

  const current = await isCurrentBranchHead({
    repository: releaseRepository,
    sourceCommit: commitA,
    token,
    fetchImpl: async (url, init) => {
      assert.equal(url, `https://api.github.com/repos/${releaseRepository}/git/ref/heads/main`);
      assert.equal(init.method, "GET");
      assert.equal(init.headers.Authorization, `Bearer ${token}`);
      return headResponse(commitA);
    },
  });
  assert.deepEqual(current, { current: true, headCommit: commitA, sourceCommit: commitA, status: "identical" });

  for (const [status, expectedCurrent] of [
    ["ahead", false],
    ["diverged", false],
    ["behind", true],
  ]) {
    const result = await isCurrentBranchHead({
      repository: releaseRepository,
      sourceCommit: commitA,
      token,
      fetchImpl: async (url) => {
        if (url.endsWith("/git/ref/heads/main")) return headResponse(commitB);
        assert.equal(url, `https://api.github.com/repos/${releaseRepository}/compare/${commitA}...${commitB}`);
        return Response.json({ status });
      },
    });
    assert.deepEqual(result, { current: expectedCurrent, headCommit: commitB, sourceCommit: commitA, status });
  }
});

test("isCurrentBranchHead rejects invalid inputs and unexpected GitHub responses", async () => {
  await assert.rejects(isCurrentBranchHead({ repository: "bad", sourceCommit: commitA, token }), /owner\/name/);
  await assert.rejects(isCurrentBranchHead({ repository: releaseRepository, branch: "../main", sourceCommit: commitA, token }), /Invalid base branch/);
  await assert.rejects(isCurrentBranchHead({ repository: releaseRepository, sourceCommit: "main", token }), /full source commit/);
  await assert.rejects(isCurrentBranchHead({ repository: releaseRepository, sourceCommit: commitA, token: "" }), /GitHub token/);
  await assert.rejects(
    isCurrentBranchHead({ repository: releaseRepository, sourceCommit: commitA, token, fetchImpl: async () => new Response(null, { status: 500 }) }),
    /HTTP 500/,
  );
  await assert.rejects(
    isCurrentBranchHead({
      repository: releaseRepository,
      sourceCommit: commitA,
      token,
      fetchImpl: async () => Response.json({ object: { type: "tag", sha: commitA } }),
    }),
    /Invalid refs\/heads\/main/,
  );
  await assert.rejects(
    isCurrentBranchHead({
      repository: releaseRepository,
      sourceCommit: commitA,
      token,
      fetchImpl: async (url) => {
        if (url.endsWith("/git/ref/heads/main")) return Response.json({ object: { type: "commit", sha: commitB } });
        return new Response(null, { status: 502 });
      },
    }),
    /HTTP 502/,
  );
  await assert.rejects(
    isCurrentBranchHead({
      repository: releaseRepository,
      sourceCommit: commitA,
      token,
      fetchImpl: async (url) => {
        if (url.endsWith("/git/ref/heads/main")) return Response.json({ object: { type: "commit", sha: commitB } });
        return Response.json({ status: "unknown" });
      },
    }),
    /Invalid compare response/,
  );
});

test("closeStaleReleasePrs does nothing when main has moved past this commit", async () => {
  const calls = [];
  const result = await closeStaleReleasePrs({
    repository: releaseRepository,
    sourceCommit: commitA,
    token,
    fetchImpl: async (url, init) => {
      calls.push(`${init.method} ${url}`);
      if (url.endsWith("/git/ref/heads/main")) return Response.json({ object: { type: "commit", sha: commitB } });
      return Response.json({ status: "ahead" });
    },
  });
  assert.deepEqual(result, { current: false, headCommit: commitB, sourceCommit: commitA, status: "ahead", closed: [], deletedBranch: false });
  assert.equal(calls.length, 2);
});

test("closeStaleReleasePrs closes open same-repo release PRs and deletes the stale branch", async () => {
  const calls = [];
  const result = await closeStaleReleasePrs({
    repository: releaseRepository,
    sourceCommit: commitA,
    token,
    fetchImpl: async (url, init) => {
      calls.push({ method: init.method, url, body: init.body ? JSON.parse(init.body) : undefined });
      if (url.endsWith("/git/ref/heads/main")) return Response.json({ object: { type: "commit", sha: commitA } });
      if (url.includes("/pulls?")) {
        return Response.json([
          openReleasePr(1355),
          openReleasePr(1356, { head: { ref: "changeset-release/main", repo: { full_name: "fork/agent-wechat" } } }),
          openReleasePr(1357, { head: { ref: "feature", repo } }),
          openReleasePr(1358, { base: { ref: "other", repo } }),
          openReleasePr(1359, { state: "closed" }),
        ]);
      }
      if (url.endsWith("/pulls/1355") && init.method === "PATCH") return Response.json({ number: 1355, state: "closed" });
      if (url.endsWith("/issues/1355/comments") && init.method === "POST") return Response.json({ id: 1 }, { status: 201 });
      if (url.endsWith("/git/refs/heads/changeset-release/main") && init.method === "DELETE") return new Response(null, { status: 204 });
      assert.fail(`unexpected request: ${init.method} ${url}`);
    },
  });

  assert.deepEqual(result, {
    current: true,
    headCommit: commitA,
    sourceCommit: commitA,
    status: "identical",
    closed: [1355],
    deletedBranch: true,
  });
  assert.deepEqual(
    calls.map(({ method, url }) => `${method} ${new URL(url).pathname}`),
    [
      `GET /repos/${releaseRepository}/git/ref/heads/main`,
      `GET /repos/${releaseRepository}/pulls`,
      `PATCH /repos/${releaseRepository}/pulls/1355`,
      `POST /repos/${releaseRepository}/issues/1355/comments`,
      `DELETE /repos/${releaseRepository}/git/refs/heads/changeset-release/main`,
    ],
  );
  assert.deepEqual(calls[2].body, { state: "closed" });
  assert.match(calls[3].body.body, /no pending changesets/);
});

test("closeStaleReleasePrs leaves branch deletion alone when no matching open PR exists", async () => {
  const result = await closeStaleReleasePrs({
    repository: releaseRepository,
    sourceCommit: commitA,
    token,
    fetchImpl: async (url) => {
      if (url.endsWith("/git/ref/heads/main")) return Response.json({ object: { type: "commit", sha: commitA } });
      if (url.includes("/pulls?")) return Response.json([]);
      assert.fail(`unexpected request: ${url}`);
    },
  });
  assert.deepEqual(result, { current: true, headCommit: commitA, sourceCommit: commitA, status: "identical", closed: [], deletedBranch: false });
});

test("closeStaleReleasePrs accepts an already-deleted branch on 404 or 422, but rejects other 422 failures", async () => {
  for (const [deleteStatus, refStatus, expectError] of [
    [404, null, false],
    [422, 404, false],
    [422, 200, true],
  ]) {
    const run = () =>
      closeStaleReleasePrs({
        repository: releaseRepository,
        sourceCommit: commitA,
        token,
        fetchImpl: async (url, init) => {
          if (url.endsWith("/git/ref/heads/main")) return Response.json({ object: { type: "commit", sha: commitA } });
          if (url.includes("/pulls?")) return Response.json([openReleasePr(1355)]);
          if (url.endsWith("/pulls/1355")) return Response.json({ number: 1355, state: "closed" });
          if (url.endsWith("/issues/1355/comments")) return Response.json({ id: 1 }, { status: 201 });
          if (url.endsWith("/git/refs/heads/changeset-release/main") && init.method === "DELETE") return new Response(null, { status: deleteStatus });
          if (url.endsWith("/git/ref/heads/changeset-release/main") && init.method === "GET") return new Response(null, { status: refStatus });
          assert.fail(`unexpected request: ${init.method} ${url}`);
        },
      });
    if (expectError) {
      await assert.rejects(run(), /Cannot delete refs\/heads\/changeset-release\/main/);
    } else {
      const result = await run();
      assert.deepEqual(result.closed, [1355]);
      assert.equal(result.deletedBranch, false);
    }
  }
});

test("closeStaleReleasePrs fails on ambiguous PR pages and API failures", async () => {
  await assert.rejects(
    closeStaleReleasePrs({
      repository: releaseRepository,
      sourceCommit: commitA,
      token,
      fetchImpl: async (url) => {
        if (url.endsWith("/git/ref/heads/main")) return Response.json({ object: { type: "commit", sha: commitA } });
        return Response.json(Array.from({ length: 100 }, (_, i) => openReleasePr(i + 1)));
      },
    }),
    /Cannot establish open release PRs/,
  );

  await assert.rejects(
    closeStaleReleasePrs({
      repository: releaseRepository,
      sourceCommit: commitA,
      token,
      fetchImpl: async (url) => {
        if (url.endsWith("/git/ref/heads/main")) return Response.json({ object: { type: "commit", sha: commitA } });
        if (url.includes("/pulls?")) return Response.json([openReleasePr(1355)]);
        return new Response(null, { status: 422 });
      },
    }),
    /Cannot close stale release PR #1355/,
  );
});

test("release.yml cancels superseded runs, guards against stale heads, and cleans up orphaned release PRs", async () => {
  const workflow = await readFile(resolve(root, ".github/workflows/release.yml"), "utf8");
  assert.match(workflow, /concurrency:\n\s+group: \$\{\{ github\.workflow \}\}-\$\{\{ github\.ref \}\}\n\s+cancel-in-progress: true/);
  // Every push to main must start a successor run so skipping a stale SHA can never strand a changeset.
  assert.doesNotMatch(workflow, /^\s+paths(-ignore)?:/m);
  assert.match(workflow, /run: node scripts\/release\/pr-guard\.mjs check/);
  assert.match(workflow, /id: changesets\n\s+if: steps\.head\.outputs\.current == 'true'\n\s+uses: changesets\/action@v1/);
  assert.match(
    workflow,
    /if: steps\.head\.outputs\.current == 'true' && steps\.changesets\.outputs\.hasChangesets == 'false'\n\s+run: node scripts\/release\/pr-guard\.mjs cleanup/,
  );
});
