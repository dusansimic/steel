"""Fixtures for the end to end tests: the card service, the virtual card and the
app. `build-aux/test-e2e.sh` sets the environment that they need.

The tests run as root in a container with its own network, because `pcscd` and
the port of the virtual reader are those of the system.
"""

import json
import os
import subprocess
import sys
from pathlib import Path

import pytest
from a11y import Window, wait_until

# The first reader of the vpcd driver.
READER = "Virtual PCD 00 00"

OUTPUT = Path(os.environ["STEEL_E2E_OUTPUT"])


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
    """`steel-vcard`: a card in the virtual reader, and the list of its commands."""

    def __init__(self, directory, scenario, document):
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

    def insert(scenario="normal", document="identity-card"):
        card = VirtualCard(output, scenario, document)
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
