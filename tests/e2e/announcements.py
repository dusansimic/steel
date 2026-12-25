"""Prints each text that the apps ask a screen reader to say, one in each line.
It has its own main loop, so it runs on its own."""

import json

import gi

gi.require_version("Atspi", "2.0")

from gi.repository import Atspi

listener = Atspi.EventListener.new(
    lambda event: print(json.dumps(event.any_data), flush=True)
)
listener.register("object:announcement")
print(json.dumps("listening"), flush=True)
Atspi.event_main()
