"""The fake ePorezi page in a real browser, and the check of what it receives.

The page has the address of the real one, but no request leaves the computer:
Playwright answers the page itself and aborts every other request, and the
browser has a proxy that does not exist.
"""

import base64
import os
import re
import subprocess
from pathlib import Path

ORIGIN = "https://eporezi.purs.gov.rs"
# A wrong PIN. The page sends it, and it must never reach the card.
PAGE_PIN = "9999"

_PAGE = Path(__file__).with_name("eporezi.html")


class Portal:
    """One tab with the page."""

    def __init__(self, context, origin):
        self.url = f"{origin}/user/login.html"
        context.route("**/*", self._serve)
        self.page = context.new_page()
        self.page.goto(self.url)
        self.page.fill("#pin", PAGE_PIN)

    def _serve(self, route):
        if route.request.url == self.url:
            route.fulfill(path=_PAGE, content_type="text/html; charset=utf-8")
        else:
            route.abort()

    def login(self):
        self.page.click("#login")

    def sign_form(self):
        self.page.click("#form")

    def result(self, number=1):
        """The end of the signature with this number: `status` and, for a
        success, `xml`."""
        self.page.wait_for_function("n => window.results.length >= n", arg=number)
        return self.page.evaluate("n => window.results[n - 1]", number)

    def port(self):
        return self.page.evaluate("window.port")


def launch(playwright, name, home):
    """A headless browser without a way to the internet."""
    return getattr(playwright, name).launch(
        proxy={
            "server": "http://127.0.0.1:1",
            "bypass": "localhost,127.0.0.1,[::1]",
        },
        # Firefox refuses to run as root with the home of another user.
        env=os.environ | {"HOME": str(home)},
    )


def assert_signature(signed, document, directory):
    """`xmlsec1`, which is not our code, accepts the signature of the document.
    Each card has new keys, so the certificate comes from the signature."""
    signed = base64.b64decode(signed + "=" * (-len(signed) % 4))
    body = document.removesuffix("</envelopaEPrijave>")
    assert f"{body}<Signature ".encode() in signed, "not the document of the page"
    certificate = re.search(rb"<X509Certificate>([^<]+)</", signed).group(1)

    trusted = directory / "certificate.pem"
    trusted.write_text(
        "-----BEGIN CERTIFICATE-----\n"
        + base64.encodebytes(base64.b64decode(certificate)).decode()
        + "-----END CERTIFICATE-----\n"
    )
    file = directory / "signed.xml"
    file.write_bytes(signed)
    subprocess.run(
        [
            "xmlsec1",
            "--verify",
            "--node-xpath",
            "/*/*[local-name()='Signature'][last()]",
            "--trusted-pem",
            trusted,
            file,
        ],
        check=True,
        capture_output=True,
        timeout=30,
    )
