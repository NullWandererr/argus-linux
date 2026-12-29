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
from unittest.mock import patch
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

    def test_publishers_use_explicit_desktop_ids_and_user_priority(self):
        for root, name in (("user", "User Team"), ("system", "System Team")):
            folder = self.root / root / "metainfo"
            folder.mkdir(parents=True)
            (folder / "org.example.Suite.metainfo.xml").write_text(
                f"<component><developer><name>{name}</name></developer>"
                '<launchable type="desktop-id">writer.desktop</launchable></component>')
        names = icons.publishers([self.root / "user", self.root / "system"], [])
        self.assertEqual(names, {"writer.desktop": "User Team"})

    def test_theme_follows_plasma_configuration_order(self):
        user, defaults = self.root / "user", self.root / "defaults"
        user.mkdir()
        defaults.mkdir()
        (user / "kdeglobals").write_text("[General]\nOther=1\n")
        (defaults / "kdeglobals").write_text("[Icons]\nTheme=TestTheme\n")
        self.assertEqual(icons.kde_icon_theme([user, defaults]), "TestTheme")
        (user / "kdeglobals").write_text("[Icons]\nTheme=MyTheme\n")
        self.assertEqual(icons.kde_icon_theme([user, defaults]), "MyTheme")

    def test_visible_and_canonical_launchers_have_priority(self):
        program = self.program("bin/flatpak")
        def app(name, extra):
            path = self.root / (name + ".desktop")
            path.write_text(f"[Desktop Entry]\nType=Application\nName={name}\nExec={program}\n"
                            f"X-Flatpak=org.example.Suite\n{extra}")
            return Gio.DesktopAppInfo.new_from_filename(str(path))
        entries = [app("org.example.Suite", ""), app("helper", "NoDisplay=true\n"),
                   app("editor", ""), app("writer", "")]
        def item(entries):
            with (patch.object(icons.Gio.AppInfo, "get_all", return_value=entries),
                  patch.object(icons.Gtk.IconTheme, "get_default", return_value=object()),
                  patch.object(icons, "publishers", return_value={}),
                  patch.dict(os.environ, XDG_CURRENT_DESKTOP="")):
                return icons.catalog()["flatpak:org.example.Suite"]
        self.assertEqual(item(entries)["id"], "org.example.Suite.desktop")
        self.assertEqual(item(entries[1:3])["id"], "editor.desktop")
        self.assertIsNone(item(entries[1:])["id"])

    def test_unrepresentable_file_names_cannot_break_the_entire_catalog(self):
        self.assertIsNone(icons.utf8_text(os.fsdecode(b"/bin/odd-\xff")))
        self.assertEqual(icons.utf8_text("/bin/é"), "/bin/é")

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
