#!/usr/bin/env python3
"""Verify Cargo target pruning removes installers/sidecars while preserving dependencies."""
from pathlib import Path
import runpy
import tempfile
import unittest

prune_target = runpy.run_path(str(Path(__file__).with_name("prune-cargo-target.py")))["prune_target"]


class PruneCargoTargetTest(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.target = Path(self.temporary.name) / "target"

    def write_bytes(self, rel: str, size: int) -> Path:
        path = self.target / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(b"x" * size)
        return path

    def test_missing_target_directory_is_noop(self):
        result = prune_target(self.target, ["x86_64-unknown-linux-gnu"])
        self.assertEqual(result, {"before_bytes": 0, "after_bytes": 0, "removed": []})

    def test_prunes_installers_sidecars_and_binaries_but_keeps_dependencies(self):
        triple = "x86_64-unknown-linux-gnu"
        kept = [
            self.write_bytes("CACHEDIR.TAG", 64),
            self.write_bytes(".rustc_info.json", 128),
            self.write_bytes(f"{triple}/release/deps/libserde.rlib", 4096),
            self.write_bytes(f"{triple}/release/build/ring-123/out/libring.a", 2048),
            self.write_bytes(f"{triple}/release/.fingerprint/serde/lib", 256),
            self.write_bytes(f"{triple}/debug/deps/libtokio.rlib", 3072),
            self.write_bytes(f"{triple}/debug/build/openssl-sys/out/lib.a", 1024),
            self.write_bytes(f"{triple}/debug/.fingerprint/tokio/lib", 128),
            self.write_bytes("release/deps/libtauri_macros.so", 1024),
            self.write_bytes("debug/deps/libserde_derive.so", 512),
        ]
        removed = [
            self.write_bytes(f"{triple}/release/bundle/deb/AgentWechat.deb", 50000),
            self.write_bytes(f"{triple}/release/bin/wx", 20000),
            self.write_bytes(f"{triple}/release/bin/ffmpeg", 30000),
            self.write_bytes(f"{triple}/release/agent-wechat", 15000),
            self.write_bytes(f"{triple}/release/agent_wechat.pdb", 12000),
            self.write_bytes(f"{triple}/release/resources/icon.png", 4000),
            self.write_bytes(f"{triple}/release/sounds/ring.wav", 3000),
            self.write_bytes(f"{triple}/release/incremental/session/s.bin", 2000),
            self.write_bytes(f"{triple}/debug/incremental/session/d.bin", 2500),
            self.write_bytes(f"{triple}/debug/agent-wechat", 10000),
            self.write_bytes("debug/incremental/host/h.bin", 1500),
        ]

        expected_kept = sum(p.stat().st_size for p in kept)
        expected_removed = sum(p.stat().st_size for p in removed)

        result = prune_target(self.target, [triple])

        self.assertEqual(result["before_bytes"], expected_kept + expected_removed)
        self.assertEqual(result["after_bytes"], expected_kept)
        for path in kept:
            self.assertTrue(path.exists(), f"should keep {path}")
        for path in removed:
            self.assertFalse(path.exists(), f"should remove {path}")

        removed_names = {rel for rel, _ in result["removed"]}
        self.assertIn(f"{triple}/release/bundle", removed_names)
        self.assertIn(f"{triple}/release/bin", removed_names)
        self.assertIn(f"{triple}/release/agent-wechat", removed_names)
        self.assertIn(f"{triple}/release/resources", removed_names)
        self.assertIn(f"{triple}/release/sounds", removed_names)
        self.assertIn("debug/incremental", removed_names)

    def test_handles_windows_and_macos_sidecar_layouts_and_symlinks(self):
        triple = "aarch64-apple-darwin"
        self.write_bytes(f"{triple}/release/deps/libtauri.rlib", 1000)
        self.write_bytes(f"{triple}/release/wx", 5000)
        self.write_bytes(f"{triple}/release/ffmpeg", 8000)
        self.write_bytes(f"{triple}/release/ffprobe", 7000)
        self.write_bytes(f"{triple}/release/bundle/macos/AgentWechat.app/Contents/MacOS/agent-wechat", 9000)
        dangling = self.target / triple / "release" / "dangling-link"
        dangling.symlink_to("/nonexistent/path/for/test")

        result = prune_target(self.target, [triple])

        self.assertTrue((self.target / triple / "release/deps/libtauri.rlib").is_file())
        self.assertFalse((self.target / triple / "release/wx").exists())
        self.assertFalse((self.target / triple / "release/bundle").exists())
        self.assertFalse(dangling.is_symlink())
        self.assertEqual(result["after_bytes"], 1000)

    def test_removes_readonly_directories_and_files(self):
        triple = "x86_64-unknown-linux-gnu"
        ro_file = self.write_bytes(f"{triple}/release/bundle/readonly/data.bin", 512)
        ro_dir = ro_file.parent
        ro_file.chmod(0o444)
        ro_dir.chmod(0o555)
        self.addCleanup(lambda: ro_dir.exists() and ro_dir.chmod(0o755))

        result = prune_target(self.target, [triple])

        self.assertFalse(ro_dir.exists())
        self.assertEqual(result["after_bytes"], 0)


if __name__ == "__main__":
    unittest.main()
