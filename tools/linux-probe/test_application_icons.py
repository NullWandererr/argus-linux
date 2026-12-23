"""Regression tests for launcher identity in application_icons.py.

Every launcher and program is created in a private temporary folder, so the
result does not depend on the applications or interpreters of the host.

    python3 -I tools/linux-probe/test_application_icons.py
"""
import importlib.util
import os
import shutil
import tempfile
import unittest
from pathlib import Path

SOURCE = Path(__file__).resolve().parents[2] / "src-gpui/src/linux/application_icons.py"
_spec = importlib.util.spec_from_file_location("application_icons", SOURCE)
icons = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(icons)
Gio = icons.Gio


class LauncherIdentity(unittest.TestCase):
    def setUp(self):
        self.root = Path(tempfile.mkdtemp(prefix="argus-icons-"))
        self.addCleanup(shutil.rmtree, self.root)
        self.count = 0

    def program(self, relative):
        path = self.root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("#!/bin/sh\nexit 0\n")
        path.chmod(0o755)
        return str(path)

    def launcher(self, exec_value):
        self.count += 1
        path = self.root / "applications" / f"argus-probe-{self.count}.desktop"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(
            f"[Desktop Entry]\nType=Application\nName=Probe\nExec={exec_value}\n"
        )
        info = Gio.DesktopAppInfo.new_from_filename(str(path))
        self.assertIsNotNone(info, f"GIO rejected Exec={exec_value}")
        return info

    def test_plain_and_quoted_launchers_keep_their_identity(self):
        simple = self.program("bin/argus-probe")
        spaced = self.program("my tools/argus probe")
        cases = [
            (simple, simple),
            (f'"{simple}" --flag %U', simple),
            (f'"{spaced}" %f', spaced),
        ]
        for exec_value, expected in cases:
            with self.subTest(exec_value=exec_value):
                self.assertEqual(
                    icons.executable(self.launcher(exec_value)),
                    os.path.realpath(expected),
                )

    def test_escapes_inside_quotes_follow_the_desktop_entry_format(self):
        odd = self.program("odd $dir/argus-probe")
        # The file holds \\$ : the key file turns it into \$ and the Exec
        # quoting rules into a literal $.
        exec_value = '"' + odd.replace("$", "\\\\$") + '"'
        self.assertEqual(icons.executable(self.launcher(exec_value)), os.path.realpath(odd))

    def test_interpreters_and_shared_launchers_stay_excluded(self):
        for relative in ("bin/python3", "my tools/bash", "bin/env", "bin/AppRun"):
            path = self.program(relative)
            variants = [f'"{path}" script']
            if " " not in path:
                variants.append(f"{path} script")
            for exec_value in variants:
                with self.subTest(exec_value=exec_value):
                    self.assertIsNone(icons.executable(self.launcher(exec_value)))


if __name__ == "__main__":
    unittest.main()
