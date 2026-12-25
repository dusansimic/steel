"""A keyboard user and a screen reader user: each control has a name, Tab
reaches each control, Escape closes each dialog, and changes are announced."""

import time

import gi

gi.require_version("Atspi", "2.0")

from a11y import wait_until
from conftest import SECRETS, stop
from gi.repository import Atspi
from test_pin_change import focus_row
from test_signing import LOGIN_DIALOG

# The buttons of the window. GTK leaves them to the window manager keys.
WINDOW_BUTTONS = ("Close the window", "Maximize the window", "Minimize the window")
# These must have a name, with and without the keyboard focus.
CONTROLS = (
    Atspi.Role.BUTTON,
    Atspi.Role.CHECK_BOX,
    Atspi.Role.ENTRY,
    Atspi.Role.MENU_ITEM,
    Atspi.Role.PAGE_TAB,
    Atspi.Role.PASSWORD_TEXT,
    Atspi.Role.TOGGLE_BUTTON,
)
DIALOGS = (Atspi.Role.DIALOG, Atspi.Role.ALERT)


def has(node, state):
    return node.get_state_set().contains(state)


def walk(node):
    yield node
    for index in range(node.get_child_count()):
        child = node.get_child_at_index(index)
        if child:
            yield from walk(child)


def dialog(app, name):
    """The dialog with this name, when it is on the screen and has the focus.
    A key before that would be lost."""

    def find():
        for node in app.window.nodes():
            if (
                node.get_role() in DIALOGS
                and node.get_name() == name
                and app.window.is_showing(node)
                and any(has(part, Atspi.StateType.FOCUSED) for part in walk(node))
            ):
                return node
        return None

    return wait_until(f"the dialog {name!r}", find)


def closed(app, name):
    wait_until(
        f"the dialog {name!r} closes",
        lambda: (
            not any(
                node.get_role() in DIALOGS
                and node.get_name() == name
                and app.window.is_showing(node)
                for node in app.window.nodes()
            )
        ),
    )


def escape(app, name):
    app.window.press("Escape")
    closed(app, name)


def focused(app):
    return [
        node
        for node in app.window.nodes()
        if has(node, Atspi.StateType.FOCUSED) and app.window.is_showing(node)
    ]


def focus_is_on(app, name):
    wait_until(
        f"the focus is on {name!r}",
        lambda: any(node.get_name() == name for node in focused(app)),
    )


def controls(app, root):
    return [
        node
        for node in walk(root)
        if node.get_role() in CONTROLS
        and app.window.is_showing(node)
        # A menu button has a part without the focus around its button.
        and has(node, Atspi.StateType.FOCUSABLE)
    ]


def check_names(app, root):
    def unnamed():
        return [n.get_role_name() for n in controls(app, root) if not n.get_name()]

    # A page that slides in can have a part without a name for a moment.
    wait_until(f"each control has a name, not {unnamed()}", lambda: not unnamed())


def press_tab(app, before):
    """The nodes with the focus after Tab."""
    app.window.press("Tab")
    end = time.monotonic() + 5
    while (after := focused(app)) == before or not after:
        if time.monotonic() > end:
            break
        time.sleep(0.05)
    return after


def check_keyboard(app, root=None):
    """Tab goes around the page or the dialog. Each stop has a name, and each
    control is one of the stops."""
    application = app.window.find_frame()
    root = root or application
    check_names(app, root)
    reached = []
    now = focused(app)
    for _ in range(80):
        now = press_tab(app, now)
        assert now, "the focus is lost"
        if now[0] in reached:
            break
        reached.extend(now)
        # libadwaita gives the scroll areas of its dialogs no name. A screen
        # reader reads the text in them.
        inside = root != application and now[0].get_role() == Atspi.Role.SCROLL_PANE
        assert inside or any(node.get_name() for node in now), (
            f"a {now[0].get_role_name()} with the focus has no name"
        )
    else:
        raise AssertionError("Tab does not come back to the start")
    for node in controls(app, root):
        # The arrow keys select the other view. A disabled control has no focus.
        if (
            node.get_role() == Atspi.Role.PAGE_TAB
            or node.get_description() in WINDOW_BUTTONS
            or not has(node, Atspi.StateType.SENSITIVE)
        ):
            continue
        assert node in reached, f"Tab does not reach {node.get_name()!r}"


def press(app, name):
    """Presses the row or the button with this name, with the keyboard."""
    focus_row(app, name)
    app.window.press("Return")


def open_menu(app, item):
    app.window.click("Main Menu")
    wait_until("the menu", lambda: app.window.find("About Steel", Atspi.Role.MENU_ITEM))
    check_names(app, app.window.find_frame())
    app.window.click(item)


def test_card_view(steel, virtual_card, card_service, announced):
    app = steel()
    app.window.focus()
    announced("Insert Your ID Card")
    check_keyboard(app)

    card = virtual_card("unknown-card")
    app.window.wait_for("Card Not Recognised")
    announced("Card Not Recognised")
    focus_is_on(app, "Try Again")
    check_keyboard(app)

    card.remove()
    app.window.wait_for("Insert Your ID Card")
    stop(card.process)
    virtual_card("no-certificates")
    app.window.wait_for(SECRETS["surname"])
    announced("Card data is shown")
    announced("This card has no certificate for login.")
    check_keyboard(app)
    app.window.click("Copy Document Number")
    announced("Document number copied")

    stop(card_service)
    app.window.wait_for("Smart Card Service Is Not Running")
    announced("Smart Card Service Is Not Running")
    check_keyboard(app)


def test_menu_and_about(steel, card_service):
    app = steel()
    app.window.focus()

    open_menu(app, "Keyboard Shortcuts")
    shortcuts = dialog(app, "Keyboard Shortcuts")
    check_names(app, shortcuts)
    escape(app, "Keyboard Shortcuts")

    open_menu(app, "About Steel")
    about = dialog(app, "About")
    check_keyboard(app, about)
    press(app, "Legal")
    app.window.wait_for("Code From Other Projects")
    check_names(app, about)
    app.window.click("Back")
    press(app, "Details")
    press(app, "Licences of Other Software")
    licences = dialog(app, "Licences of Other Software")
    wait_until("the focus is in the text", lambda: app.window.holds("BSD 2-Clause"))
    focus_is_on(app, "Licences of Other Software")
    check_keyboard(app, licences)
    escape(app, "Licences of Other Software")
    # The first Escape goes back from "Details".
    app.window.press("Escape")
    escape(app, "About")


def test_sign_in_view(steel, virtual_card, announced):
    virtual_card("one-attempt-left")
    app = steel()
    app.window.focus()
    app.window.wait_for(SECRETS["surname"])
    announced("1 attempt left before the card locks")
    app.window.press("alt+2")
    app.window.wait_for("Change PIN…")
    check_keyboard(app)

    for help_name in ("eUprava Help", "ePorezi Help"):
        app.window.click(help_name)
        check_keyboard(app, dialog(app, help_name))
        escape(app, help_name)

    press(app, "Login")
    check_keyboard(app, dialog(app, "Certificate"))
    escape(app, "Certificate")

    press(app, "Change PIN…")
    warning = dialog(app, "Last PIN Attempt")
    focus_is_on(app, "Cancel")
    check_keyboard(app, warning)
    app.window.click("Continue")
    change = dialog(app, "Change PIN")
    focus_is_on(app, "Current PIN")
    check_names(app, change)
    for number, pin in enumerate(("1234", "5678", "8765")):
        if number:
            app.window.press("Tab")
        app.window.type(pin)
    announced("The new PINs are not the same")
    escape(app, "Change PIN")


def test_new_pin_of_six_digits(steel, virtual_card, announced):
    """The start of the new PIN is not an error, but another digit is."""
    virtual_card("normal")
    app = steel()
    app.window.focus()
    app.window.wait_for(SECRETS["surname"])
    app.window.press("alt+2")
    app.window.wait_for("Change PIN…")
    press(app, "Change PIN…")
    dialog(app, "Change PIN")
    focus_is_on(app, "Current PIN")
    for number, pin in enumerate(("1234", "246813", "246813")):
        if number:
            app.window.press("Tab")
        app.window.type(pin)
    wait_until(
        "the PINs are complete",
        lambda: has(
            app.window.find("Change", Atspi.Role.BUTTON), Atspi.StateType.SENSITIVE
        ),
    )
    assert not announced.has("The new PINs are not the same")
    app.window.type("5")
    announced("The new PINs are not the same")
    escape(app, "Change PIN")


def test_browser_support(steel, virtual_card, announced, tmp_path, monkeypatch):
    # Steel only copies the module, so any file is one here.
    module = tmp_path / "module.so"
    module.write_bytes(b"not a module")
    monkeypatch.setenv("STEEL_MODULE_SOURCE", str(module))
    virtual_card("normal")
    app = steel()
    app.window.focus()
    app.window.wait_for(SECRETS["surname"])
    app.window.press("alt+2")
    app.window.wait_for("Change PIN…")

    # The foreign file, the question and the removal of the browser support.
    # The "Open" of eUprava, not of ePorezi.
    focus_row(app, "eUprava Help")
    app.window.press("Tab")
    focus_is_on(app, "Open")
    app.window.press("Return")
    install = dialog(app, "Install Browser Support?")
    focus_is_on(app, "Install and Open")
    check_keyboard(app, install)
    escape(app, "Install Browser Support?")
    press(app, "Install")
    restart = dialog(app, "Restart Your Browser")
    check_keyboard(app, restart)
    escape(app, "Restart Your Browser")
    app.window.click("Browser Support Menu")
    wait_until(
        "the menu",
        lambda: app.window.find("Remove Browser Support", Atspi.Role.MENU_ITEM),
    )
    app.window.click("Remove Browser Support")
    announced("Browser support removed")
    configuration = tmp_path / "config/pkcs11/modules/steel.module"
    configuration.parent.mkdir(parents=True, exist_ok=True)
    configuration.write_text("module: /elsewhere\n")
    press(app, "Install")
    replace = dialog(app, "Replace the File?")
    focus_is_on(app, "Cancel")
    check_keyboard(app, replace)
    escape(app, "Replace the File?")


def test_pin_dialog(steel, virtual_card, portal):
    virtual_card("normal")
    app = steel()
    app.window.focus()
    app.window.wait_for(SECRETS["surname"])
    portal().login()

    pin = dialog(app, LOGIN_DIALOG)
    focus_is_on(app, "PIN")
    check_keyboard(app, pin)
    app.window.click("Show Document")
    document = dialog(app, "Document")
    check_keyboard(app, document)
    escape(app, "Document")
    escape(app, LOGIN_DIALOG)
