"""Fixtures for the end to end tests: the card service, the virtual card and the
app. `build-aux/test-e2e.sh` sets the environment that they need.

The tests run as root in a container with its own network, because `pcscd` and
the port of the virtual reader are those of the system.
"""

import json
import os
import re
import signal
import subprocess
import sys
from pathlib import Path

import eporezi
import pytest
from a11y import Window, wait_until

# The first reader of the vpcd driver.
READER = "Virtual PCD 00 00"

OUTPUT = Path(os.environ["STEEL_E2E_OUTPUT"])

# The fictional person of the virtual card.
SECRETS = {
    "surname": "Петровић",
    "given name": "Милица",
    "personal number": "0101990710006",
    "document number": "012345678",
    "address": "Крунска 12а, Врачар, Београд",
}

# The longest time of one scenario, in seconds.
TIME_LIMIT = 90


@pytest.fixture(autouse=True)
def time_limit():
    def expired(*_):
        raise TimeoutError("the scenario took too long")

    signal.signal(signal.SIGALRM, expired)
    signal.alarm(TIME_LIMIT)
    yield
    signal.alarm(0)


@pytest.hookimpl(wrapper=True)
def pytest_runtest_makereport(item):
    """Keeps the result of a test, so that its fixtures can see a failure."""
    report = yield
    if report.when == "call":
        item.failed = report.failed
    return report


@pytest.fixture
def output(request):
    """The directory for the logs and screenshots of one test."""
    directory = OUTPUT / request.node.name
    directory.mkdir(parents=True, exist_ok=True)
    return directory


def stop(process):
    process.terminate()
    try:
        process.wait(timeout=10)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait()


@pytest.fixture
def card_service(output):
    with (output / "pcscd.log").open("wb") as log:
        process = subprocess.Popen(
            ["pcscd", "--foreground", "--disable-polkit"], stdout=log, stderr=log
        )
        yield process
        stop(process)


class VirtualCard:
    """`steel-vcard`: a card in the virtual reader, and the list of its commands.
    With `authority`, the file gets the certificate that issued those of the card."""

    def __init__(self, directory, scenario, document, authority):
        self.log = directory / "vcard.log"
        self.process = subprocess.Popen(
            [
                os.environ["STEEL_VCARD_BIN"],
                "--scenario",
                scenario,
                "--document",
                document,
                "--log",
                str(self.log),
                *(["--ca", str(authority)] if authority else []),
            ],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
        )
        self._expect("inserted")

    def _expect(self, answer):
        line = self.process.stdout.readline().strip()
        assert line == answer, "the virtual card does not answer"

    def _write(self, command, answer):
        self.process.stdin.write(command + "\n")
        self.process.stdin.flush()
        self._expect(answer)

    def insert(self):
        self._write("insert", "inserted")

    def remove(self):
        self._write("remove", "removed")

    def commands(self):
        """Each command that the card received: its header, its length, the
        status of the answer and, for a PIN, the result of the comparison."""
        return [json.loads(line) for line in self.log.read_text().splitlines()]


@pytest.fixture
def virtual_card(card_service, output):
    """Puts a new card into the virtual reader."""
    cards = []

    def insert(scenario="normal", document="identity-card", authority=None):
        card = VirtualCard(output, scenario, document, authority)
        cards.append(card)
        return card

    yield insert
    for card in cards:
        stop(card.process)


class App:
    def __init__(self, process, log, directory):
        self.process = process
        self.log = log
        self.directory = directory
        self.window = Window(process.pid)

    def assert_log_is_clean(self):
        """The log has no PIN, no personal data and no document."""
        log = self.log.read_text()
        for name, value in SECRETS.items():
            assert value not in log, f"the {name} is in the log"
        assert "envelopaEPrijave" not in log, "the document is in the log"
        # A time or a process number can contain the digits of a PIN.
        log = re.sub(r"\d\d:\d\d:\d\d\.\d+|:\d+\)", "", log)
        for pin in ("1234", "4321", "246813", eporezi.PAGE_PIN):
            assert pin not in log, "a PIN is in the log"

    def screenshot(self, name):
        subprocess.run(
            [
                sys.executable,
                str(Path(__file__).with_name("screenshot.py")),
                str(self.directory / f"{name}.png"),
            ],
            check=True,
            env=os.environ | {"GDK_BACKEND": "x11"},
        )


@pytest.fixture
def steel(card_service, output, tmp_path):
    """Starts the app with arguments and waits for its window."""
    apps = []

    def start(*arguments):
        log = output / "steel.log"
        environment = os.environ | {
            "HOME": str(tmp_path),
            "XDG_STATE_HOME": str(tmp_path / "state"),
            "XDG_CONFIG_HOME": str(tmp_path / "config"),
            # The state names, to check that the log has no personal data.
            "G_MESSAGES_DEBUG": "steel",
        }
        with log.open("wb") as file:
            process = subprocess.Popen(
                [os.environ["STEEL_BIN"], *arguments],
                env=environment,
                stdout=file,
                stderr=file,
            )
        app = App(process, log, output)
        apps.append(app)
        wait_until("the app has a window", lambda: app.window.find_frame())
        return app

    yield start
    for app in apps:
        if app.process.poll() is None:
            app.screenshot("end")
            stop(app.process)


@pytest.fixture
def portal(request, output, tmp_path):
    """Opens the fake ePorezi page in a browser."""
    portals = []
    # The test of the Flatpak uses this file without Playwright.
    from playwright.sync_api import sync_playwright

    with sync_playwright() as playwright:
        browsers = []

        def open_page(browser="firefox", origin=eporezi.ORIGIN):
            home = tmp_path / "browser"
            home.mkdir(exist_ok=True)
            browsers.append(eporezi.launch(playwright, browser, home))
            context = browsers[-1].new_context()
            context.tracing.start(screenshots=True, snapshots=True)
            if browser == "chromium":
                # The user allows this in the browser.
                context.grant_permissions(["local-network-access"], origin=origin)
            portals.append(eporezi.Portal(context, origin))
            return portals[-1]

        yield open_page
        failed = getattr(request.node, "failed", True)
        for number, portal in enumerate(portals):
            if failed:
                portal.page.screenshot(path=output / f"page-{number}.png")
            trace = output / f"trace-{number}.zip" if failed else None
            portal.page.context.tracing.stop(path=trace)
        for browser in browsers:
            browser.close()


@pytest.fixture
def announced(output):
    """A function that waits until a screen reader got a text with a part."""
    log = output / "announcements.log"
    with log.open("wb") as file:
        process = subprocess.Popen(
            [sys.executable, str(Path(__file__).with_name("announcements.py"))],
            stdout=file,
        )

    def texts():
        # The last line can still grow.
        return [json.loads(line) for line in log.read_text().split("\n")[:-1]]

    wait_until("the listener listens", texts)

    def has(part):
        return any(part in text for text in texts())

    def wait_for(part):
        wait_until(f"a screen reader gets {part!r}", lambda: has(part))

    wait_for.has = has

    yield wait_for
    stop(process)
