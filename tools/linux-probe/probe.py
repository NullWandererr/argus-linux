"""Functional checks and sampling of a dedicated 1280 × 780 Argus window."""
import argparse
import json
import math
import os
from pathlib import Path
import statistics
import subprocess
import sys
import time
from contextlib import ExitStack

from Xlib import X, XK, display
from Xlib.ext import xtest


def command(*args):
    return subprocess.check_output(args, text=True, timeout=20).strip()


def wait_for(predicate, description, timeout=8):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if predicate():
            return
        time.sleep(0.05)
    raise RuntimeError(f"Timed out waiting for {description}")


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


class Probe:
    def __init__(self, binary, output, stack):
        self.output = output
        self.binary = binary
        self.stack = stack
        self.display = display.Display()
        stack.callback(self.display.close)

    def start(self):
        self.app = subprocess.Popen([self.binary], stdout=sys.stderr)
        self.stack.callback(stop, self.app)
        wid = command("xdotool", "search", "--sync", "--onlyvisible", "--name", "^Argus$")
        self.wid = wid.splitlines()[0]
        self.window = self.display.create_resource_object("window", int(self.wid))
        self.window.set_input_focus(X.RevertToParent, X.CurrentTime)
        self.display.sync()
        size = self.window.get_geometry()
        if (size.width, size.height) != (1280, 780):
            raise RuntimeError(f"Expected 1280 x 780, got {size.width} x {size.height}")
        time.sleep(2)

    def key(self, key):
        command("xdotool", "key", "--clearmodifiers", key)

    def click(self, x, y):
        command("xdotool", "mousemove", "--window", self.wid, str(x), str(y), "click", "1")

    def grab(self, box):
        return self.window.get_image(*box, X.ZPixmap, 0xffffffff).data

    def page(self, number):
        self.key(f"ctrl+{number}")
        time.sleep(0.35)

    def screenshot(self, name):
        if self.output:
            command("magick", "import", "-window", self.wid, str(self.output / (name + ".png")))

    def cpu_seconds(self):
        fields = Path(f"/proc/{self.app.pid}/stat").read_text().rsplit(")", 1)[1].split()
        return (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")

    def observe(self, box, seconds, scroll=False):
        before = self.cpu_seconds()
        start = time.monotonic()
        next_event = start
        last = self.grab(box)
        changes = 0
        while (now := time.monotonic()) - start < seconds:
            if scroll and now >= next_event:
                button = 5 if int((now - start) / 0.6) % 2 == 0 else 4
                xtest.fake_input(self.display, X.ButtonPress, button)
                xtest.fake_input(self.display, X.ButtonRelease, button)
                self.display.flush()
                next_event = now + 0.06
            image = self.grab(box)
            changes += image != last
            last = image
            time.sleep(0.003)
        elapsed = time.monotonic() - start
        return {"changes": changes, "changes_per_s": round(changes / elapsed, 1),
                "cpu_core_percent": round(100 * (self.cpu_seconds() - before) / elapsed, 1)}


HEADING = (294, 105, 124, 39)
CHART = (1060, 195, 180, 238)


def benchmark(probe):
    latencies = []
    for page in [2, 8] * 8:
        before = probe.grab(HEADING)
        start = time.monotonic()
        # Send XTEST directly so process startup is not included in the latency.
        ctrl, target = [probe.display.keysym_to_keycode(XK.string_to_keysym(k))
                        for k in ("Control_L", str(page))]
        for event, key in [(X.KeyPress, ctrl), (X.KeyPress, target),
                           (X.KeyRelease, target), (X.KeyRelease, ctrl)]:
            xtest.fake_input(probe.display, event, key)
        probe.display.sync()
        while probe.grab(HEADING) == before:
            if time.monotonic() - start > 1:
                raise RuntimeError("Tab did not update")
            time.sleep(0.001)
        latencies.append(1000 * (time.monotonic() - start))
        time.sleep(0.15)
    probe.window.warp_pointer(600, 450)
    probe.display.sync()
    time.sleep(0.25)
    scroll = probe.observe((292, 155, 90, 360), 4, scroll=True)
    probe.page(2)
    time.sleep(2)
    return {"tab_ms_median": round(statistics.median(latencies), 1),
            "tab_ms_p90": round(sorted(latencies)[math.ceil(len(latencies) * .9) - 1], 1),
            "settings_scroll": scroll, "performance_chart": probe.observe(CHART, 5)}


def check_motion(probe, enabled):
    for page in [3, 4, 5, 6, 7, 9, 1, 8]:
        probe.page(page)
    probe.key("ctrl+2")
    frames = set()
    deadline = time.monotonic() + 0.34
    while time.monotonic() < deadline:
        frames.add(probe.grab(HEADING))
        time.sleep(0.004)
    if len(frames) > 2:
        raise RuntimeError("The page heading shifted during navigation")
    time.sleep(3)
    result = probe.observe(CHART, 3)
    changes = result["changes"]
    if (enabled and changes <= 9) or (not enabled and not 1 <= changes < 9):
        raise RuntimeError(f"Unexpected chart activity for motion={enabled}: {result}")
    return {"distinct_page_frames": len(frames), "chart": result}


def check_devices(probe):
    probe.screenshot("processes")
    probe.page(2)
    headings = {"cpu": probe.grab(HEADING)}
    selections = ["cpu"]
    # This strip crosses the panel's left border, away from charts and hover effects.
    border = (271, 200, 15, 40)
    stationary = probe.grab(border)
    hardware = json.loads(command(str(probe.binary), "--snapshot"))["hardware"]
    disks = max(1, len(hardware["disks"]))
    interfaces = max(1, sum((nic / "device").exists() for nic in Path("/sys/class/net").iterdir()))
    rows = [("memory", 1), ("disk", 2), ("network", 2 + disks), ("gpu", 2 + disks + interfaces), ("cpu", 0)]
    for device, row in rows:
        if row < 8:
            probe.click(112, 110 + 77 * row)
        else:
            # The Processes band also opens devices below the visible rail.
            probe.page(1)
            band = ["cpu", "memory", "disk", "network", "gpu"].index(device)
            count = 4 + max(1, len(hardware["gpus"]))
            probe.click(int(12 + (band + 0.5) * 1256 / count), 130)
        deadline = time.monotonic() + 0.3
        while time.monotonic() < deadline:
            if probe.grab(border) != stationary:
                raise RuntimeError(f"The performance panel moved while selecting {device}")
            time.sleep(0.004)
        heading = probe.grab(HEADING)
        if device in headings and heading != headings[device]:
            raise RuntimeError(f"Device selection did not return to {device}")
        headings[device] = heading
        selections.append(device)
        probe.screenshot(device)
        if (device == "disk" and disks > 1 or device == "network" and interfaces > 1) and row < 7:
            identity = (850, 112, 399, 32)
            first = probe.grab(identity)
            probe.click(112, 110 + 77 * (row + 1))
            wait_for(lambda: probe.grab(identity) != first, f"second {device} identity")
            probe.screenshot(device + "-2")
            probe.click(112, 110 + 77 * row)
            wait_for(lambda: probe.grab(identity) == first, f"first {device} identity")
        if device == "gpu" and hardware["gpus"]:
            info = (297, 585, 330, 22)
            edge = (315, 193, 240, 2)
            closed, chart = probe.grab(info), probe.grab(edge)
            probe.click(381, 566)
            wait_for(lambda: probe.grab(info) != closed, "GPU device information")
            if probe.grab(edge) != chart:
                raise RuntimeError("The GPU chart moved when opening device information")
            probe.screenshot("gpu-information")
            probe.click(381, 566)
            wait_for(lambda: probe.grab(info) == closed, "collapsed GPU device information")
    if len(set(headings.values())) != 5:
        raise RuntimeError("Expected five distinct performance headings")
    total = probe.grab((315, 193, 240, 2))
    probe.click(535, 126)
    wait_for(lambda: probe.grab((315, 193, 240, 2)) != total, "logical processor charts")
    probe.screenshot("logical-cpu")
    probe.click(410, 126)
    wait_for(lambda: probe.grab((315, 193, 240, 2)) == total, "overall CPU chart")
    return {"device_selection": selections}


def check_section_links(probe):
    heading_box = (255, 98, 380, 35)
    for page, count in [(7, 5), (8, 6)]:
        probe.page(page)

        def marker(row):
            return probe.grab((32, 148 + row * 40, 1, 1))

        selected = marker(0)
        if marker(1) == selected:
            raise RuntimeError("Could not distinguish the selected section")
        headings = {0: probe.grab(heading_box)}
        for row in [*reversed(range(count)), *range(1, count)]:
            before = probe.grab(heading_box)
            probe.click(96, 148 + row * 40)
            wait_for(lambda: marker(row) == selected and probe.grab(heading_box) != before,
                     f"section {row} of page {page}")
            heading = probe.grab(heading_box)
            if headings.setdefault(row, heading) != heading:
                raise RuntimeError("Revisiting a section showed a different heading")
        if len(set(headings.values())) != count:
            raise RuntimeError("Two section links showed the same heading")
        command("xdotool", "mousemove", "--window", probe.wid, "650", "400",
                "click", "--repeat", "50", "--delay", "12", "4")
        wait_for(lambda: marker(0) == selected and probe.grab(heading_box) == headings[0],
                 "first section after scrolling back up")

    probe.key("ctrl+f")
    command("xdotool", "type", "anima")
    wait_for(lambda: marker(0) == selected and probe.grab(heading_box) == headings[count - 1],
             "filtered settings section")
    return {"component_sections": 5, "settings_sections": 6, "search": True}


def check_controls(probe, prefs):
    subprocess.run([probe.binary], check=True, timeout=8)
    windows = command("xdotool", "search", "--onlyvisible", "--name", "^Argus$").splitlines()
    if windows != [probe.wid] or probe.app.poll() is not None:
        raise RuntimeError("Launching Argus again did not reuse the original window")
    entry = Path(os.environ["XDG_CONFIG_DIRS"]) / "autostart/argus-fixture.desktop"
    override = prefs.parents[1] / "autostart" / entry.name
    entry.parent.mkdir(parents=True)
    # A stale autostart symlink must not hide the valid entries on the page.
    (entry.parent / "stale.desktop").symlink_to(entry.parent / "removed.desktop")
    entry.write_text("[Desktop Entry]\nType=Application\nName=Argus Test\nExec=/bin/true\n")
    probe.page(4)
    probe.click(425, 143)
    wait_for(lambda: override.exists() and "Hidden=true" in override.read_text(), "startup off")
    probe.click(425, 143)
    wait_for(lambda: "Hidden=false" in override.read_text(), "startup on")
    if "Hidden" in entry.read_text():
        raise RuntimeError("The original startup entry was changed")
    probe.page(8)
    probe.click(1144, 241)
    wait_for(lambda: json.loads(prefs.read_text()).get("theme") == "light", "saved theme")
    probe.page(7)
    probe.click(1220, 295)
    wait_for(lambda: json.loads(prefs.read_text()).get("desktop"), "desktop monitor")
    command("xdotool", "search", "--sync", "--onlyvisible", "--name", "Monitor")
    command("xdotool", "windowfocus", probe.wid)
    probe.click(1220, 295)
    wait_for(lambda: not json.loads(prefs.read_text()).get("desktop"), "monitor off")
    probe.click(1220, 172)
    probe.click(1220, 415)
    seen = prefs.parent / "watcher-items"
    wait_for(lambda: seen.exists() and len(set(seen.read_text().splitlines())) == 2, "tray items")
    for sender in set(seen.read_text().splitlines()):
        reply = command("gdbus", "call", "--session", "--dest", sender, "--object-path",
                        "/StatusNotifierItem", "--method", "org.freedesktop.DBus.Properties.Get",
                        "org.kde.StatusNotifierItem", "Id")
        if "argus" not in reply:
            raise RuntimeError(f"Unexpected tray item {reply}")
        command("gdbus", "call", "--session", "--dest", sender, "--object-path",
                "/StatusNotifierItem", "--method", "org.kde.StatusNotifierItem.ProvideXdgActivationToken",
                "argus-probe")
        command("gdbus", "call", "--session", "--dest", sender, "--object-path",
                "/StatusNotifierItem", "--method", "org.kde.StatusNotifierItem.Activate", "0", "0")
    return {"controls": ["single-instance", "startup", "theme", "monitor", "tray", "panel"]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("mode", choices=["benchmark", "motion-on", "motion-off", "devices", "controls", "sections"])
    parser.add_argument("--output", type=Path, help="directory for device screenshots")
    args = parser.parse_args()
    if not os.environ.get("ARGUS_PROBE_SESSION"):
        parser.error("Use run.sh for an isolated display and session bus")
    if args.output:
        args.output.mkdir(parents=True, exist_ok=True)
    prefs = Path(os.environ["XDG_CONFIG_HOME"]) / "argus-linux/settings.json"
    prefs.parent.mkdir()
    enabled = args.mode != "motion-off"
    prefs.write_text(json.dumps({"motion": enabled, "chart_motion": enabled}))
    with ExitStack() as stack:
        if args.mode == "controls":
            ready = prefs.parent / "watcher-ready"
            watcher = subprocess.Popen([sys.executable, Path(__file__).with_name("watcher.py"),
                                        prefs.parent / "watcher-items", ready])
            stack.callback(stop, watcher)
            wait_for(ready.exists, "isolated tray watcher")
        probe = Probe(args.binary.resolve(), args.output, stack)
        probe.start()
        if args.mode == "benchmark":
            result = benchmark(probe)
        elif args.mode == "devices":
            result = check_devices(probe)
        elif args.mode == "controls":
            result = check_controls(probe, prefs)
        elif args.mode == "sections":
            result = check_section_links(probe)
        else:
            result = check_motion(probe, enabled)
        if probe.app.poll() is not None:
            raise RuntimeError(f"Argus exited with status {probe.app.returncode}")
        print(json.dumps(result))


if __name__ == "__main__":
    main()
