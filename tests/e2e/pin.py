"""PIN entries, as a person uses them, and the PIN commands of the card."""

import gi

gi.require_version("Atspi", "2.0")

from a11y import wait_until
from gi.repository import Atspi


def pin_commands(card):
    """The result of each command with a PIN that the card received."""
    return [command["pin"] for command in card.commands() if "pin" in command]


def pin_entry(app, name="PIN"):
    """The entry with this name, when it is on the screen."""
    for node in app.window.nodes():
        # A label can have the same name as its entry.
        if (
            node.get_name() == name
            and node.get_role() != Atspi.Role.LABEL
            and node.get_text_iface()
            and app.window.is_showing(node)
        ):
            return node
    return None


def type_pin(app, pin, name="PIN"):
    """Types when the entry has the focus. A key before that would be lost."""
    entry = wait_until(f"the entry {name!r}", lambda: pin_entry(app, name))
    wait_until(
        f"the focus is in the entry {name!r}",
        lambda: entry.get_state_set().contains(Atspi.StateType.FOCUSED),
    )
    app.window.type(pin)
    wait_until(
        f"the entry {name!r} has all digits",
        lambda: Atspi.Text.get_character_count(entry) == len(pin),
    )
    return entry
