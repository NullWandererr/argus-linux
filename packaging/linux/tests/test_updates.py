"""Regression cases for the Linux release channel and the replacement of user installs."""
import contextlib
import fcntl
import hashlib
import importlib.util
import io
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile

src = Path(__file__).resolve().parents[3] / "src-gpui/src/linux/updater.py"
spec = importlib.util.spec_from_file_location("argus_updater", src)
u = importlib.util.module_from_spec(spec)
spec.loader.exec_module(u)
CURRENT = "linux-0.1.0-alpha.1-r6"
NEXT = "linux-0.1.0-alpha.1-r7"


def metadata(kind, content):
    name = f"Argus-Linux-0.1.0-alpha.1-r7-x86_64.{kind}"
    asset = {"name": name, "size": len(content), "state": "uploaded",
             "digest": "sha256:" + hashlib.sha256(content).hexdigest(),
             "browser_download_url": f"https://github.com/{u.REPO}/releases/download/{NEXT}/{name}"}
    return {"draft": False, "prerelease": False, "tag_name": NEXT, "assets": [asset]}


class Updates(unittest.TestCase):
    def setUp(self):
        self.stack = contextlib.ExitStack()
        self.addCleanup(self.stack.close)
        self.root = Path(self.stack.enter_context(tempfile.TemporaryDirectory())) / "argus-linux-preview"
        self.root.mkdir()
        self.target = self.root / "argus"
        self.target.write_bytes(b"old")
        self.info = self.target.stat()
        self.old = self.info.st_dev, self.info.st_ino

    def serve(self, kind, payload, wire=None):
        release = metadata(kind, payload)
        self.stack.enter_context(patch.object(u, "latest", return_value=release))
        self.stack.enter_context(patch.object(u, "fetch", side_effect=lambda url: io.BytesIO(payload if wire is None else wire)))
        return release["assets"][0]

    def apply(self, kind="AppImage", tag=NEXT):
        u.install(CURRENT, tag, kind, self.target, *self.old)

    def test_numeric_versions(self):
        self.assertGreater(u.version(NEXT[:-1] + "10"), u.version(NEXT))
        self.assertGreater(u.version("linux-0.1.0-r1"), u.version(NEXT))
        self.assertGreater(u.version("linux-0.2.0-beta.1-r1"), u.version(NEXT))
        with self.assertRaises(ValueError):
            u.version("intel-xe-test-827035ce")

    def test_daily_cache_and_manual_refresh(self):
        with patch.dict(os.environ, XDG_CACHE_HOME=str(self.root)), patch.object(u, "latest", return_value={"tag_name":NEXT}) as request:
            self.assertEqual(u.check(CURRENT, True), NEXT)
            self.assertEqual(u.check(CURRENT, True), NEXT)
            request.assert_called_once()
            self.assertEqual(u.check(CURRENT, False), NEXT)
            self.assertEqual(request.call_count, 2)
            self.assertEqual(u.check(NEXT, True), "")

    def test_draft_and_test_build_skip_channel(self):
        import json
        for draft, prerelease in ((False, True), (True, False)):
            response = {"tag_name": NEXT, "draft": draft, "prerelease": prerelease}
            with patch.object(u, "fetch", return_value=io.BytesIO(json.dumps(response).encode())), self.assertRaises(ValueError):
                u.latest()

    def test_equal_or_older_cannot_install(self):
        for tag in (CURRENT, CURRENT[:-1] + "5"):
            with self.assertRaises(ValueError):
                self.apply(tag=tag)

    def test_offline(self):
        with patch.object(u, "fetch", side_effect=OSError("offline")), self.assertRaises(OSError):
            self.apply()
        self.assertEqual(self.target.read_bytes(), b"old")

    def test_partial_corrupt_and_excess_bytes(self):
        for wire in (b"sh", b"xrong", b"excess"):
            with self.subTest(wire=wire):
                with patch.object(u, "latest", return_value=metadata("AppImage", b"right")), \
                     patch.object(u, "fetch", return_value=io.BytesIO(wire)), self.assertRaises(ValueError):
                    self.apply()
                self.assertEqual(self.target.read_bytes(), b"old")
                self.assertEqual(list(self.root.iterdir()), [self.target])

    def test_changed_release_requires_fresh_confirmation(self):
        with patch.object(u, "latest", return_value={"tag_name": NEXT[:-1] + "8"}), self.assertRaises(ValueError):
            self.apply()

    def test_wrong_asset_url(self):
        self.serve("AppImage", b"content")["browser_download_url"] = "https://example.org/content"
        with self.assertRaises(ValueError):
            self.apply()

    def test_replaced_target(self):
        newer = self.root / "new"
        newer.write_text("installed elsewhere")
        newer.replace(self.target)
        with self.assertRaises(ValueError):
            self.apply()
        self.assertEqual(self.target.read_text(), "installed elsewhere")

    def test_another_installer_is_busy(self):
        fd = os.open(self.root, os.O_RDONLY)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX)
            with self.assertRaises(BlockingIOError):
                self.apply()
        finally:
            os.close(fd)

    def test_snapshot_failure(self):
        self.serve("AppImage", b"#!/bin/sh\nexit 1\n")
        with self.assertRaises(u.subprocess.CalledProcessError):
            self.apply()
        self.assertEqual(self.target.stat().st_ino, self.info.st_ino)

    def test_symlink_survives_atomic_switch(self):
        shortcut = self.root / "Argus.AppImage"
        shortcut.symlink_to(self.target)
        new = b"#!/bin/sh\ntest \"$1\" = --snapshot\n"
        self.serve("AppImage", new)
        self.apply()
        self.assertTrue(shortcut.is_symlink())
        self.assertEqual(shortcut.read_bytes(), new)

    def package(self):
        buffer = io.BytesIO()
        with ZipFile(buffer, "w") as archive:
            for name in u.COMPANIONS:
                archive.writestr(name, "new resource")
                (self.root / name).write_text("old resource")
            archive.writestr("argus", "#!/bin/sh\nexit 0\n")
        self.serve("run", buffer.getvalue())

    def test_directory_exchange_failure(self):
        self.package()
        with patch.object(u, "exchange", side_effect=OSError("read-only target")), self.assertRaises(OSError):
            self.apply("run")
        self.assertEqual(self.target.read_bytes(), b"old")
        for name in u.COMPANIONS:
            self.assertEqual((self.root / name).read_text(), "old resource")

    def test_run_keeps_unmanaged_files(self):
        self.package()
        (self.root / "user-file").write_bytes(b"keep")
        with self.assertRaises(ValueError):
            self.apply("run")
        self.assertEqual(self.target.read_bytes(), b"old")
        self.assertEqual((self.root / "user-file").read_bytes(), b"keep")

    def test_destination_replaced_during_download(self):
        self.serve("AppImage", b"script")
        def changed(_):
            other = self.root / "other"
            other.write_bytes(b"changed while downloading")
            other.replace(self.target)
        with patch.object(u, "verify_binary", side_effect=changed), self.assertRaises(ValueError):
            self.apply()
        self.assertEqual(self.target.read_bytes(), b"changed while downloading")

    def test_kill_before_and_after_atomic_commit(self):
        import signal
        self.package()
        commit = u.exchange
        for after in (False, True):
            with self.subTest(after=after):
                child = os.fork()
                if child == 0:
                    def kill(left, right):
                        if after:
                            commit(left, right)
                        os.kill(os.getpid(), signal.SIGKILL)
                    with patch.object(u, "exchange", side_effect=kill):
                        self.apply("run")
                    os._exit(10)
                _, result = os.waitpid(child, 0)
                self.assertEqual(os.waitstatus_to_exitcode(result), -signal.SIGKILL)
                self.assertEqual(self.target.read_bytes(), b"#!/bin/sh\nexit 0\n" if after else b"old")
                for name in u.COMPANIONS:
                    self.assertEqual((self.root / name).read_text(), "new resource" if after else "old resource")
                self.assertTrue(u.staging_path(self.root).exists())
                u.discard_stage(self.root)
                self.assertFalse(u.staging_path(self.root).exists())
