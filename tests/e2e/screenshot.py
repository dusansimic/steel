"""Saves the X screen to a PNG file. It needs GTK 3, so it runs on its own."""

import sys

import gi

gi.require_version("Gdk", "3.0")

from gi.repository import Gdk

root = Gdk.get_default_root_window()
image = Gdk.pixbuf_get_from_window(root, 0, 0, root.get_width(), root.get_height())
image.savev(sys.argv[1], "png", [], [])
