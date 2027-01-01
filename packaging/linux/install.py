"""Instala la preview de Argus en el menú de aplicaciones del usuario actual."""
import argparse
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tempfile
from zipfile import BadZipFile, ZipFile

APP_ID = "dev.argus.taskmanager.linux"
FILES = ("argus", "logo.svg", "LICENSE", "THIRD-PARTY-NOTICES.txt")
MARKER = "X-Argus-UserInstaller=true"


def install():
    if platform.system() != "Linux" or platform.machine() not in ("x86_64", "amd64"):
        raise ValueError("Este instalador requiere Linux x86-64.")
    data = Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share")
    if not data.is_absolute():
        data = Path.home() / ".local/share"
    folder = data / "argus-linux-preview"
    apps = data / "applications"
    launcher = apps / (APP_ID + ".desktop")
    shortcut = ""
    if launcher.exists():
        existing = launcher.read_text().splitlines()
        # Only the main entry identifies a managed launcher and its Plasma shortcut.
        main = managed = False
        for line in existing:
            if line.strip().startswith("["):
                main = line.strip() == "[Desktop Entry]"
            elif main:
                if line == MARKER:
                    managed = True
                elif line.startswith("X-KDE-Shortcuts="):
                    shortcut = line + "\n"
        if not managed:
            raise ValueError(f"Ya existe otro lanzador de Argus en {launcher}.")
    # Exec is parsed by the desktop entry reader, not by a shell.
    exe = str(folder / "argus").replace("%", "%%")
    for ch in ('\\', '"', '`', '$'):
        exe = exe.replace(ch, '\\' + ch)
    exe = exe.replace('\\', '\\\\')
    icon = str(folder / "logo.svg").replace('\\', '\\\\')
    if any(c in str(data) for c in "\n\r"):
        raise ValueError("La ruta de instalación contiene un salto de línea.")
    desktop = f"""[Desktop Entry]
Type=Application
Name=Argus
Comment=Process and performance monitor
Comment[es]=Monitor de procesos y rendimiento
Exec="{exe}"
Icon={icon}
Terminal=false
Categories=System;Monitor;
StartupWMClass={APP_ID}
{MARKER}
{shortcut}"""
    apps.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=data) as tmp:
        stage = Path(tmp)
        with ZipFile(sys.argv[0]) as package:
            for name in FILES:
                with package.open(name) as src, (stage / name).open("wb") as dst:
                    shutil.copyfileobj(src, dst)
        (stage / "argus").chmod(0o755)
        # Verify the system loader and the Linux collector before replacing a working build.
        subprocess.run([stage / "argus", "--snapshot"], stdout=subprocess.DEVNULL,
                       check=True, timeout=30)
        (stage / "launcher").write_text(desktop)
        folder.mkdir(exist_ok=True)
        for name in FILES:
            os.replace(stage / name, folder / name)
        os.replace(stage / "launcher", launcher)
    return f"Argus Linux {version} instalado. Si ya estaba abierto, ciérralo y vuelve a abrirlo desde el menú de aplicaciones."


def report(message, error=False):
    print(message, file=sys.stderr if error else sys.stdout, flush=True)
    if (not args.quiet and not sys.stdout.isatty() and shutil.which("kdialog")
            and (os.environ.get("DISPLAY") or os.environ.get("WAYLAND_DISPLAY"))):
        subprocess.run(["kdialog", "--title", "Argus", "--error" if error else "--msgbox", message])


parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--quiet", action="store_true", help="Evita los diálogos gráficos.")
with ZipFile(sys.argv[0]) as package:
    version = package.read("VERSION").decode("ascii").strip()
    if "REVISION" in package.namelist():
        version += "-r" + package.read("REVISION").decode("ascii").strip()
parser.add_argument("--version", action="version", version=f"Argus Linux {version}")
args = parser.parse_args()
try:
    report(install())
except (OSError, ValueError, subprocess.SubprocessError, BadZipFile) as exc:
    report(f"No se pudo instalar Argus. {exc}", error=True)
    sys.exit(1)
