"""Resolve the installed desktop entries against the current GTK icon theme."""
import json
import os
import shutil
from pathlib import Path
from xml.etree import ElementTree

import gi

gi.require_version("Gtk", "3.0")
from gi.repository import Gio, GLib, Gtk


def program(entry):
    """The program a launcher runs, unquoted as GIO does before launching it.

    get_executable() returns the first space-separated chunk of Exec, so a
    quoted path keeps its quotes and a path with spaces is cut. GIO launches
    with g_shell_parse_argv() on the Exec value, so the same parser gives the
    file that actually runs. %% stands for a literal percent sign.
    """
    line = entry.get_commandline()
    if line:
        try:
            parsed = GLib.shell_parse_argv(line)
        except GLib.Error:
            return None
        argv = parsed[1] if isinstance(parsed, tuple) else parsed
        return argv[0].replace("%%", "%") if argv else None
    return entry.get_executable() or None


def executable(entry):
    command = program(entry) or ""
    name = os.path.basename(command)
    if name == "flatpak":
        app = entry.get_string("X-Flatpak") if isinstance(entry, Gio.DesktopAppInfo) else None
        return "flatpak:" + app if app else None
    # Match the canonical binary, also checking aliases of shared runtimes.
    path = shutil.which(command) if command else None
    if not path:
        return None
    path = os.path.realpath(path)
    shared = {"flatpak", "env", "sh", "bash", "zsh", "fish", "dash", "wine", "wine64",
              "java", "electron", "node", "ruby", "perl", "gtk-launch", "xdg-open",
              "run.sh", "AppRun"}
    if any(n in shared or n.startswith("python") for n in (name, os.path.basename(path))):
        return None
    return path


def publisher(desktop_id):
    stem = desktop_id.removesuffix(".desktop")
    for root in [GLib.get_user_data_dir(), *GLib.get_system_data_dirs()]:
        for directory in ("metainfo", "appdata"):
            for suffix in (".metainfo.xml", ".appdata.xml"):
                try:
                    doc = ElementTree.parse(Path(root) / directory / (stem + suffix))
                except (OSError, ElementTree.ParseError):
                    continue
                names = doc.findall("developer/name") or doc.findall("developer_name")
                labels = {node.get("{http://www.w3.org/XML/1998/namespace}lang"): node.text.strip()
                          for node in names if node.text and node.text.strip()}
                for lang in [*GLib.get_language_names(), None]:
                    if lang in labels:
                        return labels[lang]


def catalog():
    theme = Gtk.IconTheme.get_default()
    if theme is None:
        return {}
    if "KDE" in os.environ.get("XDG_CURRENT_DESKTOP", "").split(":"):
        settings = GLib.KeyFile()
        # KDE stores user settings in XDG_CONFIG_HOME, independently of GTK.
        try:
            settings.load_from_file(str(Path(GLib.get_user_config_dir()) / "kdeglobals"),
                                    GLib.KeyFileFlags.NONE)
            icons = settings.get_string("Icons", "Theme")
        except GLib.Error:
            icons = "breeze"
        theme = Gtk.IconTheme.new()
        theme.set_custom_theme(icons)
        theme.set_search_path(Gtk.IconTheme.get_default().get_search_path())
    entries = {}
    for entry in Gio.AppInfo.get_all():
        command = executable(entry)
        icon = entry.get_icon()
        if not command or not entry.get_id():
            continue
        if isinstance(icon, Gio.FileIcon):
            path = icon.get_file().get_path()
        elif icon:
            info = theme.lookup_by_gicon(icon, 32, Gtk.IconLookupFlags.USE_BUILTIN)
            path = info.get_filename() if info else None
        else:
            path = None
        if not path or Path(path).suffix.lower() not in {".png", ".svg", ".jpg", ".jpeg", ".ico"} or not os.path.isfile(path):
            path = None
        info = (entry.get_id(), entry.get_display_name(), publisher(entry.get_id()),
                os.path.realpath(path) if path else None)
        entries.setdefault(command, set()).add(info)
    fields = ("id", "name", "publisher", "icon")
    catalog = {}
    for key, matches in entries.items():
        # Different launchers may share a command or icon. Keep only facts they agree on.
        metadata = {}
        for field, column in zip(fields, zip(*matches)):
            values = set(column)
            metadata[field] = values.pop() if len(values) == 1 else None
        catalog[key] = metadata
    return catalog


if __name__ == "__main__":
    print(json.dumps(catalog()))
