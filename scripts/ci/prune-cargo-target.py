#!/usr/bin/env python3
"""Prune non-dependency Cargo target outputs before saving CI caches."""
import argparse
import os
from pathlib import Path
import shutil
import stat
import sys

KEEP_PROFILE_ENTRIES = frozenset({"deps", "build", ".fingerprint"})
PROFILES = ("release", "debug")


def _tree_size_bytes(path: Path) -> int:
    if path.is_symlink() or path.is_file():
        try:
            return path.lstat().st_size
        except OSError:
            return 0
    if not path.is_dir():
        return 0
    total = 0
    for root, dirs, files in os.walk(path, followlinks=False):
        root_path = Path(root)
        for name in files:
            try:
                total += (root_path / name).lstat().st_size
            except OSError:
                pass
        for name in dirs:
            entry = root_path / name
            if entry.is_symlink():
                try:
                    total += entry.lstat().st_size
                except OSError:
                    pass
    return total


def _handle_remove_readonly(func, path, _exc):
    parent = os.path.dirname(path)
    if parent:
        try:
            os.chmod(parent, os.stat(parent).st_mode | stat.S_IRWXU)
        except OSError:
            pass
    mode = stat.S_IRWXU if os.path.isdir(path) else (stat.S_IWRITE | stat.S_IREAD)
    os.chmod(path, mode)
    func(path)


def _remove_entry(path: Path) -> None:
    if path.is_symlink() or not path.is_dir():
        try:
            path.unlink()
        except PermissionError:
            os.chmod(path, stat.S_IWRITE | stat.S_IREAD)
            path.unlink()
    elif sys.version_info >= (3, 12):
        shutil.rmtree(path, onexc=_handle_remove_readonly)
    else:
        shutil.rmtree(path, onerror=_handle_remove_readonly)


def prune_target(target_dir: Path, triples: list[str]) -> dict:
    """Keep only deps/, build/, and .fingerprint/ inside Cargo profile dirs."""
    if not target_dir.is_dir():
        return {"before_bytes": 0, "after_bytes": 0, "removed": []}

    before_bytes = _tree_size_bytes(target_dir)
    profile_dirs = [target_dir / profile for profile in PROFILES]
    for triple in triples:
        for profile in PROFILES:
            profile_dirs.append(target_dir / triple / profile)

    removed: list[tuple[str, int]] = []
    seen: set[Path] = set()
    for profile_dir in profile_dirs:
        if not profile_dir.is_dir():
            continue
        resolved = profile_dir.resolve()
        if resolved in seen:
            continue
        seen.add(resolved)
        for entry in sorted(profile_dir.iterdir(), key=lambda p: p.name):
            if entry.name in KEEP_PROFILE_ENTRIES:
                continue
            size = _tree_size_bytes(entry)
            rel = entry.relative_to(target_dir).as_posix()
            _remove_entry(entry)
            removed.append((rel, size))

    after_bytes = _tree_size_bytes(target_dir)
    return {
        "before_bytes": before_bytes,
        "after_bytes": after_bytes,
        "removed": removed,
    }


def _format_mib(num_bytes: int) -> str:
    return f"{num_bytes / (1024 * 1024):.1f} MiB"


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target_dir", type=Path, help="Cargo target directory to prune")
    parser.add_argument("triples", nargs="*", help="Optional Cargo target triples under target_dir")
    args = parser.parse_args()

    result = prune_target(args.target_dir, args.triples)
    reclaimed = result["before_bytes"] - result["after_bytes"]
    print(
        f"Pruned {args.target_dir}: {_format_mib(result['before_bytes'])} -> "
        f"{_format_mib(result['after_bytes'])} (reclaimed {_format_mib(reclaimed)}, "
        f"{len(result['removed'])} entries)"
    )
    for rel, size in sorted(result["removed"], key=lambda item: -item[1])[:15]:
        print(f"  removed {rel} ({_format_mib(size)})")


if __name__ == "__main__":
    main()
