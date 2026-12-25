"""E2 to E8: a signature from the page of ePorezi to the virtual card."""

import contextlib
import socket
import threading
import time

import gi
import pytest

gi.require_version("Atspi", "2.0")

from a11y import wait_until
from conftest import SECRETS
from eporezi import assert_signature
from gi.repository import Atspi

PIN = "1234"
WRONG_PIN = "4321"

LOGIN = "<envelopaEPrijave><timestamp>1798196400</timestamp></envelopaEPrijave>"
TAX_FORM = (
    "<envelopaEPrijave><deklaracijaZaglavlje><xmlPath>PP-OPO</xmlPath>"
    "</deklaracijaZaglavlje></envelopaEPrijave>"
)

LOGIN_DIALOG = "Sign In to ePorezi?"
FORM_DIALOG = "Sign Tax Form?"
# The status that the page gets for a signature that did not happen.
SIGN_FAILED = 1500


def pin_commands(card):
    """The result of each command with a PIN that the card received."""
    return [command["pin"] for command in card.commands() if "pin" in command]


def start(steel, virtual_card, scenario="normal"):
    """A card in the reader and a running Steel that shows it."""
    card = virtual_card(scenario)
    app = steel()
    app.window.wait_for(SECRETS["surname"])
    return app, card


def shows_part(app, text):
    """The screen has the text, alone or in a longer text."""
    wait_until(
        f"the window shows {text!r}",
        lambda: any(
            text in other
            for node in app.window.nodes()
            if app.window.is_showing(node)
            for other in app.window.texts_of(node)
        ),
    )


def enter_pin(app, heading, pin):
    """Types the PIN into the dialog that the page opened."""
    app.window.wait_for(heading)
    entry = type_pin(app, pin)
    assert all(pin not in text for text in app.window.texts_of(entry)), (
        "a screen reader can read the PIN"
    )
    app.screenshot("dialog")
    app.window.press("Return")


def type_pin(app, pin):
    """Types when the entry has the focus. A key before that would be lost."""
    entry = wait_until("the PIN entry", lambda: pin_entry(app))
    wait_until(
        "the focus is in the PIN entry",
        lambda: entry.get_state_set().contains(Atspi.StateType.FOCUSED),
    )
    app.window.type(pin)
    wait_until(
        "the PIN entry has all digits",
        lambda: Atspi.Text.get_character_count(entry) == len(pin),
    )
    return entry


def pin_entry(app):
    for node in app.window.nodes():
        if node.get_name() == "PIN" and node.get_text_iface():
            return node if app.window.is_showing(node) else None
    return None


@pytest.mark.parametrize("browser", ["firefox", "chromium"])
def test_e2_login(steel, virtual_card, portal, output, browser):
    app, card = start(steel, virtual_card)
    page = portal(browser)

    page.login()
    enter_pin(app, LOGIN_DIALOG, PIN)

    result = page.result()
    assert result["status"] == 0, result
    assert_signature(result["xml"], LOGIN, output)
    shows_part(app, "Login signed. Continue on the web page.")
    # One PIN check, with the PIN of the dialog and not the PIN of the page.
    assert pin_commands(card) == ["correct"]
    app.assert_log_is_clean()


def test_e3_tax_form(steel, virtual_card, portal, output):
    app, card = start(steel, virtual_card)
    page = portal()

    for number in (1, 2):
        page.sign_form()
        app.window.wait_for(FORM_DIALOG)
        # The name of the form, in the text of the dialog.
        shows_part(app, "PP-OPO")
        # Each signature has its own dialog and its own PIN check.
        assert pin_commands(card) == ["correct"] * (number - 1)
        enter_pin(app, FORM_DIALOG, PIN)

        result = page.result(number)
        assert result["status"] == 0, result
        assert_signature(result["xml"], TAX_FORM, output)
        shows_part(app, "Signed: PP-OPO")
        wait_until("the dialog closes", lambda: not app.window.shows(FORM_DIALOG))

    assert pin_commands(card) == ["correct", "correct"]
    app.assert_log_is_clean()


def test_e4_wrong_pin(steel, virtual_card, portal):
    app, card = start(steel, virtual_card)
    page = portal()

    page.login()
    enter_pin(app, LOGIN_DIALOG, WRONG_PIN)

    assert page.result()["status"] == SIGN_FAILED
    app.window.wait_for("Wrong PIN")
    shows_part(app, "2 attempts left")
    app.screenshot("wrong-pin")
    # Time for a second try, which must not happen.
    time.sleep(1)
    assert pin_commands(card) == ["wrong"], "not exactly one attempt"
    app.assert_log_is_clean()


def test_e5_cancel(steel, virtual_card, portal):
    app, card = start(steel, virtual_card)
    page = portal()

    page.login()
    app.window.wait_for(LOGIN_DIALOG)
    type_pin(app, PIN)
    app.window.press("alt+c")

    assert page.result()["status"] == SIGN_FAILED
    wait_until("the dialog closes", lambda: not app.window.shows(LOGIN_DIALOG))
    assert pin_commands(card) == []
    app.assert_log_is_clean()


def test_e6_locked_card(steel, virtual_card, portal):
    app, card = start(steel, virtual_card, "locked")
    page = portal()

    page.login()

    app.window.wait_for("The Card Is Locked")
    app.screenshot("locked")
    assert page.result()["status"] == SIGN_FAILED
    assert pin_entry(app) is None, "a locked card has a PIN entry"
    assert pin_commands(card) == []
    assert app.process.poll() is None


def test_e6_last_attempt(steel, virtual_card, portal, output):
    app, card = start(steel, virtual_card, "one-attempt-left")
    page = portal()

    page.login()
    app.window.wait_for("Last PIN Attempt")
    app.screenshot("warning")
    assert pin_entry(app) is None, "the PIN entry comes before the confirmation"
    # "Continue".
    app.window.press("alt+o")
    app.window.wait_for(LOGIN_DIALOG)
    shows_part(app, "1 attempt left")
    enter_pin(app, LOGIN_DIALOG, PIN)

    result = page.result()
    assert result["status"] == 0, result
    assert_signature(result["xml"], LOGIN, output)
    assert pin_commands(card) == ["correct"]
    app.assert_log_is_clean()


def test_e6_card_removed(steel, virtual_card, portal):
    app, card = start(steel, virtual_card)
    page = portal()

    page.login()
    app.window.wait_for(LOGIN_DIALOG)
    type_pin(app, PIN)
    card.remove()

    app.window.wait_for("The Card Was Removed")
    app.screenshot("removed")
    assert page.result()["status"] == SIGN_FAILED
    assert not app.window.shows(LOGIN_DIALOG)
    assert pin_commands(card) == []
    assert app.process.poll() is None
    app.assert_log_is_clean()


@pytest.mark.parametrize("browser", ["firefox", "chromium"])
def test_e7_another_page(steel, virtual_card, portal, browser):
    app, card = start(steel, virtual_card)
    page = portal(browser, origin="https://example.com")

    page.login()

    # The page does not get a connection on any port.
    assert page.result() == {"status": None, "error": "no SmartBox"}
    assert "refused a WebSocket connection" in app.log.read_text()
    assert not app.window.holds(LOGIN_DIALOG)
    assert pin_commands(card) == []
    app.assert_log_is_clean()


@contextlib.contextmanager
def another_program(port):
    """Holds the port on both loopback addresses and hangs up on everybody."""
    listeners = []

    def hang_up(listener):
        with contextlib.suppress(OSError):
            while True:
                listener.accept()[0].close()

    for family, address in ((socket.AF_INET, "127.0.0.1"), (socket.AF_INET6, "::1")):
        listener = socket.socket(family)
        listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        listener.bind((address, port))
        listener.listen()
        threading.Thread(target=hang_up, args=(listener,), daemon=True).start()
        listeners.append(listener)
    try:
        yield
    finally:
        for listener in listeners:
            # Wakes the thread that waits in `accept`, and frees the port.
            listener.shutdown(socket.SHUT_RDWR)
            listener.close()


def test_e8_port_in_use(steel, virtual_card, portal, output):
    with another_program(17165):
        app, card = start(steel, virtual_card)
        app.window.press("alt+2")
        app.window.wait_for(
            "Another program uses the ePorezi connection. Close SmartBox and try again."
        )
        app.window.wait_for("Port Busy")
        app.screenshot("port-busy")
        page = portal()

        page.login()
        enter_pin(app, LOGIN_DIALOG, PIN)

        result = page.result()
        assert result["status"] == 0, result
        assert page.port() == 20806
        assert_signature(result["xml"], LOGIN, output)
        assert pin_commands(card) == ["correct"]
    app.assert_log_is_clean()


def test_the_pin_entry_has_the_password_role(steel, virtual_card, portal):
    app, _ = start(steel, virtual_card)
    page = portal()

    page.login()
    app.window.wait_for(LOGIN_DIALOG)
    entry = wait_until("the PIN entry", lambda: pin_entry(app))
    assert entry.get_role() == Atspi.Role.PASSWORD_TEXT, entry.get_role_name()
    app.window.press("Escape")
    assert page.result()["status"] == SIGN_FAILED
