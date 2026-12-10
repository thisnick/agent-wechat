#!/usr/bin/env python3
"""Dependency cache identities for CI (Python 3.11+, no extra packages)."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import tomllib


def _dependency_tables(manifest: dict, include_workspace: bool = False) -> list:
    tables = [
        manifest.get("dependencies"),
        manifest.get("dev-dependencies"),
        manifest.get("build-dependencies"),
    ]
    if include_workspace:
        tables.append(manifest.get("workspace", {}).get("dependencies"))
    for target in manifest.get("target", {}).values():
        if isinstance(target, dict):
            tables.extend([
                target.get("dependencies"),
                target.get("dev-dependencies"),
                target.get("build-dependencies"),
            ])
    return tables


def _strip_path_dependency_versions(manifest: dict) -> None:
    for table in _dependency_tables(manifest, include_workspace=True):
        if not isinstance(table, dict):
            continue
        for dep in table.values():
            if isinstance(dep, dict) and "path" in dep:
                dep.pop("version", None)


def _normalize_manifest(path: Path) -> dict:
    manifest = tomllib.loads(path.read_text(encoding="utf-8"))
    # Package releases do not change compiled third-party dependencies.
    manifest.get("package", {}).pop("version", None)
    manifest.get("workspace", {}).get("package", {}).pop("version", None)
    _strip_path_dependency_versions(manifest)
    return manifest


def _collect_manifest_closure(root: Path, entry_manifest: Path) -> list[Path]:
    resolved_root = root.resolve()
    visited: dict[Path, None] = {}
    workspace_cache: dict[Path, dict] = {}
    queue = [entry_manifest.resolve()]
    while queue:
        manifest_path = queue.pop(0)
        if manifest_path in visited or not manifest_path.is_file():
            continue
        if not manifest_path.is_relative_to(resolved_root):
            continue
        visited[manifest_path] = None
        parsed = tomllib.loads(manifest_path.read_text(encoding="utf-8"))
        inherited_deps: set[str] = set()
        for table in _dependency_tables(parsed):
            if not isinstance(table, dict):
                continue
            for dep_name, dep in table.items():
                if not isinstance(dep, dict):
                    continue
                if isinstance(dep.get("path"), str):
                    dep_manifest = (manifest_path.parent / dep["path"] / "Cargo.toml").resolve()
                    if dep_manifest not in visited and dep_manifest.is_file():
                        queue.append(dep_manifest)
                elif dep.get("workspace") is True:
                    inherited_deps.add(dep_name)
        if isinstance(parsed.get("workspace"), dict):
            continue
        parent = manifest_path.parent.parent
        while parent == resolved_root or resolved_root in parent.parents:
            candidate = parent / "Cargo.toml"
            if candidate in workspace_cache:
                ws_toml = workspace_cache[candidate]
            elif candidate.is_file():
                candidate_toml = tomllib.loads(candidate.read_text(encoding="utf-8"))
                if not isinstance(candidate_toml.get("workspace"), dict):
                    if parent == resolved_root:
                        break
                    parent = parent.parent
                    continue
                workspace_cache[candidate] = candidate_toml
                visited[candidate] = None
                ws_toml = candidate_toml
            else:
                if parent == resolved_root:
                    break
                parent = parent.parent
                continue
            ws_deps = ws_toml.get("workspace", {}).get("dependencies", {})
            for dep_name in inherited_deps:
                ws_dep = ws_deps.get(dep_name) if isinstance(ws_deps, dict) else None
                if isinstance(ws_dep, dict) and isinstance(ws_dep.get("path"), str):
                    dep_manifest = (candidate.parent / ws_dep["path"] / "Cargo.toml").resolve()
                    if dep_manifest not in visited and dep_manifest.is_file():
                        queue.append(dep_manifest)
            break
    return sorted(visited)


def _include_cargo_configs(include, directories: list[Path]) -> None:
    seen: set[Path] = set()
    for directory in directories:
        resolved = directory.resolve()
        if resolved in seen:
            continue
        seen.add(resolved)
        for name in [".cargo/config", ".cargo/config.toml"]:
            path = resolved / name
            if path.is_file():
                include(path, path.read_text(encoding="utf-8"))


def cache_digest(root: Path, scope: str) -> str:
    resolved_root = root.resolve()
    inputs = {"schema": 1, "scope": scope}

    def include(path: Path, value):
        inputs[path.resolve().relative_to(resolved_root).as_posix()] = value

    if scope == "rust":
        workspace = resolved_root / "packages/native-client-rust"
        manifests = [workspace / "Cargo.toml", *sorted(workspace.glob("crates/*/Cargo.toml"))]
        for path in manifests:
            include(path, _normalize_manifest(path))
        lock = tomllib.loads((workspace / "Cargo.lock").read_text(encoding="utf-8"))
        lock["package"] = [package for package in lock["package"]
                           if "source" in package or "checksum" in package]
        include(workspace / "Cargo.lock", lock)
        _include_cargo_configs(include, [resolved_root, workspace, *(path.parent for path in manifests[1:])])
    elif scope == "desktop":
        desktop = resolved_root / "packages/desktop/src-tauri"
        manifests = _collect_manifest_closure(resolved_root, desktop / "Cargo.toml")
        for path in manifests:
            include(path, _normalize_manifest(path))
        lock = tomllib.loads((desktop / "Cargo.lock").read_text(encoding="utf-8"))
        lock["package"] = [package for package in lock["package"]
                           if "source" in package or "checksum" in package]
        include(desktop / "Cargo.lock", lock)
        _include_cargo_configs(include, [resolved_root, desktop, *(path.parent for path in manifests)])
    elif scope == "pnpm":
        for path in [resolved_root / "package.json", *sorted((resolved_root / "packages").glob("*/package.json"))]:
            package = json.loads(path.read_text(encoding="utf-8"))
            package.pop("version", None)
            include(path, package)
        for name in ["pnpm-lock.yaml", "pnpm-workspace.yaml", ".npmrc"]:
            path = resolved_root / name
            if path.is_file():
                include(path, path.read_text(encoding="utf-8"))
    else:
        raise ValueError(f"Unknown dependency scope: {scope}")
    return hashlib.sha256(json.dumps(inputs, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scope", choices=["rust", "desktop", "pnpm", "all"])
    parser.add_argument("--github-output", action="store_true")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[2]
    scopes = ["rust", "pnpm"] if args.scope == "all" else [args.scope]
    for scope in scopes:
        digest = cache_digest(root, scope)
        if args.github_output:
            with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as output:
                output.write(f"{scope}={digest}\n")
        else:
            print(f"{scope}={digest}")
