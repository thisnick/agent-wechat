#!/usr/bin/env node
// Guard the Changesets release workflow against stale pushes that race with a Version Packages merge.
import { appendFile } from "node:fs/promises";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { releaseRepository } from "../../packages/cli/scripts/native-runtime.mjs";

const REPO_PATTERN = /^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/;
const SHA_PATTERN = /^[a-f0-9]{40}$/;
const BRANCH_PATTERN = /^[A-Za-z0-9._/-]+$/;
const COMPARE_STATUSES = new Set(["ahead", "behind", "diverged", "identical"]);

function validateBranch(branch, label) {
  if (!branch || !BRANCH_PATTERN.test(branch) || branch.startsWith("/") || branch.endsWith("/") || branch.includes("..") || branch.includes("//")) {
    throw new Error(`Invalid ${label} branch: ${branch}`);
  }
}

function validateInputs({ repository, branch, sourceCommit, token }) {
  if (!REPO_PATTERN.test(repository ?? "")) throw new Error("A repository in owner/name form is required");
  validateBranch(branch, "base");
  if (!SHA_PATTERN.test(sourceCommit ?? "")) throw new Error("A full source commit is required");
  if (!token) throw new Error("A GitHub token is required");
}

function githubRequest(repository, path, { token, fetchImpl = fetch, method = "GET", body } = {}) {
  const headers = {
    Accept: "application/vnd.github+json",
    Authorization: `Bearer ${token}`,
    "X-GitHub-Api-Version": "2022-11-28",
  };
  if (body !== undefined) headers["Content-Type"] = "application/json";
  return fetchImpl(`https://api.github.com/repos/${repository}/${path}`, {
    method,
    headers,
    ...(body !== undefined ? { body: JSON.stringify(body) } : {}),
    redirect: "error",
    signal: AbortSignal.timeout(10000),
  });
}

export async function isCurrentBranchHead({
  repository = process.env.GITHUB_REPOSITORY || releaseRepository,
  branch = "main",
  sourceCommit = process.env.GITHUB_SHA,
  token = process.env.GH_TOKEN,
  fetchImpl = fetch,
} = {}) {
  validateInputs({ repository, branch, sourceCommit, token });
  const response = await githubRequest(repository, `git/ref/heads/${branch}`, { token, fetchImpl });
  if (response.status !== 200) throw new Error(`Cannot read refs/heads/${branch} (HTTP ${response.status})`);
  const payload = await response.json();
  const object = payload?.object;
  if (object?.type !== "commit" || !SHA_PATTERN.test(object?.sha ?? "")) {
    throw new Error(`Invalid refs/heads/${branch} response`);
  }
  if (object.sha === sourceCommit) {
    return { current: true, headCommit: object.sha, sourceCommit, status: "identical" };
  }
  // Distinguish main moving past this commit from read lag returning an older ancestor.
  const compareResponse = await githubRequest(repository, `compare/${sourceCommit}...${object.sha}`, { token, fetchImpl });
  if (compareResponse.status !== 200) {
    throw new Error(`Cannot compare ${sourceCommit}..${object.sha} (HTTP ${compareResponse.status})`);
  }
  const compare = await compareResponse.json();
  if (!COMPARE_STATUSES.has(compare?.status)) {
    throw new Error(`Invalid compare response for refs/heads/${branch}`);
  }
  const current = compare.status === "behind" || compare.status === "identical";
  return { current, headCommit: object.sha, sourceCommit, status: compare.status };
}

async function deleteBranchIfPresent({ repository, versionBranch, token, fetchImpl }) {
  const response = await githubRequest(repository, `git/refs/heads/${versionBranch}`, {
    token,
    fetchImpl,
    method: "DELETE",
  });
  if (response.status === 204) return true;
  if (response.status === 404) return false;
  if (response.status === 422) {
    const check = await githubRequest(repository, `git/ref/heads/${versionBranch}`, { token, fetchImpl });
    if (check.status === 404) return false;
  }
  throw new Error(`Cannot delete refs/heads/${versionBranch} (HTTP ${response.status})`);
}

export async function closeStaleReleasePrs({
  repository = process.env.GITHUB_REPOSITORY || releaseRepository,
  branch = "main",
  versionBranch = `changeset-release/${branch}`,
  sourceCommit = process.env.GITHUB_SHA,
  token = process.env.GH_TOKEN,
  fetchImpl = fetch,
} = {}) {
  validateBranch(versionBranch, "release");
  const head = await isCurrentBranchHead({ repository, branch, sourceCommit, token, fetchImpl });
  if (!head.current) return { ...head, closed: [], deletedBranch: false };

  const owner = repository.split("/")[0];
  const query = new URLSearchParams({
    state: "open",
    base: branch,
    head: `${owner}:${versionBranch}`,
    per_page: "100",
  });
  const response = await githubRequest(repository, `pulls?${query}`, { token, fetchImpl });
  if (response.status !== 200) throw new Error(`Cannot list open release PRs (HTTP ${response.status})`);
  const pulls = await response.json();
  if (!Array.isArray(pulls) || pulls.length >= 100) throw new Error("Cannot establish open release PRs");

  const matching = pulls.filter(
    (pr) =>
      pr?.state === "open" &&
      Number.isInteger(pr.number) &&
      pr.number > 0 &&
      pr.base?.ref === branch &&
      pr.base?.repo?.full_name === repository &&
      pr.head?.ref === versionBranch &&
      pr.head?.repo?.full_name === repository,
  );
  if (matching.length === 0) return { ...head, closed: [], deletedBranch: false };

  const closed = [];
  for (const pr of matching) {
    const closeResponse = await githubRequest(repository, `pulls/${pr.number}`, {
      token,
      fetchImpl,
      method: "PATCH",
      body: { state: "closed" },
    });
    if (closeResponse.status !== 200) throw new Error(`Cannot close stale release PR #${pr.number} (HTTP ${closeResponse.status})`);
    const commentResponse = await githubRequest(repository, `issues/${pr.number}/comments`, {
      token,
      fetchImpl,
      method: "POST",
      body: { body: `Closing because \`${branch}\` (${sourceCommit.slice(0, 9)}) has no pending changesets.` },
    });
    if (commentResponse.status !== 201) throw new Error(`Cannot comment on stale release PR #${pr.number} (HTTP ${commentResponse.status})`);
    closed.push(pr.number);
  }

  const deletedBranch = await deleteBranchIfPresent({ repository, versionBranch, token, fetchImpl });
  return { ...head, closed, deletedBranch };
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) {
  const command = process.argv[2];
  if (command === "check") {
    const result = await isCurrentBranchHead();
    if (!process.env.GITHUB_OUTPUT) throw new Error("GITHUB_OUTPUT is required for check");
    await appendFile(process.env.GITHUB_OUTPUT, `current=${result.current}\n`);
    console.log(JSON.stringify(result));
  } else if (command === "cleanup") {
    const result = await closeStaleReleasePrs();
    console.log(JSON.stringify(result));
  } else {
    console.error("Usage: node scripts/release/pr-guard.mjs check|cleanup");
    process.exitCode = 2;
  }
}
