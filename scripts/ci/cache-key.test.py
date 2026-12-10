#!/usr/bin/env python3
"""Protect cache reuse across releases and invalidation for dependency changes."""
import json
from pathlib import Path
import re
import runpy
import tempfile
import unittest

try:
    import yaml
except ImportError:  # pragma: no cover - optional outside Ubuntu CI runners
    yaml = None

REPO_ROOT = Path(__file__).resolve().parents[2]
cache_digest = runpy.run_path(str(Path(__file__).with_name("cache-key.py")))["cache_digest"]


class CacheIdentityTest(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.manifest = self.write("packages/native-client-rust/Cargo.toml", '''
[workspace.package]
version = "1.0.0-beta.8"
[workspace.dependencies]
serde = "1"
''')
        self.lock = self.write("packages/native-client-rust/Cargo.lock", '''
version = 4
[[package]]
name = "wx"
version = "1.0.0-beta.8"
dependencies = ["serde"]
[[package]]
name = "serde"
version = "1.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "fixture"
''')
        self.write("packages/native-client-rust/crates/wx/Cargo.toml", '''
[package]
name = "wx"
version.workspace = true
[dependencies]
serde.workspace = true
''')
        self.desktop_manifest = self.write("packages/desktop/src-tauri/Cargo.toml", '''
[package]
name = "agent-wechat-desktop"
version = "1.0.0-beta.8"
[workspace]
[dependencies]
tauri = "2"
wx = { path = "../../native-client-rust/crates/wx", version = "=1.0.0-beta.8" }
''')
        self.desktop_lock = self.write("packages/desktop/src-tauri/Cargo.lock", '''
version = 4
[[package]]
name = "agent-wechat-desktop"
version = "1.0.0-beta.8"
dependencies = ["tauri", "wx"]
[[package]]
name = "wx"
version = "1.0.0-beta.8"
dependencies = ["serde"]
[[package]]
name = "tauri"
version = "2.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "desktop-fixture"
[[package]]
name = "serde"
version = "1.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "fixture"
''')
        self.write("package.json", '{"name":"workspace","version":"1.0.0"}')
        self.package = self.write("packages/cli/package.json", '{"name":"cli","version":"1.0.0","engines":{"node":">=24"}}')
        self.write("pnpm-lock.yaml", 'lockfileVersion: "9.0"\n')

    def write(self, name, content):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8")
        return path

    def test_workspace_release_reuses_rust_dependencies(self):
        before = cache_digest(self.root, "rust")
        for path in [self.manifest, self.lock]:
            path.write_text(path.read_text().replace("1.0.0-beta.8", "1.0.0-beta.9"))
        self.assertEqual(before, cache_digest(self.root, "rust"))

    def test_path_dependency_release_version_bump_reuses_rust_dependencies(self):
        self.manifest.write_text(
            self.manifest.read_text()
            + 'shared = { path = "crates/shared", version = "=1.0.0-beta.8" }\n'
        )
        member = self.write("packages/native-client-rust/crates/wx/Cargo.toml", '''
[package]
name = "wx"
version = "1.0.0-beta.8"
[dependencies]
serde.workspace = true
wechat-media = { path = "../wechat-media", version = "=1.0.0-beta.8" }
[target.'cfg(not(target_arch = "wasm32"))'.dependencies]
wechat-platform = { path = "../wechat-platform", version = "=1.0.0-beta.8" }
''')
        before = cache_digest(self.root, "rust")
        for path in [self.manifest, self.lock, member]:
            path.write_text(path.read_text().replace("1.0.0-beta.8", "1.0.0-beta.9"))
        self.assertEqual(before, cache_digest(self.root, "rust"))
        # External (non-path) dependency version changes still invalidate the cache.
        self.manifest.write_text(self.manifest.read_text().replace('serde = "1"', 'serde = "2"'))
        self.assertNotEqual(before, cache_digest(self.root, "rust"))

    def test_locked_dependency_upgrade_invalidates_rust_cache(self):
        before = cache_digest(self.root, "rust")
        self.lock.write_text(self.lock.read_text().replace('version = "1.0.0"', 'version = "1.0.1"'))
        self.assertNotEqual(before, cache_digest(self.root, "rust"))

    def test_source_edits_reuse_compiled_dependencies(self):
        before = cache_digest(self.root, "rust")
        self.write("packages/native-client-rust/crates/wx/src/main.rs", 'fn main() { println!("changed"); }\n')
        self.assertEqual(before, cache_digest(self.root, "rust"))

    def test_rust_features_and_build_flags_invalidate_cache(self):
        before = cache_digest(self.root, "rust")
        self.manifest.write_text(self.manifest.read_text().replace('serde = "1"', 'serde = { version = "1", features = ["derive"] }'))
        changed = cache_digest(self.root, "rust")
        self.assertNotEqual(before, changed)
        self.write(".cargo/config.toml", '[build]\nrustflags = ["-C", "target-cpu=native"]\n')
        self.assertNotEqual(changed, cache_digest(self.root, "rust"))

    def test_package_release_reuses_installed_node_dependencies(self):
        before = cache_digest(self.root, "pnpm")
        package = json.loads(self.package.read_text())
        package["version"] = "1.1.0"
        self.package.write_text(json.dumps(package))
        self.assertEqual(before, cache_digest(self.root, "pnpm"))

    def test_node_dependency_and_install_policy_changes_invalidate_cache(self):
        before = cache_digest(self.root, "pnpm")
        self.write("pnpm-lock.yaml", 'lockfileVersion: "9.0"\npackages: {}\n')
        changed = cache_digest(self.root, "pnpm")
        self.assertNotEqual(before, changed)
        self.write(".npmrc", "ignore-scripts=true\n")
        self.assertNotEqual(changed, cache_digest(self.root, "pnpm"))

    def test_desktop_release_reuses_dependencies_across_version_bumps(self):
        before = cache_digest(self.root, "desktop")
        for path in [self.manifest, self.lock, self.desktop_manifest, self.desktop_lock]:
            path.write_text(path.read_text().replace("1.0.0-beta.8", "1.0.0-beta.9"))
        self.assertEqual(before, cache_digest(self.root, "desktop"))
        self.write("packages/desktop/src-tauri/src/main.rs", 'fn main() {}\n')
        self.assertEqual(before, cache_digest(self.root, "desktop"))

    def test_desktop_dependency_and_path_dep_changes_invalidate_cache(self):
        before = cache_digest(self.root, "desktop")
        self.desktop_lock.write_text(
            self.desktop_lock.read_text().replace('version = "2.0.0"', 'version = "2.0.1"')
        )
        after_lock = cache_digest(self.root, "desktop")
        self.assertNotEqual(before, after_lock)
        # Workspace dependency inheritance used by desktop path deps invalidates desktop cache.
        self.manifest.write_text(
            self.manifest.read_text().replace('serde = "1"', 'serde = { version = "1", features = ["derive"] }')
        )
        after_ws = cache_digest(self.root, "desktop")
        self.assertNotEqual(after_lock, after_ws)
        self.write("packages/desktop/src-tauri/.cargo/config.toml", '[build]\njobs = 4\n')
        self.assertNotEqual(after_ws, cache_digest(self.root, "desktop"))

    def test_real_repository_desktop_digest(self):
        digest = cache_digest(REPO_ROOT, "desktop")
        self.assertRegex(digest, r"^[0-9a-f]{64}$")


class WorkflowCacheSharingTest(unittest.TestCase):
    SHARED_PREFIX = (
        "native-ubuntu-24.04-test-${{ steps.rust.outputs.cachekey }}"
        "-opt${{ env.CARGO_PROFILE_DEV_OPT_LEVEL }}"
        "-debug${{ env.CARGO_PROFILE_DEV_DEBUG }}-${{ env.CARGO_PROFILE_TEST_DEBUG }}-simtrue"
    )
    PRODUCER_PREFIX = (
        "native-${{ matrix.runner }}-test-${{ steps.rust.outputs.cachekey }}"
        "-opt${{ env.CARGO_PROFILE_DEV_OPT_LEVEL }}"
        "-debug${{ env.CARGO_PROFILE_DEV_DEBUG }}-${{ env.CARGO_PROFILE_TEST_DEBUG }}"
        "-sim${{ env.SIMULATOR_CHECKS }}"
    )

    def read_workflow(self, name):
        return (REPO_ROOT / ".github/workflows" / name).read_text(encoding="utf-8")

    def rust_cache_blocks(self, text):
        return re.findall(
            r"uses:\s*\./\.github/actions/rust-cache\n"
            r"(?:\s+(?!with:)(?!-\s)\S[^\n]*\n)*"
            r"\s+with:\n((?:(?:\s+#[^\n]*|\s+(?!-\s)\S[^\n]*)\n)+)",
            text,
        )

    def test_linux_x64_rust_consumers_share_native_test_cache(self):
        native = self.read_workflow("native-client.yml")
        for setting in (
            "CARGO_PROFILE_DEV_OPT_LEVEL: 1",
            "CARGO_PROFILE_DEV_DEBUG: 0",
            "CARGO_PROFILE_DEV_LTO: 'off'",
            "CARGO_PROFILE_TEST_DEBUG: 0",
        ):
            self.assertIn(setting, native)
        blocks = self.rust_cache_blocks(native)
        self.assertEqual(len(blocks), 2)
        self.assertIn(f"key-prefix: {self.PRODUCER_PREFIX}", blocks[0])
        self.assertIn("shared-key: true", blocks[0])
        self.assertIn(
            "save-if: ${{ github.event_name != 'pull_request' && matrix.suite == 'test'"
            " && runner.arch == 'X64' && env.SIMULATOR_CHECKS == 'true' }}",
            blocks[0],
        )
        # ts-smoke fast path reuses the shared native test cache read-only.
        self.assertIn(f"key-prefix: {self.SHARED_PREFIX}", blocks[1])
        self.assertIn("shared-key: true", blocks[1])
        self.assertIn("save-if: false", blocks[1])

        for name, expected_uses in [
            ("soak.yml", 1),
            ("interfaces.yml", 1),
            ("ui-screenshots.yml", 1),
            ("rust-crates.yml", 2),
        ]:
            text = self.read_workflow(name)
            for setting in (
                "CARGO_PROFILE_DEV_OPT_LEVEL: 1",
                "CARGO_PROFILE_DEV_DEBUG: 0",
                "CARGO_PROFILE_DEV_LTO: 'off'",
                "CARGO_PROFILE_TEST_DEBUG: 0",
            ):
                self.assertIn(setting, text, f"{name} missing {setting}")
            consumer_blocks = self.rust_cache_blocks(text)
            self.assertEqual(len(consumer_blocks), expected_uses, name)
            for block in consumer_blocks:
                self.assertIn(f"key-prefix: {self.SHARED_PREFIX}", block, name)
                self.assertIn("shared-key: true", block, name)
                self.assertIn("save-if: false", block, name)

    def test_pr_runs_do_not_save_per_pr_executable_caches(self):
        portable = self.read_workflow("native-portable.yml")
        self.assertRegex(
            portable,
            r"id:\s*native-executable\n\s+uses:\s*actions/cache/restore@v6",
        )
        self.assertRegex(
            portable,
            r"if:\s*runner\.os == 'Windows' && github\.event_name != 'pull_request'"
            r" && matrix\.target != 'aarch64-pc-windows-msvc'"
            r" && steps\.native-executable\.outputs\.cache-hit != 'true'\n"
            r"\s+uses:\s*actions/cache/save@v6",
        )

        ui = self.read_workflow("ui-screenshots.yml")
        saves = re.findall(r"if:\s*([^\n]+)\n\s+uses:\s*actions/cache/save@v6", ui)
        self.assertEqual(len(saves), 1)
        self.assertIn("github.event_name != 'pull_request'", saves[0])

    def test_audio_fixture_saves_on_miss_and_release_targets_skip_cache_writes(self):
        native = self.read_workflow("native-client.yml")
        self.assertNotIn("actions/cache@v6", native)
        self.assertRegex(
            native,
            r"name:\s*Save the audio fixture image\n"
            r"\s+if:\s*matrix\.suite == 'test' && runner\.arch == 'X64'"
            r" && steps\.audio-fixture-cache\.outputs\.cache-hit != 'true'\n"
            r"\s+uses:\s*actions/cache/save@v6",
        )
        self.assertNotIn('if [ "$GITHUB_EVENT_NAME" != pull_request ]; then', native)
        self.assertRegex(
            native,
            r"name:\s*Save pinned image decoder runtime\n"
            r"\s+if:\s*matrix\.suite == 'test' && runner\.arch == 'X64'"
            r" && steps\.ffmpeg-cache\.outputs\.cache-hit != 'true'\n"
            r"\s+uses:\s*actions/cache/save@v6",
        )
        self.assertIn(
            "save: ${{ github.ref == 'refs/heads/main' && matrix.suite == 'test' && runner.arch == 'X64' }}",
            native,
        )

        # Release-only workflows never export BuildKit caches to GitHub Actions.
        for wf_name in ("native-release.yml", "native-image.yml"):
            self.assertNotIn("cache-to:", self.read_workflow(wf_name), wf_name)

        # Desktop uses pruned desktop-v4 via ./.github/actions/rust-cache and
        # skips all cache writes on release-only ARM64 targets.
        desktop = self.read_workflow("desktop.yml")
        self.assertNotIn("desktop-v3-", desktop)
        self.assertIn("python scripts/ci/cache-key.py desktop --github-output", desktop)
        self.assertIn("key-prefix: desktop-v4-", desktop)
        self.assertIn("lockfile-hash: ${{ steps.cache-key.outputs.desktop }}", desktop)
        self.assertIn(
            "save-if: ${{ github.event_name != 'pull_request' && !inputs.release"
            " && matrix.platform != 'windows-arm64' && matrix.platform != 'linux-arm64' }}",
            desktop,
        )
        self.assertIn(
            "cache: ${{ matrix.platform != 'windows-arm64' && matrix.platform != 'linux-arm64' && 'pnpm' || '' }}",
            desktop,
        )
        self.assertIn(
            "save: ${{ github.ref == 'refs/heads/main' && !inputs.release && matrix.platform != 'linux-arm64' }}",
            desktop,
        )
        self.assertIn("python scripts/ci/prune-cargo-target.py packages/desktop/src-tauri/target ${{ matrix.target }}", desktop)

        if yaml is not None:
            dd = yaml.safe_load(desktop)
            build_steps = dd["jobs"]["build-macos-arm64"]["steps"]
            self.assertIn("prune-cargo-target.py", str(build_steps[-1].get("run", "")))
            self.assertEqual(build_steps[-1].get("if"), "${{ !cancelled() }}")

            pd = yaml.safe_load(self.read_workflow("native-portable.yml"))
            pt_cache = next(
                s for s in pd["jobs"]["platform-tests"]["steps"]
                if s.get("uses") == "./.github/actions/rust-cache"
            )
            self.assertIs(pt_cache["with"]["save-if"], False)
            build_cache = next(
                s for s in pd["jobs"]["build"]["steps"]
                if s.get("uses") == "./.github/actions/rust-cache"
            )
            self.assertIn("matrix.target != 'aarch64-pc-windows-msvc'", str(build_cache["with"]["save-if"]))
            pnpm_save = next(
                s for s in pd["jobs"]["build"]["steps"]
                if s.get("name") == "Restore and save node_modules cache"
            )
            self.assertIn("matrix.target != 'aarch64-pc-windows-msvc'", str(pnpm_save.get("if", "")))

        for name in ("native-dist-linux.yml", "native-dist-windows.yml", "native-dist-macos.yml"):
            text = self.read_workflow(name)
            self.assertIn("scripts/ci/prune-cargo-target*.py", text, name)
            self.assertIn(".github/actions/rust-cache/**", text, name)

    def test_distribution_split_workflows_and_yaml_validity(self):
        workflows = REPO_ROOT / ".github/workflows"
        self.assertFalse((workflows / "native-distribution.yml").exists())
        expected = [
            "openclaw-smoke.yml",
            "native-dist-linux.yml",
            "native-dist-windows.yml",
            "native-dist-macos.yml",
        ]
        for name in expected:
            self.assertTrue((workflows / name).is_file(), f"missing {name}")

        ci = self.read_workflow("ci.yml")
        self.assertNotIn("native-distribution.yml", ci)
        for name in expected:
            self.assertIn(f".github/workflows/{name}", ci)

        if yaml is not None:
            for path in sorted(workflows.glob("*.yml")):
                data = yaml.safe_load(path.read_text(encoding="utf-8"))
                self.assertIsInstance(data, dict, str(path))
                self.assertIn("jobs", data, str(path))
            for path in sorted((REPO_ROOT / ".github/actions").glob("*/action.yml")):
                data = yaml.safe_load(path.read_text(encoding="utf-8"))
                self.assertIsInstance(data, dict, str(path))

    def test_distribution_workflows_narrow_ci_scripts_and_negate_tests_safely(self):
        for name in (
            "native-dist-linux.yml",
            "native-dist-windows.yml",
            "native-dist-macos.yml",
            "openclaw-smoke.yml",
        ):
            text = self.read_workflow(name)
            self.assertNotIn("scripts/ci/**", text, name)

        for name in ("native-dist-linux.yml", "native-dist-windows.yml", "native-dist-macos.yml"):
            text = self.read_workflow(name)
            # dorny/paths-filter@v4 requires some-with-excludes for '!' negations.
            self.assertIn("predicate-quantifier: 'some-with-excludes'", text, name)
            self.assertIn("'!packages/native-client-rust/**/tests/**'", text, name)
            self.assertIn("'!packages/native-client-rust/**/*_tests.rs'", text, name)
            self.assertIn("'!packages/native-client-rust/**/tests.rs'", text, name)
            self.assertIn("'!packages/client-ui/scenes/**'", text, name)
            self.assertIn("'!packages/client-ui/scripts/**'", text, name)
            self.assertIn("'!packages/client-ui/journeys/**'", text, name)
            if yaml is not None:
                data = yaml.safe_load(text)
                on_block = data.get("on") or data.get(True)
                pr_paths = on_block["pull_request"]["paths"]
                if name == "native-dist-linux.yml":
                    self.assertIn("!packages/native-client-rust/**/tests/**", pr_paths)
                else:
                    # Windows and macOS still trigger on test-only PRs to run unit tests.
                    self.assertIn("packages/native-client-rust/**", pr_paths)
                    self.assertNotIn("!packages/native-client-rust/**/tests/**", pr_paths)

    def test_macos_folded_platform_tests_and_windows_parallel_tests(self):
        portable = self.read_workflow("native-portable.yml")
        windows_dist = self.read_workflow("native-dist-windows.yml")
        macos_dist = self.read_workflow("native-dist-macos.yml")

        # macOS platform-tests are folded into build (not in standalone platform-tests).
        if yaml is not None:
            data = yaml.safe_load(portable)
            pt_matrix = str(data["jobs"]["platform-tests"]["strategy"]["matrix"])
            self.assertNotIn("macos-latest", pt_matrix)
            build_steps = data["jobs"]["build"]["steps"]
            self.assertTrue(
                any(
                    step.get("uses") == "dtolnay/rust-toolchain@stable"
                    and "clippy" in str(step.get("with", {}).get("components", ""))
                    for step in build_steps
                )
            )
            self.assertTrue(
                any(
                    step.get("if") == "runner.os == 'macOS'"
                    and "-p wechat-platform -p wechat-media -p wechat-calls -p wechat-audio"
                    in str(step.get("run", ""))
                    for step in build_steps
                )
            )
            self.assertTrue(
                any(
                    step.get("if") == "runner.os == 'macOS'"
                    and "cargo clippy" in str(step.get("run", ""))
                    and "-p wechat-calls -p wechat-audio" in str(step.get("run", ""))
                    for step in build_steps
                )
            )
            wt = data["jobs"]["windows-tests"]
            self.assertEqual(wt["permissions"]["actions"], "read")
            wt_runs = "\n".join(str(s.get("run", "")) for s in wt["steps"])
            self.assertIn("cargo test --locked", wt_runs)
            self.assertNotIn("cargo nextest run", wt_runs)
            for skipped in (
                "--skip retention::tests::",
                "--skip retention::comment_tests::",
                "--skip outgoing_recall::tests::",
                "--skip media::tests::completed_upload_retry_cas_rejects_job_source_and_authorization_races",
            ):
                self.assertIn(skipped, wt_runs)
            self.assertIn("scripts/ci/wait-artifact.mjs", wt_runs)
            self.assertIn("scripts/ci/artifact.mjs restore", wt_runs)
            self.assertIn("scripts/smoke/simulator.mjs", wt_runs)

            # Windows release cache renews on weekly schedule without saving empty target/.
            rust_cache_step = next(
                s for s in build_steps if s.get("uses") == "./.github/actions/rust-cache"
            )
            self.assertIn("github.event_name == 'schedule'", str(rust_cache_step.get("if", "")))
            self.assertIn(
                "inputs.windows_mode == 'release' && steps.native-executable.outputs.cache-hit != 'true'",
                str(rust_cache_step.get("with", {}).get("save-if", "")),
            )
            exe_step = next(s for s in build_steps if s.get("id") == "native-executable")
            self.assertIn("scripts/ci/cache-key.py", str(exe_step.get("with", {}).get("key", "")))
            self.assertIn(
                ".github/actions/rust-cache/**", str(exe_step.get("with", {}).get("key", ""))
            )

            wd = yaml.safe_load(windows_dist)
            self.assertEqual(wd["jobs"]["portable-release"]["with"]["windows_mode"], "release")
            self.assertEqual(wd["jobs"]["portable-tests"]["with"]["windows_mode"], "tests")
            self.assertEqual(wd["jobs"]["portable-tests"]["permissions"]["actions"], "read")
            self.assertEqual(wd["jobs"]["desktop"]["needs"], ["changes", "portable-release"])

            md = yaml.safe_load(macos_dist)
            self.assertEqual(md["jobs"]["portable"]["with"]["platforms"], "macos")
            self.assertEqual(md["jobs"]["desktop"]["with"]["platforms"], "macos-arm64")
        else:
            self.assertIn("--skip retention::tests::", portable)
            self.assertIn("windows_mode: release", windows_dist)
            self.assertIn("windows_mode: tests", windows_dist)

    def test_desktop_platforms_concurrency_and_release_macos_sequencing(self):
        desktop = self.read_workflow("desktop.yml")
        release = self.read_workflow("native-release.yml")
        self.assertIn("${{ inputs.platforms || 'all' }}", desktop)
        self.assertIn("toJSON(inputs.run_format) != 'false'", desktop)
        if yaml is not None:
            dd = yaml.safe_load(desktop)
            self.assertIn("inputs.platforms", dd["concurrency"]["group"])
            for job_id in (
                "build-macos-arm64",
                "build-windows-x64",
                "build-linux-x64",
                "build-windows-arm64",
                "build-linux-arm64",
            ):
                self.assertIn("inputs.platforms", str(dd["jobs"][job_id].get("if", "")))

            rd = yaml.safe_load(release)
            self.assertEqual(rd["jobs"]["portable-macos"]["with"]["platforms"], "macos")
            self.assertEqual(rd["jobs"]["portable-windows"]["with"]["platforms"], "windows")
            self.assertEqual(rd["jobs"]["desktop"]["with"]["platforms"], "non-macos")
            self.assertEqual(rd["jobs"]["desktop"]["with"]["run_format"], True)
            self.assertEqual(
                rd["jobs"]["desktop"]["with"]["native_artifact_jobs"],
                "build, portable-windows / build",
            )
            self.assertEqual(
                rd["jobs"]["desktop-macos"]["needs"],
                ["plan", "reserve-tag", "portable-macos"],
            )
            self.assertEqual(rd["jobs"]["desktop-macos"]["with"]["platforms"], "macos-arm64")
            self.assertEqual(rd["jobs"]["desktop-macos"]["with"]["run_format"], False)
            self.assertEqual(
                rd["jobs"]["desktop-macos"]["with"]["native_artifact_jobs"],
                "portable-macos / build",
            )
            self.assertIn("portable-macos", rd["jobs"]["prepare"]["needs"])
            self.assertIn("portable-windows", rd["jobs"]["prepare"]["needs"])
            self.assertIn("desktop-macos", rd["jobs"]["prepare"]["needs"])

    def test_native_client_ts_smoke_fast_path(self):
        native = self.read_workflow("native-client.yml")
        self.assertIn("ts-smoke:", native)
        self.assertIn("needs.changes.outputs.rust != 'true'", native)
        self.assertIn("needs.changes.outputs.ts_smoke == 'true'", native)
        if yaml is not None:
            nd = yaml.safe_load(native)
            ts_smoke = nd["jobs"]["ts-smoke"]
            runs = "\n".join(str(s.get("run", "")) for s in ts_smoke["steps"])
            self.assertIn("--profile test --locked", runs)
            self.assertIn("scripts/smoke/simulator.mjs", runs)
            self.assertIn("scripts/generate-types.sh --check", runs)
            self.assertIn("pnpm client:smoke", runs)
            self.assertIn("scripts/smoke/calls-api.mjs", runs)

    def test_reusable_workflow_caller_permissions_cover_callees(self):
        if yaml is None:
            self.skipTest("PyYAML not available")
        rank = {"none": 0, "read": 1, "write": 2}
        workflows = {}
        for path in sorted((REPO_ROOT / ".github/workflows").glob("*.yml")):
            workflows[path.name] = yaml.safe_load(path.read_text(encoding="utf-8"))

        def normalize_perms(perms):
            if isinstance(perms, dict):
                return {k: rank[str(v)] for k, v in perms.items()}
            return {}

        def required_perms(wf_name, seen=()):
            if wf_name in seen:
                return {}
            wf = workflows[wf_name]
            wf_perms = normalize_perms(wf.get("permissions"))
            needed = dict(wf_perms)
            for job in (wf.get("jobs") or {}).values():
                job_perms = normalize_perms(job.get("permissions")) or wf_perms
                for scope, level in job_perms.items():
                    needed[scope] = max(needed.get(scope, 0), level)
                uses = str(job.get("uses", ""))
                if uses.startswith("./.github/workflows/"):
                    sub = uses.split("/")[-1]
                    for scope, level in required_perms(sub, seen + (wf_name,)).items():
                        needed[scope] = max(needed.get(scope, 0), level)
            return needed

        for caller_name, wf in workflows.items():
            wf_perms = normalize_perms(wf.get("permissions"))
            for job_id, job in (wf.get("jobs") or {}).items():
                uses = str(job.get("uses", ""))
                if not uses.startswith("./.github/workflows/"):
                    continue
                callee_name = uses.split("/")[-1]
                granted = normalize_perms(job.get("permissions")) or wf_perms
                needed = required_perms(callee_name)
                for scope, req_level in needed.items():
                    if req_level == 0:
                        continue
                    self.assertGreaterEqual(
                        granted.get(scope, 0),
                        req_level,
                        f"{caller_name}:{job_id} calling {callee_name} missing permission {scope}",
                    )


if __name__ == "__main__":
    unittest.main()
