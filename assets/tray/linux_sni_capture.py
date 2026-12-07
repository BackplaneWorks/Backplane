#!/usr/bin/env python3
"""Real Linux SNI (StatusNotifierWatcher + StatusNotifierHost + GTK3 Menu) live capture harness.

Connects over a private D-Bus session bus (dbus-run-session) and renders on a private Xvfb display:
1. Registers org.kde.StatusNotifierWatcher on the session bus.
2. Waits for backplane-hub to call RegisterStatusNotifierItem.
3. Fetches live org.kde.StatusNotifierItem properties (IconPixmap, ToolTip, Status, Menu)
   and com.canonical.dbusmenu GetLayout directly from backplane-hub over D-Bus.
4. Renders the real received IconPixmap in a GTK3 top bar and pops open the real GTK3 menu
   populated from the hub's GetLayout response, then captures a PNG screenshot with `import`.
"""
from __future__ import annotations

import argparse
import os
import subprocess
import sys
import time
from pathlib import Path

import dbus
import dbus.mainloop.glib
import dbus.service
import gi

gi.require_version("Gdk", "3.0")
gi.require_version("GdkPixbuf", "2.0")
gi.require_version("Gtk", "3.0")
from gi.repository import Gdk, GdkPixbuf, GLib, Gtk


WATCHER_BUS = "org.kde.StatusNotifierWatcher"
WATCHER_PATH = "/StatusNotifierWatcher"
WATCHER_IFACE = "org.kde.StatusNotifierWatcher"
SNI_IFACE = "org.kde.StatusNotifierItem"
DBUSMENU_IFACE = "com.canonical.dbusmenu"


class StatusNotifierWatcher(dbus.service.Object):
    def __init__(self, bus: dbus.SessionBus, on_register):
        self._bus_name = dbus.service.BusName(WATCHER_BUS, bus)
        super().__init__(bus, WATCHER_PATH)
        self._items: list[str] = []
        self._on_register = on_register

    @dbus.service.method(WATCHER_IFACE, in_signature="s", out_signature="", sender_keyword="sender")
    def RegisterStatusNotifierItem(self, service: str, sender=None):
        # Accept either bus name or object path per SNI spec
        if service.startswith("/"):
            item_bus = sender or ""
            item_path = service
        else:
            item_bus = service
            item_path = "/StatusNotifierItem"
        entry = f"{item_bus}{item_path}"
        if entry not in self._items:
            self._items.append(entry)
        self.StatusNotifierItemRegistered(entry)
        GLib.idle_add(self._on_register, item_bus, item_path)

    @dbus.service.method(WATCHER_IFACE, in_signature="s", out_signature="")
    def RegisterStatusNotifierHost(self, service: str):
        pass

    @dbus.service.signal(WATCHER_IFACE, signature="s")
    def StatusNotifierItemRegistered(self, service: str):
        pass

    @dbus.service.signal(WATCHER_IFACE, signature="s")
    def StatusNotifierItemUnregistered(self, service: str):
        pass

    @dbus.service.method(dbus.PROPERTIES_IFACE, in_signature="ss", out_signature="v")
    def Get(self, interface: str, prop: str):
        if prop == "RegisteredStatusNotifierItems":
            return dbus.Array(self._items, signature="s")
        if prop == "IsStatusNotifierHostRegistered":
            return dbus.Boolean(True)
        if prop == "ProtocolVersion":
            return dbus.Int32(0)
        return ""

    @dbus.service.method(dbus.PROPERTIES_IFACE, in_signature="s", out_signature="a{sv}")
    def GetAll(self, interface: str):
        return {
            "RegisteredStatusNotifierItems": dbus.Array(self._items, signature="s"),
            "IsStatusNotifierHostRegistered": dbus.Boolean(True),
            "ProtocolVersion": dbus.Int32(0),
        }


def argb32_to_pixbuf(w: int, h: int, argb_bytes: bytes) -> GdkPixbuf.Pixbuf:
    """Convert SNI big-endian ARGB32 bytes to GdkPixbuf RGBA."""
    rgba = bytearray(w * h * 4)
    for i in range(0, w * h * 4, 4):
        a = argb_bytes[i]
        r = argb_bytes[i + 1]
        g = argb_bytes[i + 2]
        b = argb_bytes[i + 3]
        rgba[i] = r
        rgba[i + 1] = g
        rgba[i + 2] = b
        rgba[i + 3] = a
    gbytes = GLib.Bytes.new(bytes(rgba))
    return GdkPixbuf.Pixbuf.new_from_bytes(
        gbytes, GdkPixbuf.Colorspace.RGB, True, 8, w, h, w * 4
    )


def apply_panel_css(dark: bool) -> None:
    css = (
        """
        window, .bar { background-color: #1c1e1a; color: #e6e9de; font-family: "DejaVu Sans", sans-serif; font-size: 12px; }
        menu { background-color: #232621; color: #e6e9de; border: 1px solid #3c4138; padding: 4px 0; }
        menuitem { padding: 5px 14px; }
        menuitem:disabled label { color: #98a090; font-weight: 600; }
        menuitem:hover { background-color: #343930; }
        separator { background-color: #3c4138; min-height: 1px; margin: 4px 8px; }
        """
        if dark
        else """
        window, .bar { background-color: #f3f4f6; color: #111410; font-family: "DejaVu Sans", sans-serif; font-size: 12px; }
        menu { background-color: #ffffff; color: #111410; border: 1px solid #d1d5db; padding: 4px 0; }
        menuitem { padding: 5px 14px; }
        menuitem:disabled label { color: #6b7280; font-weight: 600; }
        menuitem:hover { background-color: #e5e7eb; }
        separator { background-color: #e5e7eb; min-height: 1px; margin: 4px 8px; }
        """
    )
    provider = Gtk.CssProvider()
    provider.load_from_data(css.encode("utf-8"))
    Gtk.StyleContext.add_provider_for_screen(
        Gdk.Screen.get_default(), provider, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION
    )


def build_gtk_menu(layout_node) -> Gtk.Menu:
    menu = Gtk.Menu()
    _item_id, _props, children = layout_node
    for child in children:
        cid, cprops, _sub = child
        ctype = str(cprops.get("type", "standard"))
        visible = bool(cprops.get("visible", True))
        if not visible:
            continue
        if ctype == "separator":
            menu.append(Gtk.SeparatorMenuItem())
            continue
        label = str(cprops.get("label", ""))
        enabled = bool(cprops.get("enabled", True))
        toggle_type = str(cprops.get("toggle-type", ""))
        toggle_state = int(cprops.get("toggle-state", -1))
        if toggle_type == "checkmark":
            mi = Gtk.CheckMenuItem(label=label)
            mi.set_active(toggle_state == 1)
        else:
            mi = Gtk.MenuItem(label=label)
        mi.set_sensitive(enabled)
        menu.append(mi)
    menu.show_all()
    return menu


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", required=True, help="Output PNG path")
    ap.add_argument("--theme", choices=["dark", "light"], default="dark")
    ap.add_argument("--timeout", type=float, default=15.0)
    ap.add_argument("--ready-file", default="", help="Write READY once watcher is registered on D-Bus")
    args = ap.parse_args()

    dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
    bus = dbus.SessionBus()

    apply_panel_css(args.theme == "dark")

    win = Gtk.Window(title="Backplane Linux SNI Panel")
    win.set_default_size(640, 420)
    win.set_decorated(False)
    win.move(0, 0)

    outer = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
    bar = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
    bar.get_style_context().add_class("bar")
    bar.set_size_request(640, 32)
    bar.set_margin_start(12)
    bar.set_margin_end(12)

    left_lbl = Gtk.Label(label="Linux Desktop Panel (StatusNotifierHost · Xvfb)")
    left_lbl.set_xalign(0.0)
    bar.pack_start(left_lbl, True, True, 0)

    tray_btn = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
    tray_img = Gtk.Image()
    tray_tip = Gtk.Label(label="Waiting for hub…")
    tray_btn.pack_start(tray_img, False, False, 0)
    tray_btn.pack_start(tray_tip, False, False, 0)
    bar.pack_end(tray_btn, False, False, 0)

    outer.pack_start(bar, False, False, 0)
    spacer = Gtk.DrawingArea()
    outer.pack_start(spacer, True, True, 0)
    win.add(outer)
    win.show_all()

    state = {"captured": False, "menu": None}

    def do_capture():
        subprocess.run(["import", "-window", "root", args.out], check=True)
        print(f"CAPTURED {args.out}", flush=True)
        state["captured"] = True
        Gtk.main_quit()
        return False

    def on_register(item_bus: str, item_path: str):
        try:
            proxy = bus.get_object(item_bus, item_path)
            props = dbus.Interface(proxy, dbus.PROPERTIES_IFACE)
            pixmaps = props.Get(SNI_IFACE, "IconPixmap")
            tooltip = props.Get(SNI_IFACE, "ToolTip")
            menu_path = str(props.Get(SNI_IFACE, "Menu"))

            # Pick the 22px (or closest) pixmap shipped by backplane-hub
            chosen = None
            for w, h, raw in pixmaps:
                if chosen is None or abs(int(w) - 22) < abs(int(chosen[0]) - 22):
                    chosen = (int(w), int(h), bytes(raw))
            if chosen:
                pb = argb32_to_pixbuf(chosen[0], chosen[1], chosen[2])
                tray_img.set_from_pixbuf(pb)

            tip_title = str(tooltip[2]) if len(tooltip) >= 3 else "Backplane"
            tray_tip.set_text(tip_title)

            menu_proxy = bus.get_object(item_bus, menu_path)
            menu_iface = dbus.Interface(menu_proxy, DBUSMENU_IFACE)
            _rev, layout = menu_iface.GetLayout(dbus.Int32(0), dbus.Int32(-1), dbus.Array([], signature="s"))

            menu = build_gtk_menu(layout)
            state["menu"] = menu

            def popup_and_shot():
                rect = Gdk.Rectangle()
                rect.x = 460
                rect.y = 32
                rect.width = 24
                rect.height = 1
                menu.popup_at_rect(
                    win.get_window(),
                    rect,
                    Gdk.Gravity.SOUTH_EAST,
                    Gdk.Gravity.NORTH_EAST,
                    None,
                )
                GLib.timeout_add(450, do_capture)
                return False

            GLib.timeout_add(300, popup_and_shot)
        except Exception as e:
            print(f"SNI_ERROR: {e}", file=sys.stderr, flush=True)
            Gtk.main_quit()
        return False

    _watcher = StatusNotifierWatcher(bus, on_register)
    if args.ready_file:
        Path(args.ready_file).write_text("READY\n")
    print("WATCHER_READY", flush=True)

    def on_timeout():
        if not state["captured"]:
            print("TIMEOUT waiting for StatusNotifierItem", file=sys.stderr, flush=True)
            Gtk.main_quit()
        return False

    GLib.timeout_add(int(args.timeout * 1000), on_timeout)
    Gtk.main()
    return 0 if state["captured"] else 1


if __name__ == "__main__":
    sys.exit(main())
