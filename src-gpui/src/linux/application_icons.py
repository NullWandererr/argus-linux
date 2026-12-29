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


def publishers(roots, languages):
    by_desktop = {}
    for root in roots:
        for directory in ("metainfo", "appdata"):
            for path in sorted((Path(root) / directory).glob("*.xml")):
                try:
                    doc = ElementTree.parse(path).getroot()
                except (OSError, ElementTree.ParseError):
                    continue
                names = doc.findall("developer/name") or doc.findall("developer_name")
                labels = {n.get("{http://www.w3.org/XML/1998/namespace}lang"): n.text.strip()
                          for n in names if n.text and n.text.strip()}
                label = next((labels[lang] for lang in (*languages, None) if lang in labels), None)
                if label:
                    ids = [e.text.strip() for e in doc.findall("launchable[@type='desktop-id']")
                           if e.text and e.text.strip()]
                    if not ids and path.name.endswith((".metainfo.xml", ".appdata.xml")):
                        stem = path.name.rsplit(".", 2)[0]
                        ids = [stem if stem.endswith(".desktop") else stem + ".desktop"]
                    for desktop_id in ids:
                        by_desktop.setdefault(desktop_id, label)
    return by_desktop


def kde_icon_theme(roots):
    for root in roots:
        settings = GLib.KeyFile()
        try:
            settings.load_from_file(str(Path(root) / "kdeglobals"), GLib.KeyFileFlags.NONE)
            name = settings.get_string("Icons", "Theme")
            if name:
                return name
        except GLib.Error:
            continue
    return "breeze"


def utf8_text(value):
    # A native filename may contain bytes that serde_json cannot decode as a Rust string.
    if value is not None:
        try:
            value.encode("utf-8")
            return value
        except UnicodeEncodeError:
            pass
    return None


def catalog():
    theme = Gtk.IconTheme.get_default()
    if theme is None:
        return {}
    if "KDE" in os.environ.get("XDG_CURRENT_DESKTOP", "").split(":"):
        icons = kde_icon_theme([GLib.get_user_config_dir(), *GLib.get_system_config_dirs()])
        theme = Gtk.IconTheme.new()
        theme.set_custom_theme(icons)
        theme.set_search_path(Gtk.IconTheme.get_default().get_search_path())
    developers = publishers([GLib.get_user_data_dir(), *GLib.get_system_data_dirs()], GLib.get_language_names())
    entries = {}
    for entry in Gio.AppInfo.get_all():
        command = utf8_text(executable(entry))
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
        desktop_id = entry.get_id()
        info = (desktop_id, entry.get_display_name(), developers.get(desktop_id),
                utf8_text(os.path.realpath(path)) if path else None)
        canonical = command.startswith("flatpak:") and desktop_id == command.removeprefix("flatpak:") + ".desktop"
        # A visible launcher describes its program better than a hidden helper.
        # For a Flatpak suite use the exported application ID among equally visible entries.
        rank = (entry.should_show(), canonical)
        entries.setdefault(command, []).append((rank, info))
    fields = ("id", "name", "publisher", "icon")
    catalog = {}
    for key, candidates in entries.items():
        rank = max(priority for priority, _ in candidates)
        matches = [info for priority, info in candidates if priority == rank]
        # Different launchers may share a command or icon. Keep only facts they agree on.
        metadata = {}
        for field, column in zip(fields, zip(*matches)):
            values = set(column)
            metadata[field] = values.pop() if len(values) == 1 else None
        catalog[key] = metadata
    return catalog


if __name__ == "__main__":
    print(json.dumps(catalog()))
