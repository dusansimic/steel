"""E1: insert the card, then remove it."""

from functools import partial

import gi

gi.require_version("Atspi", "2.0")

import pcsc
from a11y import wait_until
from conftest import READER
from gi.repository import Atspi

# The fictional person of the virtual card.
SECRETS = {
    "surname": "Петровић",
    "given name": "Милица",
    "personal number": "0101990710006",
    "document number": "012345678",
    "address": "Крунска 12а, Врачар, Београд",
}

EMPTY = "Insert Your ID Card"


def is_pin_or_signature(entry):
    """VERIFY or CHANGE REFERENCE DATA with data, or a signature."""
    # The log has a `pin` key for each command that carries a PIN.
    return "pin" in entry or entry["header"][2:4] in ("24", "2A")


def card_is_free():
    with pcsc.connection(READER, pcsc.SHARE_EXCLUSIVE) as result:
        return result == pcsc.SUCCESS


def test_read_and_remove(steel, virtual_card):
    app = steel()
    window = app.window
    window.wait_for(EMPTY)

    card = virtual_card()
    for name, value in SECRETS.items():
        wait_until(f"the window shows the {name}", partial(window.shows, value))
    photo = wait_until(
        "the photo",
        lambda: window.find("Photo of the card holder", Atspi.Role.IMAGE),
    )
    size = photo.get_extents(Atspi.CoordType.WINDOW)
    assert size.width > 50 and size.height > 50, "the photo is too small"
    for label in (
        "Copy Personal Number",
        "Copy Document Number",
        "Copy Address",
        "Main Menu",
    ):
        assert window.holds(label), f"no button {label!r}"
    app.screenshot("card")

    # The certificates come last, so the read is complete after them.
    window.press("alt+2")
    window.wait_for("Login")
    window.wait_for("Signature")
    app.screenshot("sign-in")

    # Another program can take the card now: Steel released it.
    wait_until("Steel releases the card", card_is_free)
    # The check above can see a program that holds the card.
    with pcsc.connection(READER, pcsc.SHARE_SHARED) as result:
        assert result == pcsc.SUCCESS, "no second connection"
        assert not card_is_free(), "the check does not see a connection"

    window.press("alt+1")
    card.remove()
    window.wait_for(EMPTY)
    for name, value in SECRETS.items():
        assert not window.holds(value), f"the {name} stays after the removal"
    app.screenshot("removed")

    commands = card.commands()
    assert commands, "the card received no command"
    assert not any(map(is_pin_or_signature, commands)), "a PIN or signature command"

    log = app.log.read_text()
    assert "state: card" in log, "the app does not log its states"
    for name, value in SECRETS.items():
        assert value not in log, f"the {name} is in the log"
