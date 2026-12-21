"""Exercise the real setup/uninstaller silently, without a production install key or shortcut."""
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest
import uuid
import winreg

from build_nsis import build


def run(program, *args):
    return subprocess.run([program, "/S", *args], timeout=45, creationflags=subprocess.CREATE_NO_WINDOW)


class InstallerTests(unittest.TestCase):
    def test_install_upgrade_and_uninstall(self):
        with tempfile.TemporaryDirectory(prefix="NeoSerial 安装测试 ") as root:
            tmp = Path(root).resolve()
            dest = tmp / uuid.uuid4().hex
            key = "Software\\NeoSerial-GPUI-Test-" + dest.name
            app = dest / "neoserial-gpui.exe"
            uninstall = dest / "Uninstall-NeoSerial-GPUI.exe"
            shortcut = dest / "NeoSerial GPUI.lnk"
            access = winreg.KEY_READ | winreg.KEY_WOW64_64KEY

            def value(name):
                with winreg.OpenKey(winreg.HKEY_CURRENT_USER, key, 0, access) as handle:
                    return winreg.QueryValueEx(handle, name)[0]

            def cleanup():
                try:
                    winreg.DeleteKeyEx(winreg.HKEY_CURRENT_USER, key, winreg.KEY_WOW64_64KEY)
                except FileNotFoundError:
                    pass

            self.addCleanup(cleanup)
            source = tmp / "fixture.exe"
            source.write_bytes(b"MZ-test-v1")
            first = build(source, tmp, "0.4.0-beta.1", sandbox=dest)
            source.write_bytes(b"MZ-test-v2")
            upgrade = build(source, tmp, "0.4.0", sandbox=dest)
            dest.mkdir()
            other = dest / "neoserial.exe"
            other.write_bytes(b"tauri")
            data = dest / "settings.json"
            data.write_bytes(b"keep")

            # Never replace a standalone executable on first install.
            app.write_bytes(b"portable")
            self.assertNotEqual(run(first).returncode, 0)
            self.assertEqual(app.read_bytes(), b"portable")
            app.unlink()
            self.assertEqual(run(first).returncode, 0)
            self.assertEqual(app.read_bytes(), b"MZ-test-v1")
            self.assertEqual(value("DisplayVersion"), "0.4.0-beta.1")
            self.assertEqual(value("InstallLocation"), str(dest))
            self.assertEqual(value("QuietUninstallString"), f'"{uninstall}" /S')
            self.assertTrue(uninstall.is_file() and shortcut.is_file())

            # A locked executable must remain intact, and the registered version unchanged.
            with app.open("rb"):
                self.assertNotEqual(run(upgrade).returncode, 0)
            self.assertEqual(app.read_bytes(), b"MZ-test-v1")
            self.assertEqual(value("DisplayVersion"), "0.4.0-beta.1")
            with subprocess.Popen([sys.executable, "-c", "import time; time.sleep(2)"],
                                  creationflags=subprocess.CREATE_NO_WINDOW) as parent:
                self.assertEqual(run(upgrade, f"/UPDATEPID={parent.pid}").returncode, 0)
                self.assertIsNotNone(parent.poll(), "installer must wait for the old process")
            self.assertEqual(app.read_bytes(), b"MZ-test-v2")
            self.assertEqual(value("DisplayVersion"), "0.4.0")
            self.assertEqual(value("DisplayName"), "NeoSerial GPUI")
            self.assertEqual(run(uninstall).returncode, 0)
            # NSIS runs a second uninstaller process from the temp directory.
            for _ in range(200):
                if not uninstall.exists():
                    break
                time.sleep(0.1)
            with self.assertRaises(FileNotFoundError):
                value("DisplayVersion")
            self.assertEqual(other.read_bytes(), b"tauri")
            self.assertEqual(data.read_bytes(), b"keep")
            self.assertEqual(set(dest.iterdir()), {other, data})


if __name__ == "__main__":
    unittest.main()
