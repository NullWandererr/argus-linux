"""Register a minimal StatusNotifierWatcher on the probe's private session bus."""
import sys
from pathlib import Path
from gi.repository import Gio, GLib

items, ready = map(Path, sys.argv[1:])
bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
name = "org.kde.StatusNotifierWatcher"
xml = f"""<node><interface name="{name}"><method name="RegisterStatusNotifierItem">
            <arg type="s" direction="in"/></method></interface></node>"""


def register(connection, sender, path, interface, method, args, invocation):
    with items.open("a") as out:
        print(sender, file=out)
    invocation.return_value(None)


bus.register_object("/StatusNotifierWatcher", Gio.DBusNodeInfo.new_for_xml(xml).interfaces[0],
                    register, None, None)
Gio.bus_own_name_on_connection(bus, name, Gio.BusNameOwnerFlags.NONE,
                               lambda *_: ready.touch(), None)
GLib.MainLoop().run()
