"""Offline checks. All files and update feeds live under a temporary directory."""
import hashlib
from pathlib import Path
import tempfile
import tomllib
import unittest

from assets import STABLE, PREVIEW, WINDOWS, check_bundle, load, package_tauri, prepare_feeds, save
from versions import check_tags, stamp, tag_for, version_key

REPO = "Alzeros/NeoSerial"


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.feeds = self.root / "feeds"
        self.feeds.mkdir()

    def test_tags_and_prerelease_order(self):
        self.assertEqual(tag_for("both", "0.4.0"), "v0.4.0")
        self.assertEqual(tag_for("gpui", "0.4.1"), "gpui-v0.4.1")
        self.assertEqual(tag_for("gpui", "0.4.0-beta.1"), "gpui-v0.4.0-beta.1")
        versions = ["0.4.0-beta.2", "0.4.0-beta.11", "0.4.0-rc.1", "0.4.0", "0.4.1"]
        self.assertEqual(sorted(reversed(versions), key=version_key), versions)
        with self.assertRaises(ValueError):
            tag_for("both", versions[0])
        for text in ("v1.0.0", "01.0.0", "1.0", "1.2.3+x", "1.2.3-beta.01", "1.0.0\nx", "99999.0.0"):
            with self.assertRaises(ValueError):
                tag_for("gpui", text)

    def test_tags_cannot_replace_or_downgrade_a_stable_release(self):
        existing = ["v0.4.0", "gpui-v0.5.0-beta.1"]
        self.assertEqual(check_tags("both", "0.4.1", existing), "v0.4.1")
        self.assertEqual(check_tags("both", "0.4.0", existing, standalone=True), "v0.4.0")
        with self.assertRaises(ValueError):
            check_tags("both", "0.3.15", existing, standalone=True)
        with self.assertRaises(ValueError):
            check_tags("both", "0.4.0", existing)
        with self.assertRaises(ValueError):
            check_tags("gpui", "0.5.0-beta.1", existing)

    def test_stamp_each_checkout_including_local_lock_entries_only(self):
        root = self.root
        tauri = root / "src-tauri"
        tauri.mkdir()
        for folder, section, names in [
            (root, "workspace.package", ["neoserial-core", "neoserial-gpui"]),
            (tauri, "package", ["neoserial"]),
        ]:
            (folder / "Cargo.toml").write_text(f'[{section}]\nname = "neoserial"\nversion = "0.1.0"\n')
            lock = "".join(f'[[package]]\nname = "{n}"\nversion = "0.1.0"\n' for n in names + ["other"])
            (folder / "Cargo.lock").write_text(lock)
        for name in ("neoserial-core", "neoserial-gpui"):
            d = root / "crates" / name
            d.mkdir(parents=True)
            (d / "Cargo.toml").write_text(f'[package]\nname = "{name}"\nversion.workspace = true\n')
        save(root / "package.json", {"version": "0.1.0"})
        save(root / "package-lock.json", {"version": "0.1.0", "packages": {"": {"version": "0.1.0"}}})
        save(tauri / "tauri.conf.json", {"nested": {"version": "keep"}, "version": "0.1.0"})
        stamp(root, "gpui", "0.4.0-beta.1")
        self.assertEqual(load(tauri / "tauri.conf.json")["version"], "0.1.0")
        for _ in range(2):
            stamp(root, "tauri", "0.4.0")
        self.assertEqual(load(tauri / "tauri.conf.json"), {"nested": {"version": "keep"}, "version": "0.4.0"})
        self.assertEqual(load(root / "package-lock.json")["packages"][""]["version"], "0.4.0")
        for folder, expected in [(root, "0.4.0-beta.1"), (tauri, "0.4.0")]:
            packages = tomllib.loads((folder / "Cargo.lock").read_text())["package"]
            self.assertEqual([p["version"] for p in packages[:-1]], [expected] * (len(packages) - 1))
            self.assertEqual(packages[-1]["version"], "0.1.0")

    def bundle(self, mode, version):
        tag = tag_for(mode, version)
        dist = self.root / tag
        dist.mkdir()
        platforms = {}
        for target, kind, suffix in [(WINDOWS, "portable_exe", "portable"),
                                     (WINDOWS + "-nsis", "installer", "setup")]:
            exe = f"NeoSerial-GPUI_{version}_x64-{suffix}.exe"
            payload = kind.encode()
            (dist / exe).write_bytes(payload)
            (dist / (exe + ".sig")).write_text("test-" + kind)
            platforms[target] = {
                "url": f"https://github.com/{REPO}/releases/download/{tag}/{exe}",
                "filename": exe, "kind": kind, "signature": "test-" + kind,
                "sha256": hashlib.sha256(payload).hexdigest()
            }
        save(dist / STABLE, {
            "version": version, "product": "neoserial-gpui", "channel": "gpui",
            "platforms": platforms,
        })
        if mode == "both":
            nsis = self.root / "src-tauri/target/release/bundle/nsis"
            nsis.mkdir(parents=True, exist_ok=True)
            installer = f"NeoSerial_{version}_x64-setup.exe"
            (nsis / installer).write_bytes(b"setup")
            (nsis / (installer + ".sig")).write_text("tauri-signature")
            (nsis.parent.parent / "neoserial.exe").write_bytes(b"portable")
            (self.root / "frontend-symbols").mkdir(exist_ok=True)
            package_tauri(self.root, dist, version, REPO, 'note with "quotes" and $()')
        check_bundle(dist, mode, version, REPO, tag)
        return dist

    def stage(self, mode, version):
        dist = self.bundle(mode, version)
        mirror = dist.parent / (dist.name + "-mirror")
        prepare_feeds(dist, self.feeds, mirror, mode, version)
        return mirror

    def test_pilot_graduation_and_independent_patches(self):
        pilot = self.stage("gpui", "0.4.0-beta.1")
        self.assertTrue((pilot / PREVIEW).exists())
        self.assertFalse((pilot / STABLE).exists())
        self.assertFalse((pilot / "latest.json").exists())
        for key, kind in [(WINDOWS, "portable_exe"), (WINDOWS + "-nsis", "installer")]:
            asset = load(pilot / PREVIEW)["platforms"][key]
            self.assertEqual(asset["url"], "https://dl.neo.loc.cc/" + asset["filename"])
            self.assertEqual((pilot / asset["filename"]).read_bytes(), kind.encode())
        mirror = self.stage("both", "0.4.0")
        self.assertEqual(load(self.feeds / PREVIEW)["version"], "0.4.0")
        self.assertEqual(load(self.feeds / STABLE)["version"], "0.4.0")
        for name, prefix in (("latest.json", "NeoSerial_"), (STABLE, "NeoSerial-GPUI_")):
            url = load(mirror / name)["platforms"][WINDOWS]["url"]
            self.assertTrue(url.startswith("https://dl.neo.loc.cc/" + prefix))
            self.assertTrue((mirror / url.split("/")[-1]).is_file())
        self.stage("gpui", "0.5.0-rc.1")
        patch = self.stage("gpui", "0.4.1")
        self.assertFalse((patch / "latest.json").exists())
        self.assertFalse((patch / PREVIEW).exists())
        self.assertEqual(load(self.feeds / PREVIEW)["version"], "0.5.0-rc.1")
        self.assertEqual(load(self.feeds / STABLE)["version"], "0.4.1")
        with self.assertRaises(ValueError):
            self.stage("gpui", "0.3.15")

    def test_installer_is_required_and_cannot_swap_with_portable(self):
        version = "0.4.0"
        dist = self.bundle("gpui", version)
        original = load(dist / STABLE)
        key = WINDOWS + "-nsis"
        setup = original["platforms"][key]
        for invalid in (None, original["platforms"][WINDOWS], {**setup, "kind": "portable_exe"},
                        {**setup, "signature": "wrong"}, {**setup, "sha256": "0" * 64}):
            platforms = {WINDOWS: original["platforms"][WINDOWS]}
            if invalid:
                platforms[key] = invalid
            save(dist / STABLE, {**original, "platforms": platforms})
            with self.assertRaises(ValueError):
                check_bundle(dist, "gpui", version, REPO, dist.name)
        save(dist / STABLE, original)
        (dist / setup["filename"]).write_bytes(b"corrupt")
        with self.assertRaises(ValueError):
            check_bundle(dist, "gpui", version, REPO, dist.name)

    def test_reject_mixed_assets_wrong_tag_and_corruption(self):
        version = "0.4.0"
        dist = self.bundle("both", version)
        with self.assertRaises(ValueError):
            check_bundle(dist, "both", version, REPO, "v0.4.1")
        original = load(dist / STABLE)
        for field, invalid in (("version", "0.5.0"), ("product", ""), ("channel", "tauri")):
            save(dist / STABLE, {**original, field: invalid})
            with self.assertRaises(ValueError):
                check_bundle(dist, "both", version, REPO, dist.name)
        save(dist / STABLE, original)
        tauri = load(dist / "latest.json")
        asset = tauri["platforms"][WINDOWS]
        url = asset["url"]
        asset["url"] = original["platforms"][WINDOWS]["url"]
        save(dist / "latest.json", tauri)
        with self.assertRaises(ValueError):
            check_bundle(dist, "both", version, REPO, dist.name)
        asset["url"] = url
        save(dist / "latest.json", tauri)
        (dist / original["platforms"][WINDOWS]["filename"]).write_bytes(b"different")
        with self.assertRaises(ValueError):
            check_bundle(dist, "both", version, REPO, dist.name)
