"""Version policy and build-only stamping for the two independent checkouts."""
import json
import os
from pathlib import Path
import re
import subprocess
import tomllib

NUMBER = r"(0|[1-9][0-9]*)"
VERSION = re.compile(rf"{NUMBER}\.{NUMBER}\.{NUMBER}(?:-(beta|rc)\.([1-9][0-9]*))?")


def version_key(value):
    match = VERSION.fullmatch(value)
    if not match:
        raise ValueError(f"Expected X.Y.Z, X.Y.Z-beta.N or X.Y.Z-rc.N, got {value!r}")
    major, minor, patch, stage, serial = match.groups()
    parts = tuple(map(int, (major, minor, patch)))
    if max(parts) > 65535:
        raise ValueError("Windows version component exceeds 65535")
    return (*parts, {"beta": 0, "rc": 1, None: 2}[stage], int(serial or 0))


def tag_for(mode, version):
    version_key(version)
    if mode == "both" and "-" not in version:
        return f"v{version}"
    if mode == "gpui":
        return f"gpui-v{version}"
    raise ValueError("Joint releases require a stable version")


def check_tags(mode, version, tags, standalone=False):
    tag = tag_for(mode, version)
    if tag in tags and not standalone:
        raise ValueError(f"Tag already exists: {tag}")
    for old in tags:
        if standalone and old == tag:
            continue
        if mode == "both" and re.fullmatch(r"v\d+\.\d+\.\d+", old):
            if version_key(old[1:]) >= version_key(version):
                raise ValueError(f"New version must be higher than {old}")
    return tag


def tags():
    return subprocess.check_output(["git", "tag", "--list"], text=True).splitlines()


def standalone():
    version = json.loads(Path("src-tauri/tauri.conf.json").read_bytes())["version"]
    expected = check_tags("both", version, tags(), standalone=True)
    cargo = tomllib.loads(Path("src-tauri/Cargo.toml").read_text(encoding="utf-8"))
    if (os.environ["GITHUB_REF_NAME"] != expected or cargo["package"]["version"] != version
            or json.loads(Path("package.json").read_bytes())["version"] != version):
        raise ValueError("Standalone Tauri tag and source versions must match")


def plan(mode, version):
    tag = check_tags(mode, version, tags())
    sha = subprocess.check_output(
        ["git", "rev-parse", "--verify", "refs/remotes/origin/dev/gpui^{commit}"], text=True
    ).strip()
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as out:
        print(f"tag={tag}", f"gpui_sha={sha}", sep="\n", file=out)


def stamp(root, product, version):
    """Only touch this build's own package(s). Never resolve or upgrade dependencies."""
    version_key(version)
    if product not in ("gpui", "tauri"):
        raise ValueError(product)
    gpui = product == "gpui"
    if not gpui and "-" in version:
        raise ValueError("Tauri builds require a stable version")
    base = root if gpui else root / "src-tauri"
    cargo, lock = base / "Cargo.toml", base / "Cargo.lock"
    changes = {}

    def read(path):
        return path.read_bytes().decode("utf-8")

    def replace_once(text, pattern):
        matches = list(re.finditer(pattern, text, re.MULTILINE))
        if len(matches) != 1:
            raise ValueError(f"Expected exactly one version field matching {pattern}")
        a, b = matches[0].span("ver")
        return text[:a] + version + text[b:]

    section = "workspace.package" if gpui else "package"
    names = ["neoserial-core", "neoserial-gpui"] if gpui else ["neoserial"]
    field = r'^version\s*=\s*"(?P<ver>[^"]+)"'
    changes[cargo] = replace_once(read(cargo), rf"^\[{re.escape(section)}\]\s*\n(?:[^\[\n][^\n]*\n)*?{field}")
    lock_text = read(lock)
    for name in names:
        lock_text = replace_once(lock_text, rf'^\[\[package\]\]\s*\nname = "{name}"\s*\n{field}')
    changes[lock] = lock_text
    if gpui:
        for name in names:
            package = tomllib.loads(read(root / "crates" / name / "Cargo.toml"))["package"]
            if package["name"] != name or package["version"] != {"workspace": True}:
                raise ValueError(f"{name} must inherit the workspace version")
    else:
        for path in (root / "package.json", root / "package-lock.json", base / "tauri.conf.json"):
            original = read(path)
            data = json.loads(original)
            data["version"] = version
            if path.name == "package-lock.json":
                data["packages"][""]["version"] = version
            changes[path] = json.dumps(data, ensure_ascii=False, indent=2) + "\n"

    doc = tomllib.loads(changes[cargo])
    if (doc["workspace"]["package"] if gpui else doc["package"])["version"] != version:
        raise ValueError("Cargo version mismatch")
    locked = tomllib.loads(changes[lock])["package"]
    for name in names:
        if [p["version"] for p in locked if p["name"] == name] != [version]:
            raise ValueError(f"Lockfile mismatch for {name}")
    for path, text in changes.items():
        path.write_bytes(text.encode("utf-8"))


if __name__ == "__main__":
    import sys

    command = sys.argv[1]
    if command == "standalone":
        standalone()
    elif command == "check-tags":
        check_tags(os.environ["MODE"], os.environ["VERSION"], tags())
    elif command == "plan":
        plan(os.environ["MODE"], os.environ["VERSION"])
    else:
        stamp(Path(sys.argv[2]), command, os.environ["VERSION"])
