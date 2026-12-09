#!/usr/bin/env python3
"""Protect cache reuse across releases and invalidation for dependency changes."""
import json
from pathlib import Path
import re
import runpy
import tempfile
import unittest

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
        self.assertEqual(len(blocks), 1)
        self.assertIn(f"key-prefix: {self.PRODUCER_PREFIX}", blocks[0])
        self.assertIn("shared-key: true", blocks[0])
        self.assertIn(
            "save-if: ${{ github.event_name != 'pull_request' && matrix.suite == 'test' }}",
            blocks[0],
        )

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
            r" && steps\.native-executable\.outputs\.cache-hit != 'true'\n"
            r"\s+uses:\s*actions/cache/save@v6",
        )

        ui = self.read_workflow("ui-screenshots.yml")
        saves = re.findall(r"if:\s*([^\n]+)\n\s+uses:\s*actions/cache/save@v6", ui)
        self.assertEqual(len(saves), 1)
        self.assertIn("github.event_name != 'pull_request'", saves[0])


if __name__ == "__main__":
    unittest.main()
