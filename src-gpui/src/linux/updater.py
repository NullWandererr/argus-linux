"""Install explicitly requested Argus Linux updates from the project's release channel."""
import contextlib
import ctypes
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import select
import shutil
import stat
import subprocess
import sys
import tempfile
import time
import urllib.parse
import urllib.request
from zipfile import ZipFile

REPO = "NullWandererr/argus-linux"
LATEST = f"https://api.github.com/repos/{REPO}/releases/latest"
TAG = re.compile(r"linux-(\d{1,6})\.(\d{1,6})\.(\d{1,6})(?:-(alpha|beta|rc)\.(\d{1,6}))?-r([1-9]\d{0,5})", re.ASCII)
LIMIT = 256 * 1024 * 1024
COMPANIONS = ("logo.svg", "LICENSE", "THIRD-PARTY-NOTICES.txt")


def version(tag):
    match = TAG.fullmatch(tag)
    if not match:
        raise ValueError("Unexpected Linux release tag")
    a, b, c, stage, number, revision = match.groups()
    return int(a), int(b), int(c), ("alpha", "beta", "rc", None).index(stage), int(number or 0), int(revision)


class ReleaseRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, url):
        dest = urllib.parse.urlsplit(url)
        if dest.scheme != "https" or dest.netloc not in {
            "api.github.com", "github.com", "release-assets.githubusercontent.com", "objects.githubusercontent.com"
        }:
            raise ValueError("Unexpected release redirect")
        return super().redirect_request(req, fp, code, msg, headers, url)


def fetch(url):
    request = urllib.request.Request(url, headers={"User-Agent": "Argus-Linux-Updater"})
    return urllib.request.build_opener(ReleaseRedirect()).open(request, timeout=20)


def latest():
    with fetch(LATEST) as response:
        payload = response.read(2_000_001)
    if len(payload) > 2_000_000:
        raise ValueError("Oversized release metadata")
    release = json.loads(payload)
    tag = release["tag_name"]
    version(tag)
    if release["draft"] or release["prerelease"]:
        raise ValueError("Unexpected release channel")
    return release


def download(release, kind, output):
    tag = release["tag_name"]
    name = f"Argus-Linux-{tag.removeprefix('linux-')}-x86_64.{kind}"
    asset, = [a for a in release["assets"] if a["name"] == name]
    size = asset["size"]
    url = f"https://github.com/{REPO}/releases/download/{tag}/{name}"
    if (asset["browser_download_url"] != url or asset["state"] != "uploaded"
            or not 0 < size <= LIMIT or not re.fullmatch(r"sha256:[0-9a-f]{64}", asset["digest"] or "")):
        raise ValueError("Invalid asset metadata")
    sha = hashlib.sha256()
    received = 0
    deadline = time.monotonic() + 300
    with fetch(url) as src, output.open("xb") as dst:
        while chunk := src.read(256 * 1024):
            if time.monotonic() > deadline:
                raise TimeoutError("Download timed out")
            received += len(chunk)
            if received > size:
                raise ValueError("Oversized download")
            sha.update(chunk)
            dst.write(chunk)
        if received != size or f"sha256:{sha.hexdigest()}" != asset["digest"]:
            raise ValueError("Incomplete download or SHA-256 mismatch")


def runtime_env():
    env = os.environ.copy()
    for key in ("APPIMAGE", "APPDIR", "ARGV0", "OWD"):
        env.pop(key, None)
    return env


def verify_binary(path):
    path.chmod(0o755)
    subprocess.run([path, "--snapshot"], env=runtime_env(), stdin=subprocess.DEVNULL,
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True, timeout=45)


def check_identity(path, dev, ino):
    info = path.lstat()
    if not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid() or (info.st_dev, info.st_ino) != (dev, ino):
        raise ValueError("Installation changed since Argus started")


def sync_path(path):
    fd = os.open(path, os.O_RDONLY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def exchange(left, right):
    # renameat2(RENAME_EXCHANGE) commits the complete installation in one operation.
    fn = ctypes.CDLL(None, use_errno=True).renameat2
    if fn(-100, os.fsencode(left), -100, os.fsencode(right), 2) != 0:
        error = ctypes.get_errno()
        raise OSError(error, os.strerror(error))


@contextlib.contextmanager
def locked(directory):
    fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield
    finally:
        os.close(fd)


def staging_path(folder):
    return folder.parent / ".argus-linux-preview.update"


def discard_stage(folder):
    stage = staging_path(folder)
    if not stage.exists():
        return
    marker = stage / "transaction"
    files = set((*COMPANIONS, "argus"))
    if (stage.is_symlink() or stage.stat().st_uid != os.getuid() or not marker.is_file()
            or marker.read_bytes() != b"argus-linux-update-v1"
            or any(p.name not in {"transaction", "download", "install"} for p in stage.iterdir())):
        raise ValueError("Unrecognized update staging directory")
    retired = stage / "install"
    if retired.exists() and (retired.is_symlink() or any(
            p.name not in files or not p.is_file() or p.is_symlink() for p in retired.iterdir())):
        raise ValueError("Update staging directory contains additional files")
    shutil.rmtree(stage)


@contextlib.contextmanager
def staging(kind, path):
    if kind == "AppImage":
        with tempfile.TemporaryDirectory(dir=path.parent, prefix=".argus-update-") as tmp:
            yield Path(tmp)
        return
    folder = path.parent
    discard_stage(folder)
    stage = staging_path(folder)
    stage.mkdir(mode=0o700)
    try:
        (stage / "transaction").write_bytes(b"argus-linux-update-v1")
        yield stage
    finally:
        discard_stage(folder)


def install(current, tag, kind, path, dev, ino):
    if kind not in ("AppImage", "run") or version(tag) <= version(current):
        raise ValueError("Unsupported update")
    folder = path.parent
    parent = folder if kind == "AppImage" else folder.parent
    with locked(parent):
        check_identity(path, dev, ino)
        release = latest()
        if release["tag_name"] != tag:
            raise ValueError("The offered release changed")
        with staging(kind, path) as stage:
            asset = stage / "download"
            download(release, kind, asset)
            if kind == "AppImage":
                verify_binary(asset)
                sync_path(asset)
                check_identity(path, dev, ino)
                os.replace(asset, path)
                sync_path(folder)
                return
            # The fixed launcher, user preferences and history live outside this directory.
            names = (*COMPANIONS, "argus")
            prepared = stage / "install"
            prepared.mkdir()
            with ZipFile(asset) as package:
                if sum(package.getinfo(n).file_size for n in names) > LIMIT * 3:
                    raise ValueError("Oversized installer contents")
                for name in names:
                    with package.open(name) as src, (prepared / name).open("xb") as dst:
                        shutil.copyfileobj(src, dst)
            verify_binary(prepared / "argus")
            check_identity(path, dev, ino)
            if (folder.is_symlink() or {p.name for p in folder.iterdir()} != set(names)
                    or any(p.is_symlink() or not p.is_file() for p in folder.iterdir())):
                raise ValueError("The install directory contains unmanaged files")
            shutil.copystat(folder, prepared)
            for name in names:
                sync_path(prepared / name)
            sync_path(prepared)
            sync_path(stage)
            exchange(prepared, folder)
            sync_path(stage)
            sync_path(parent)


def check(current, automatic):
    cache = Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache")
    if not cache.is_absolute():
        cache = Path.home() / ".cache"
    path = cache / "argus-linux" / "update-check.json"
    tag = None
    if automatic:
        try:
            checked, previous = json.loads(path.read_text())
            if 0 <= time.time() - checked < 86400:
                version(previous)
                tag = previous
        except (OSError, ValueError, TypeError):
            pass
    if tag is None:
        tag = latest()["tag_name"]
        try:
            path.parent.mkdir(parents=True, exist_ok=True)
            with tempfile.TemporaryDirectory(dir=path.parent) as tmp:
                staged = Path(tmp) / "check"
                staged.write_text(json.dumps([time.time(), tag]))
                staged.replace(path)
        except OSError:
            pass  # Checking also works on read-only profiles.
    return tag if version(tag) > version(current) else ""


def main():
    operation, current, *args = sys.argv[1:]
    if operation in ("check", "check-auto"):
        print(check(current, operation == "check-auto"))
        return
    if operation == "cleanup":
        folder = Path(args[0]).parent
        with locked(folder.parent):
            discard_stage(folder)
        return
    tag, kind, target, dev, ino = args
    if operation != "install":
        raise ValueError("Unknown operation")
    # Pin the original process before the download. Wait for its D-Bus connection
    # to close before starting the replacement, even on an especially fast PC.
    parent = os.pidfd_open(os.getppid())
    install(current, tag, kind, Path(target), int(dev), int(ino))
    if os.fork() == 0:
        os.setsid()
        null = os.open(os.devnull, os.O_RDWR)
        for fd in (0, 1, 2):
            os.dup2(null, fd)
        poll = select.poll()
        poll.register(parent, select.POLLIN)
        poll.poll()
        os.execve(target, [target], runtime_env())
    os.close(parent)


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        sys.exit(str(error))
