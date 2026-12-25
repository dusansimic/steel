"""E9: Steel installs the browser support. Then the Firefox of Fedora logs in to
a local server that asks for a client certificate, while Steel is open. Then
Steel removes the support.

p11-kit ignores the module files of root, so `build-aux/test-e2e.sh` starts
`pcscd` and runs this file as a normal user. The other tests do not collect it.
"""

import os
import re
import socket
import ssl
import subprocess
import threading

import gi

gi.require_version("Atspi", "2.0")

import pytest
from a11y import Window, remove_browser_support, wait_until
from conftest import SECRETS, stop
from gi.repository import Atspi

PIN = "1234"
TITLE = "E9 signed in"
# The script of Firefox gets these before its start. It makes no request to the
# internet, and it shows no page of the first start.
PREFERENCES = {
    "accessibility.force_disabled": -1,
    "browser.aboutwelcome.enabled": False,
    "browser.shell.checkDefaultBrowser": False,
    "browser.startup.homepage_override.mstone": "ignore",
    "datareporting.policy.dataSubmissionEnabled": False,
    # A second tab with the privacy notice would take the focus.
    "datareporting.policy.firstRunURL": "",
    "termsofuse.acceptedVersion": 999,
    "termsofuse.acceptedDate": "1",
    "datareporting.policy.dataSubmissionPolicyBypassNotification": True,
    "toolkit.telemetry.reportingpolicy.firstRun": False,
    "termsofuse.bypassNotification": True,
    "network.proxy.type": 1,
    "network.proxy.http": "127.0.0.1",
    "network.proxy.http_port": 9,
    "network.proxy.ssl": "127.0.0.1",
    "network.proxy.ssl_port": 9,
    # The buttons of a dialog work at once.
    "security.dialog_enable_delay": 0,
}


@pytest.fixture
def card_service():
    """`test-e2e.sh` starts `pcscd` as root."""


def openssl(*arguments):
    return subprocess.run(
        ["openssl", *map(str, arguments)], check=True, capture_output=True, timeout=30
    ).stdout


def certificates(directory):
    """A certificate authority for the server, and the certificate of the
    server. Firefox does not accept a server certificate that signs itself."""
    new = ("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2")
    openssl(
        *new,
        *("-subj", "/CN=Test server authority"),
        *("-keyout", directory / "authority.key"),
        *("-out", directory / "authority.pem"),
    )
    openssl(
        *new,
        *("-subj", "/CN=localhost"),
        *("-CA", directory / "authority.pem", "-CAkey", directory / "authority.key"),
        *("-addext", "subjectAltName=IP:127.0.0.1"),
        *("-addext", "basicConstraints=critical,CA:FALSE"),
        *("-addext", "extendedKeyUsage=serverAuth"),
        *("-keyout", directory / "server.key", "-out", directory / "server.pem"),
    )


class Server:
    """A TLS 1.2 server, as eUprava, that requires a certificate of the card."""

    def __init__(self, directory, card_authority):
        authority = directory / "card-authority.pem"
        openssl("x509", "-inform", "der", "-in", card_authority, "-out", authority)
        self.context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        self.context.maximum_version = ssl.TLSVersion.TLSv1_2
        self.context.load_cert_chain(directory / "server.pem", directory / "server.key")
        self.context.load_verify_locations(authority)
        self.context.verify_mode = ssl.CERT_REQUIRED
        self.listener = socket.create_server(("127.0.0.1", 0))
        self.address = f"https://127.0.0.1:{self.listener.getsockname()[1]}/"
        # The certificate of the client of each request.
        self.requests = []
        threading.Thread(target=self.accept, daemon=True).start()

    def accept(self):
        while True:
            try:
                connection, _ = self.listener.accept()
            except OSError:
                return
            threading.Thread(
                target=self.answer, args=(connection,), daemon=True
            ).start()

    def answer(self, connection):
        body = f"<title>{TITLE}</title><h1>Signed in</h1>".encode()
        try:
            with self.context.wrap_socket(connection, server_side=True) as stream:
                if not stream.recv(4096):
                    return
                self.requests.append(stream.getpeercert(binary_form=True))
                stream.sendall(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n"
                    b"Content-Length: %d\r\nConnection: close\r\n\r\n%s"
                    % (len(body), body)
                )
        except OSError:
            # The browser opens more connections than it uses.
            pass

    def close(self):
        self.listener.close()


def start_firefox(home, output, server):
    """The Firefox of Fedora with a new profile that trusts the server."""
    profile = home / "firefox"
    profile.mkdir()
    database = f"sql:{profile}"
    subprocess.run(
        ["certutil", "-N", "-d", database, "--empty-password"],
        check=True,
        capture_output=True,
    )
    subprocess.run(
        ["certutil", "-A", "-d", database, "-n", "server", "-t", "C,,"]
        + ["-i", str(home / "authority.pem")],
        check=True,
        capture_output=True,
    )
    preferences = "".join(
        f"user_pref({name!r}, {str(value).lower() if value in (True, False) else value!r});\n"
        for name, value in PREFERENCES.items()
    )
    (profile / "user.js").write_text(preferences)
    with (output / "firefox.log").open("wb") as log:
        return subprocess.Popen(
            ["firefox", "--no-remote", "--profile", str(profile), server.address],
            env=os.environ
            | {
                "HOME": str(home),
                "XDG_CONFIG_HOME": str(home / "config"),
                "GNOME_ACCESSIBILITY": "1",
                "GTK_USE_PORTAL": "0",
                "MOZ_ENABLE_WAYLAND": "0",
            },
            stdout=log,
            stderr=log,
        )


def pin_entry(browser):
    for node in browser.nodes():
        if node.get_role() == Atspi.Role.PASSWORD_TEXT and browser.is_showing(node):
            return node
    return None


def log_in(browser, server):
    """Types the PIN and confirms the certificate, as a user does."""
    entry = wait_until("Firefox asks for the PIN", lambda: pin_entry(browser))
    # The prompt is a window of its own.
    prompt = Window(browser.pid, "Password Required")
    prompt.focus()
    wait_until(
        "the focus is in the PIN entry",
        lambda: entry.get_state_set().contains(Atspi.StateType.FOCUSED),
    )
    prompt.type(PIN)
    wait_until(
        "the PIN entry has all digits",
        lambda: Atspi.Text.get_character_count(entry) == len(PIN),
    )
    prompt.press("Return")
    wait_until(
        "Firefox asks for the certificate",
        lambda: any(
            "identify yourself with a certificate" in node.get_name()
            for node in browser.nodes()
        ),
    )
    browser.click("OK")
    wait_until("the server has the request", lambda: server.requests)
    wait_until("Firefox shows the page", lambda: browser.holds(TITLE))


def test_e9_install_login_remove(steel, virtual_card, output, tmp_path):
    authority = output / "card-authority.der"
    # The real card keeps the PIN check when the module selects it again.
    card = virtual_card("login-survives-selection", authority=authority)
    app = steel()
    window = app.window
    window.wait_for(SECRETS["surname"])

    module = tmp_path / ".local/share/steel/libsrb-id-pkcs11.so"
    configuration = tmp_path / "config/pkcs11/modules/steel.module"
    window.press("alt+2")
    window.wait_for("Not Installed")
    window.press("alt+i")
    window.wait_for("Restart Your Browser")
    window.press("Return")
    window.wait_for("Installed")
    assert module.is_file() and configuration.is_file()
    app.screenshot("installed")

    certificates(tmp_path)
    server = Server(tmp_path, authority)
    firefox = start_firefox(tmp_path, output, server)
    try:
        browser = Window(firefox.pid, "Mozilla Firefox")
        log_in(browser, server)
        app.screenshot("signed-in")
    except Exception:
        app.screenshot("firefox")
        raise
    finally:
        stop(firefox)
        server.close()

    # Firefox sent the login certificate, and Steel was open the whole time.
    (output / "client.der").write_bytes(server.requests[0])
    usage = openssl(
        *("x509", "-inform", "der", "-in", output / "client.der"),
        *("-noout", "-ext", "keyUsage"),
    )
    assert b"Digital Signature" in usage, "not the login certificate"
    assert app.process.poll() is None
    commands = card.commands()
    pins = [command["pin"] for command in commands if "pin" in command]
    assert pins == ["correct"], "not exactly one PIN command"
    # Firefox can open more than one connection, and each one needs a signature.
    signatures = [c["status"] for c in commands if c["header"].startswith("002A9E")]
    assert signatures and set(signatures) == {"9000"}, "a signature failed"

    remove_browser_support(window)
    assert not module.exists() and not configuration.exists()
    app.screenshot("removed")

    app.assert_log_is_clean()
    # A time or a process number can contain the digits of the PIN.
    log = re.sub(
        r"\d\d:\d\d:\d\d\.\d+|:\d+\)", "", (output / "firefox.log").read_text()
    )
    assert PIN not in log, "the PIN is in the log of Firefox"
