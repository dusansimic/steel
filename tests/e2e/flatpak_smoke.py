"""E1 with the installed Flatpak. The app gets the card through `--socket=pcsc`
from the pcscd of the system, which `build-aux/flatpak/smoke-test.sh` starts.

`mise run test:e2e` does not collect this file.
"""

import subprocess

import pytest
from a11y import Window, wait_until
from conftest import App, stop
from test_e1_read import test_read_and_remove  # noqa: F401

APP_ID = "me.dusansimic.Steel"
ENVIRONMENT = (
    "LANGUAGE=en",
    "GDK_BACKEND=x11",
    "GSK_RENDERER=cairo",
    "ADW_DISABLE_PORTAL=1",
    "GDK_DEBUG=no-portals",
    "G_MESSAGES_DEBUG=steel",
)


@pytest.fixture
def card_service():
    """The pcscd of the system runs already."""


@pytest.fixture
def steel(output):
    """Starts the installed app and waits for its window."""
    apps = []

    def start():
        log = output / "steel.log"
        with log.open("wb") as file:
            process = subprocess.Popen(
                ["flatpak", "run", *(f"--env={v}" for v in ENVIRONMENT), APP_ID],
                stdout=file,
                stderr=file,
            )
        app = App(process, log, output)
        # The sandbox hides the process of the app, so find it by its name.
        app.window = Window(None)
        apps.append(app)
        wait_until("the app has a window", lambda: app.window.find_frame())
        return app

    yield start
    for app in apps:
        if app.process.poll() is None:
            app.screenshot("end")
            subprocess.run(["flatpak", "kill", APP_ID], check=False)
            stop(app.process)
