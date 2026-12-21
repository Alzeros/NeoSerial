"""Build the per-user NeoSerial GPUI installer with NSIS 3."""
import argparse
import os
from pathlib import Path
import re
import shutil
import subprocess

SCRIPT = Path(__file__).resolve().with_name("neoserial-gpui.nsi")


def makensis():
    for path in (shutil.which("makensis.exe"),
                 Path(os.environ["ProgramFiles(x86)"]) / "NSIS/makensis.exe",
                 Path(os.environ["LOCALAPPDATA"]) / "tauri/NSIS/makensis.exe"):
        if path and Path(path).is_file():
            return str(path)
    raise FileNotFoundError("Install NSIS 3 or put makensis.exe on PATH")


def build(source, directory, version, *, sandbox=None):
    if not re.fullmatch(r"\d+\.\d+\.\d+(?:-(?:beta|rc)\.[1-9]\d*)?", version):
        raise ValueError("Expected X.Y.Z, X.Y.Z-beta.N or X.Y.Z-rc.N")
    source = source.resolve(strict=True)
    directory.mkdir(parents=True, exist_ok=True)
    output = directory.resolve() / f"NeoSerial-GPUI_{version}_x64-setup.exe"
    args = [makensis(), "/INPUTCHARSET", "UTF8", "/WX", "/V2",
            f"/DVERSION={version}", f"/DNUMERIC_VERSION={version.split('-')[0]}",
            f"/DSOURCE={source}", f"/DOUTPUT={output}"]
    if sandbox:
        args.extend([f"/DTEST_ID={sandbox.name}", f"/DTEST_DIR={sandbox}"])
    subprocess.run([*args, str(SCRIPT)], check=True)
    if not output.is_file() or not output.stat().st_size:
        raise RuntimeError("NSIS did not generate the installer")
    return output


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("source", type=Path)
    parser.add_argument("directory", type=Path)
    options = parser.parse_args()
    print(build(options.source, options.directory, options.version))
