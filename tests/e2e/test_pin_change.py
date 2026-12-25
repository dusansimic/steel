"""The PIN change in the app, and then a signature with the card."""

import time

import gi

gi.require_version("Atspi", "2.0")

from a11y import wait_until
from eporezi import assert_signature
from gi.repository import Atspi
from pin import pin_commands, type_pin
from test_signing import LOGIN, LOGIN_DIALOG, PIN, enter_pin, shows_part, start

NEW_PIN = "246813"
WRONG_PIN = "4321"

VERIFY = "00200080"
CHANGE = "00240080"


def pin_headers(card):
    return [command["header"] for command in card.commands() if "pin" in command]


def focus_row(app, name):
    """Moves the focus with Tab, as a keyboard user does."""

    def focused():
        return any(
            node.get_name() == name
            and node.get_state_set().contains(Atspi.StateType.FOCUSED)
            for node in app.window.nodes()
        )

    for _ in range(30):
        app.window.press("Tab")
        time.sleep(0.2)
        if focused():
            return
    raise AssertionError(f"Tab does not reach {name!r}")


def change_pin(app, old, new):
    """Opens the dialog in the Sign In view and fills it."""
    app.window.press("alt+2")
    app.window.wait_for("Change PIN…")
    focus_row(app, "Change PIN…")
    app.window.press("Return")
    app.window.wait_for("Change PIN")
    entries = []
    for number, (name, pin) in enumerate(
        [("Current PIN", old), ("New PIN", new), ("New PIN again", new)]
    ):
        if number:
            app.window.press("Tab")
        entries.append(type_pin(app, pin, name))
    for entry in entries:
        texts = app.window.texts_of(entry)
        assert not any(old in text or new in text for text in texts), (
            "a screen reader can read a PIN"
        )
    app.screenshot("change-dialog")
    app.window.press("Return")


def test_change_the_pin(steel, virtual_card, portal, output):
    app, card = start(steel, virtual_card)

    change_pin(app, PIN, NEW_PIN)

    shows_part(app, "PIN changed")
    app.screenshot("changed")
    assert pin_headers(card) == [VERIFY, CHANGE]
    assert pin_commands(card) == ["correct", "correct"]

    # The card accepts the new PIN for a signature.
    page = portal()
    page.login()
    enter_pin(app, LOGIN_DIALOG, NEW_PIN)
    result = page.result()
    assert result["status"] == 0, result
    assert_signature(result["xml"], LOGIN, output)
    assert pin_commands(card) == ["correct"] * 3
    app.assert_log_is_clean()


def test_change_with_a_wrong_pin(steel, virtual_card, portal, output):
    app, card = start(steel, virtual_card)

    change_pin(app, WRONG_PIN, NEW_PIN)

    app.window.wait_for("Wrong PIN")
    shows_part(app, "The PIN did not change.")
    app.screenshot("wrong-pin")
    # Time for a second try or a change command, which must not happen.
    time.sleep(1)
    assert pin_headers(card) == [VERIFY]
    assert pin_commands(card) == ["wrong"], "not exactly one attempt"

    # The page of the app warns about the attempts, and the old PIN still works.
    app.window.press("Escape")
    app.window.wait_for("2 attempts left before the card locks")
    wait_until("the message closes", lambda: not app.window.shows("Wrong PIN"))
    page = portal()
    page.login()
    enter_pin(app, LOGIN_DIALOG, PIN)
    result = page.result()
    assert result["status"] == 0, result
    assert_signature(result["xml"], LOGIN, output)
    app.assert_log_is_clean()
