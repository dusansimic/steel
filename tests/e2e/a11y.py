"""The window of a running app, as a screen reader sees it (AT-SPI)."""

import subprocess
import time

import gi

gi.require_version("Atspi", "2.0")

from gi.repository import Atspi, GLib

TIMEOUT = 30


def wait_until(what, condition, timeout=TIMEOUT):
    """Returns the first true result of `condition`. `what` goes into the error."""
    end = time.monotonic() + timeout
    while True:
        try:
            result = condition()
        except GLib.Error:
            # A widget went away while we looked at it.
            result = None
        if result:
            return result
        if time.monotonic() > end:
            raise AssertionError(f"timeout: {what}")
        time.sleep(0.1)


class Window:
    def __init__(self, pid, title="Steel"):
        """Without `pid`, the window of the only app with the program name `steel`.
        `title` is a part of the title of the window, for the keyboard."""
        self.pid = pid
        self.title = title

    def _is_ours(self, application):
        if self.pid is None:
            return application.get_name() == "steel"
        return application.get_process_id() == self.pid

    def _application(self):
        desktop = Atspi.get_desktop(0)
        desktop.clear_cache()
        for index in range(desktop.get_child_count()):
            application = desktop.get_child_at_index(index)
            if application and self._is_ours(application):
                return application
        return None

    def nodes(self):
        """All accessible objects of the app, also the hidden ones."""
        application = self._application()
        if application is None:
            return
        application.clear_cache()
        pending = [application]
        while pending:
            node = pending.pop()
            yield node
            for index in range(node.get_child_count()):
                child = node.get_child_at_index(index)
                if child:
                    pending.append(child)

    @staticmethod
    def texts_of(node):
        texts = [node.get_name(), node.get_description()]
        if node.get_text_iface():
            texts.append(Atspi.Text.get_text(node, 0, -1))
        return [text for text in texts if text]

    @staticmethod
    def is_showing(node):
        return node.get_state_set().contains(Atspi.StateType.SHOWING)

    def shows(self, text):
        """True when something on the screen has exactly this text."""
        return any(
            text in self.texts_of(node) and self.is_showing(node)
            for node in self.nodes()
        )

    def holds(self, text):
        """True when anything, also hidden, contains this text."""
        return any(
            text in other for node in self.nodes() for other in self.texts_of(node)
        )

    def find(self, name, role):
        """The object on the screen with this name and role, or None."""
        for node in self.nodes():
            if (
                node.get_name() == name
                and node.get_role() == role
                and self.is_showing(node)
            ):
                return node
        return None

    def find_frame(self):
        """The top level window, when it is on the screen."""
        return self.find("Steel", Atspi.Role.FRAME)

    def wait_for(self, text):
        wait_until(f"the window shows {text!r}", lambda: self.shows(text))

    def click(self, name):
        """Presses the object on the screen with this name, when it is ready."""

        def ready():
            for node in self.nodes():
                states = node.get_state_set()
                if (
                    node.get_name() == name
                    and states.contains(Atspi.StateType.SHOWING)
                    and states.contains(Atspi.StateType.SENSITIVE)
                    and node.get_action_iface()
                    and node.get_action_iface().get_n_actions()
                ):
                    return node
            return None

        node = wait_until(f"{name!r} can be pressed", ready)
        assert node.get_action_iface().do_action(0), f"{name!r} was not pressed"

    def focus(self):
        """Gives the window the keyboard. There is no window manager that does."""
        self._xdotool()

    def press(self, keys):
        """Types a key combination into the window, as xdotool writes it."""
        self._xdotool("key", keys)
        # A window that closes at the key press can lose the release. The X server
        # then repeats the key in the next window.
        subprocess.run(["xdotool", "keyup", keys], check=True, timeout=TIMEOUT)

    def type(self, text):
        """Types text into the widget with the focus, as a person does."""
        self._xdotool("type", text)

    def _xdotool(self, *action):
        process = [] if self.pid is None else ["--pid", str(self.pid)]
        subprocess.run(
            [
                "xdotool",
                "search",
                "--sync",
                "--onlyvisible",
                "--all",
                *process,
                "--name",
                self.title,
                "windowfocus",
                "--sync",
                *action,
            ],
            check=True,
            timeout=TIMEOUT,
        )


def focused_menu_item(window):
    for node in window.nodes():
        states = node.get_state_set()
        if node.get_role() == Atspi.Role.MENU_ITEM and states.contains(
            Atspi.StateType.FOCUSED
        ):
            return node
    return None


def remove_browser_support(window):
    """With the menu of the row "Browser support". The menu has one item, and it
    has the focus. GTK gives this item no name, so the caller checks the result."""
    window.click("Browser Support Menu")
    item = wait_until("the menu", lambda: focused_menu_item(window))
    assert item.get_action_iface().do_action(0), "the item was not pressed"
    window.wait_for("Not Installed")
