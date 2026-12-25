"""The installed Flatpak. `build-aux/flatpak/smoke-test.sh` runs this file, one
time without and one time with the pcscd of the system:

- the app tells what to do when the card service does not run,
- E1: the app gets the card through `--socket=pcsc`,
- the app installs the browser support, and p11-kit of the system uses it.

`mise run test:e2e` does not collect this file.
"""

import glob
import os
import subprocess
from pathlib import Path

import pytest
from a11y import Window, remove_browser_support, wait_until
from conftest import SECRETS, App, stop
from test_e1_read import test_read_and_remove  # noqa: F401

APP_ID = "me.dusansimic.Steel"
# Directories of the user that are not the default ones, so that the test shows
# that the sandbox finds the directories of the host.
DATA_HOME = Path.home() / "data"
CONFIG_HOME = Path.home() / "config"
# The user that uses the card: p11-kit ignores the module files of root.
NOBODY = 65534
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
                env=os.environ
                | {
                    "XDG_DATA_HOME": str(DATA_HOME),
                    "XDG_CONFIG_HOME": str(CONFIG_HOME),
                },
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


def test_without_card_service(steel):
    app = steel()
    app.window.wait_for(
        "Run this command in a terminal. Then close Steel and start it again."
    )
    app.screenshot("no-service")
    app.window.click("Close Steel")
    wait_until("Steel closes", lambda: app.process.poll() is not None)


def as_nobody(*command):
    """The output of a program of the system, as a user who is not root."""
    return subprocess.run(
        command,
        user=NOBODY,
        group=NOBODY,
        extra_groups=[],
        env={
            "HOME": str(Path.home()),
            "XDG_CONFIG_HOME": str(CONFIG_HOME),
            "PATH": os.environ["PATH"],
        },
        cwd="/",
        check=True,
        capture_output=True,
        text=True,
        timeout=30,
    ).stdout


def test_browser_support(steel, virtual_card):
    virtual_card()
    app = steel()
    window = app.window
    window.wait_for(SECRETS["surname"])
    module = DATA_HOME / "steel/libsrb-id-pkcs11.so"
    configuration = CONFIG_HOME / "pkcs11/modules/steel.module"

    window.press("alt+2")
    window.wait_for("Not Installed")
    window.press("alt+i")
    window.wait_for("Restart Your Browser")
    window.press("Return")
    window.wait_for("Installed")
    app.screenshot("installed")
    assert module.is_file(), "no module in the data directory of the host"
    assert f"module: {module}\n" in configuration.read_text()

    modules = as_nobody("p11-kit", "list-modules")
    assert f"module: steel\n    path: {module}\n" in modules, modules
    (proxy,) = glob.glob("/usr/lib/*-linux-gnu/p11-kit-proxy.so")
    objects = as_nobody(
        "pkcs11-tool",
        *("--module", proxy, "--token-label", "Steel virtual card"),
        "--list-objects",
    )
    assert objects.count("Certificate Object") == 2, "not two certificates"

    remove_browser_support(window)
    assert not module.exists() and not configuration.exists()
