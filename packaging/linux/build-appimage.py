"""Package an Argus user installer as an updatable x86-64 AppImage."""
import argparse
from hashlib import sha256
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory
from zipfile import ZipFile

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("installer", type=Path)
parser.add_argument("runtime", type=Path, help="AppImage type2-runtime x86-64, commit fedfad51")
parser.add_argument("runtime_license", type=Path)
parser.add_argument("output", type=Path)
parser.add_argument("--revision", type=int, required=True)
parser.add_argument("--standalone", action="store_true", help="Build without an external zsync feed or index")
args = parser.parse_args()
if args.revision < 1:
    parser.error("Revision must be positive")
if sha256(args.runtime.read_bytes()).hexdigest() != "617aa77314d57c8b8e4fae9c3f0b35af7b30d5529cb69e98f64f92510ed98a46":
    parser.error("Unexpected AppImage runtime digest")

owner = "NullWandererr"
project = "argus-linux"
homepage = f"https://github.com/{owner}/{project}"
index = "Argus-Linux-x86_64.AppImage.zsync"
args.output.mkdir(parents=True, exist_ok=True)
with TemporaryDirectory(dir=args.output) as tmp:
    stage = Path(tmp)
    app = stage / "AppDir"
    doc = app / "usr/share/doc/argus"
    binary = app / "usr/bin/argus"
    app_id = "dev.argus.taskmanager.linux.appimage"
    icon = app / f"usr/share/icons/hicolor/scalable/apps/{app_id}.svg"
    entry = app / f"usr/share/applications/{app_id}.desktop"
    for folder in (doc, binary.parent, icon.parent, entry.parent):
        folder.mkdir(parents=True)
    with ZipFile(args.installer) as package:
        if "REVISION" in package.namelist() and int(package.read("REVISION")) != args.revision:
            parser.error("Revision differs from the installer")
        for member, target in [("argus", binary), ("logo.svg", icon), ("LICENSE", doc / "LICENSE"),
                               ("THIRD-PARTY-NOTICES.txt", doc / "THIRD-PARTY-NOTICES.txt"), ("VERSION", doc / "VERSION")]:
            target.write_bytes(package.read(member))
    revision = f"{(doc / 'VERSION').read_text().strip()}-r{args.revision}"
    image = stage / f"Argus-Linux-{revision}-x86_64.AppImage"
    shutil.copyfile(args.runtime_license, doc / "AppImage-runtime-LICENSE")
    update_url = "" if args.standalone else f"X-AppImage-UpdateURL={homepage}\n"
    entry.write_text("[Desktop Entry]\nType=Application\nName=Argus Linux\nComment=Process and performance monitor\n"
                     f"Exec=argus\nIcon={app_id}\nTerminal=false\nCategories=System;Monitor;\n"
                     f"StartupWMClass={app_id}\nX-AppImage-Name=Argus Linux\nX-AppImage-Version={revision}\n"
                     f"X-AppImage-Arch=x86_64\nX-AppImage-Homepage={homepage}\n{update_url}")
    subprocess.run(["desktop-file-validate", entry], check=True)
    # The source tree is private to this build. Normalize permissions inside
    # the image independently of the packaging user's umask.
    for path in [app, *app.rglob("*")]:
        path.chmod(0o755 if path.is_dir() or path == binary else 0o644)
    for name, target in [("AppRun", binary), (icon.name, icon), (".DirIcon", icon), (entry.name, entry)]:
        (app / name).symlink_to(target.relative_to(app))
    squash = stage / "filesystem"
    subprocess.run(["mksquashfs", app, squash, "-noappend", "-comp", "zstd", "-all-root", "-no-xattrs",
                    "-mkfs-time", "0", "-all-time", "0", "-no-progress", "-processors", "2"], check=True)
    feed = b"" if args.standalone else f"gh-releases-zsync|{owner}|{project}|latest|{index}".encode("ascii")
    sections = subprocess.check_output(["objdump", "-h", args.runtime], text=True)
    section = next(line.split() for line in sections.splitlines() if line.split()[1:2] == [".upd_info"])
    size, offset = int(section[2], 16), int(section[5], 16)
    if len(feed) >= size:
        parser.error("Update URL exceeds the runtime section capacity")
    with image.open("wb") as out:
        with args.runtime.open("rb") as runtime:
            shutil.copyfileobj(runtime, out)
        with squash.open("rb") as filesystem:
            shutil.copyfileobj(filesystem, out)
        out.seek(offset)
        out.write(feed.ljust(size, b"\0"))
    image.chmod(0o755)
    files = [image]
    if not args.standalone:
        subprocess.run(["zsyncmake", "-u", f"{homepage}/releases/download/linux-{revision}/{image.name}",
                        "-o", stage / index, image], check=True)
        files.append(stage / index)
    for file in files:
        digest = sha256(file.read_bytes()).hexdigest()
        (args.output / (file.name + ".sha256")).write_text(f"{digest}  {file.name}\n")
        file.replace(args.output / file.name)
