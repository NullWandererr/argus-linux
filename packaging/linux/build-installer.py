"""Build the standalone user installer from a compiled Linux x86-64 Argus."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile
from zipfile import ZIP_DEFLATED, ZipFile

here = Path(__file__).resolve().parent
repo = here.parents[1]
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("binary", type=Path)
parser.add_argument("output", type=Path)
args = parser.parse_args()
args.output.parent.mkdir(parents=True, exist_ok=True)
with tempfile.TemporaryDirectory(dir=args.output.parent) as tmp:
    binary = Path(tmp) / "argus"
    subprocess.run(["strip", "--strip-unneeded", "-o", binary, args.binary], check=True)
    with binary.open("rb") as stream:
        elf = stream.read(20)
    if elf[:6] != b"\x7fELF\x02\x01" or int.from_bytes(elf[18:20], "little") != 62:
        parser.error("Se necesita un ejecutable ELF Linux x86-64.")
    installer = Path(tmp) / "installer.run"
    installer.write_bytes(b'#!/bin/sh\nexec python3 "$0" "$@"\nexit 1\n')
    with ZipFile(installer, "a", compression=ZIP_DEFLATED) as package:
        package.write(here / "install.py", "__main__.py")
        package.write(here / "VERSION", "VERSION")
        package.write(here / "REVISION", "REVISION")
        package.write(binary, "argus")
        package.write(repo / "resources/logo.svg", "logo.svg")
        for name in ("LICENSE", "THIRD-PARTY-NOTICES.txt"):
            package.write(repo / name, name)
    installer.chmod(0o755)
    os.replace(installer, args.output)
print(args.output)
