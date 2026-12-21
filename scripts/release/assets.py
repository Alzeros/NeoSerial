"""Stage and check signed Windows assets before creating a GitHub release."""
from datetime import datetime, timezone
import base64
import hashlib
import json
import os
from pathlib import Path
import shutil
import sys

from versions import tag_for, version_key

STABLE = "latest-gpui.json"
PREVIEW = "latest-gpui-preview.json"
WINDOWS = "windows-x86_64"
MIRROR = "https://dl.neo.loc.cc"


def load(path):
    return json.loads(path.read_text(encoding="utf-8"))


def save(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


def public_key(value):
    # Tauri CLI encodes the entire two-line Minisign .pub file.
    lines = base64.b64decode(value.strip(), validate=True).decode().splitlines()
    raw = base64.b64decode(lines[1], validate=True)
    if len(raw) != 42 or raw[:2] != b"Ed":
        raise ValueError("Expected an Ed25519 updater public key")
    return raw[10:]


def check_keys():
    tauri = load(Path("src-tauri/tauri.conf.json"))["plugins"]["updater"]["pubkey"]
    gpui = os.environ["NEOSERIAL_GPUI_UPDATE_PUBKEY"]
    if public_key(tauri) == public_key(gpui):
        raise ValueError("GPUI must have a separate signing key")


def base_url(repo, tag):
    return f"https://github.com/{repo}/releases/download/{tag}/"


def package_tauri(root, dist, version, repo, notes):
    tag = tag_for("both", version)
    build = root / "src-tauri/target/release"
    nsis = build / "bundle/nsis"
    installer = f"NeoSerial_{version}_x64-setup.exe"
    signature = (nsis / (installer + ".sig")).read_text(encoding="utf-8").strip()
    if not signature:
        raise ValueError("Missing NSIS updater signature")
    dist.mkdir(parents=True, exist_ok=True)
    for suffix in ("", ".sig"):
        shutil.copyfile(nsis / (installer + suffix), dist / (installer + suffix))
    shutil.copyfile(build / "neoserial.exe", dist / f"NeoSerial_{version}_x64-portable.exe")
    shutil.make_archive(str(dist / "NeoSerial-frontend-symbols"), "zip", root / "frontend-symbols")
    asset = {"signature": signature, "url": base_url(repo, tag) + installer}
    save(dist / "latest.json", {
        "version": version,
        "notes": notes,
        "pub_date": datetime.now(timezone.utc).isoformat(),
        "platforms": {WINDOWS: asset, WINDOWS + "-nsis": asset},
    })


def check_bundle(dist, mode, version, repo, tag):
    if tag != tag_for(mode, version):
        raise ValueError("Release tag and version mismatch")
    gpui = {
        WINDOWS: (f"NeoSerial-GPUI_{version}_x64-portable.exe", "portable_exe"),
        WINDOWS + "-nsis": (f"NeoSerial-GPUI_{version}_x64-setup.exe", "installer"),
    }
    manifests = {STABLE: gpui}
    expected = {STABLE}
    for filename, _ in gpui.values():
        expected.update((filename, filename + ".sig"))
    if mode == "both":
        installer = f"NeoSerial_{version}_x64-setup.exe"
        expected.update(("latest.json", installer, installer + ".sig",
                         f"NeoSerial_{version}_x64-portable.exe", "NeoSerial-frontend-symbols.zip"))
        manifests["latest.json"] = {WINDOWS: (installer, None), WINDOWS + "-nsis": (installer, None)}
    if {p.name for p in dist.iterdir()} != expected:
        raise ValueError(f"Unexpected release contents, expected {sorted(expected)}")
    for path in dist.iterdir():
        if path.is_symlink() or not path.is_file() or path.stat().st_size == 0:
            raise ValueError(f"Invalid release file: {path.name}")
    for name, targets in manifests.items():
        doc = load(dist / name)
        platforms = doc["platforms"]
        if doc["version"] != version or platforms.keys() != targets.keys():
            raise ValueError(f"{name}: version or platform mismatch")
        if name == STABLE:
            if (doc["product"], doc["channel"]) != ("neoserial-gpui", "gpui"):
                raise ValueError("GPUI identity mismatch")
        elif "channel" in doc or "product" in doc:
            raise ValueError("Unexpected channel in Tauri manifest")
        for target, (filename, kind) in targets.items():
            asset = platforms[target]
            signature = (dist / (filename + ".sig")).read_text(encoding="utf-8").strip()
            if asset["url"] != base_url(repo, tag) + filename or not signature or asset["signature"] != signature:
                raise ValueError(f"{name}: wrong asset or signature")
            if kind is not None:
                digest = hashlib.sha256((dist / filename).read_bytes()).hexdigest()
                if (asset.get("kind"), asset.get("filename"), asset.get("sha256")) != (kind, filename, digest):
                    raise ValueError(f"{target}: GPUI package type, file or digest mismatch")


def prepare_feeds(dist, feeds, mirror, mode, version):
    """Preview may graduate to stable. Never regress a newer preview or send it to stable."""
    next_key = version_key(version)
    preview = "-" in version
    targets = [PREVIEW] if preview else [STABLE]
    for name in (STABLE, PREVIEW):
        path = feeds / name
        if path.is_symlink():
            raise ValueError("Invalid feed path")
        old = version_key(load(path)["version"]) if path.exists() else None
        if old and next_key <= old:
            if name in targets or name == STABLE:
                raise ValueError(f"Version must be newer than {name}")
        elif name == PREVIEW and not preview:
            targets.append(PREVIEW)
    changes = {name: STABLE for name in targets}
    if mode == "both":
        changes["latest.json"] = "latest.json"
    mirror.mkdir(parents=True, exist_ok=True)
    for name, source in changes.items():
        if source == STABLE:
            shutil.copyfile(dist / source, feeds / name)
        doc = load(dist / source)
        for asset in doc["platforms"].values():
            filename = asset["url"].rsplit("/", 1)[1]
            shutil.copyfile(dist / filename, mirror / filename)
            asset["url"] = f"{MIRROR}/{filename}"
        save(mirror / name, doc)


if __name__ == "__main__":
    command = sys.argv[1]
    dist = Path("dist-release")
    version = os.environ["VERSION"]
    repo = os.environ["GITHUB_REPOSITORY"]
    if command == "keys":
        check_keys()
    elif command == "tauri":
        package_tauri(Path.cwd(), dist, version, repo, os.environ["RELEASE_NOTES"])
    elif command == "stage":
        mode = os.environ["MODE"]
        check_bundle(dist, mode, version, repo, os.environ["RELEASE_TAG"])
        prepare_feeds(dist, Path("feeds"), Path("mirror"), mode, version)
    else:
        raise ValueError(command)
