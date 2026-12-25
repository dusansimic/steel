#!/usr/bin/env python3
"""Reports a change of the scripts of the ePorezi login page. They talk to the
SmartBox app, so a change can break the ePorezi connection of Steel.

With `--page FILE`, it reads the page from a file and not from the portal.
"""

import argparse
import hashlib
import http.client
import re
import ssl
import sys
import urllib.request
from pathlib import Path

from report import TIMEOUT, USER_AGENT, report, warn

URL = "https://eporezi.purs.gov.rs/user/login.html"
KNOWN = Path(__file__).resolve().parents[2] / "docs" / "smartbox-page.sha256"

SCRIPT = re.compile(rb"<script\b[^>]*>.*?</script\s*>", re.DOTALL | re.IGNORECASE)
# The portal makes a new key for each request.
LOGIN_KEY = re.compile(rb"loginKey=[A-Za-z0-9_-]*")
LOGIN_PAGE = re.compile(rb"loginKey|smartbox", re.IGNORECASE)


def digest(page):
    """The hash of all scripts of the page, without what changes each time."""
    scripts = LOGIN_KEY.sub(b"loginKey=", b"\n".join(SCRIPT.findall(page)))
    lines = (line.strip() for line in scripts.splitlines())
    return hashlib.sha256(b"\n".join(filter(None, lines))).hexdigest()


def fetch():
    # The portal has old TLS settings. The certificate is still checked.
    context = ssl.create_default_context()
    context.set_ciphers("DEFAULT:@SECLEVEL=0")
    context.options |= ssl.OP_LEGACY_SERVER_CONNECT
    request = urllib.request.Request(URL, headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(request, timeout=TIMEOUT, context=context) as page:
        return page.read()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--page", type=Path, metavar="FILE")
    arguments = parser.parse_args()
    try:
        page = arguments.page.read_bytes() if arguments.page else fetch()
    except (OSError, http.client.HTTPException) as error:
        # The portal can be down, or closed to GitHub. That is not a change.
        warn(f"the ePorezi portal does not answer: {error}")
        return

    if not LOGIN_PAGE.search(page):
        # For example a maintenance page. If it stays, a person must look.
        sys.exit("The portal answers with another page than the login page.")

    known = KNOWN.read_text().strip()
    found = digest(page)
    if found == known:
        print("The scripts of the ePorezi login page did not change.")
        return
    report(
        "The ePorezi login page changed",
        f"The scripts of {URL} changed.\n\n"
        f"- Known hash: `{known}`\n"
        f"- New hash: `{found}`\n\n"
        "1. Compare the messages of the page with `crates/steel-bridge`.\n"
        "2. Do the ePorezi login with a real card (`docs/release-check.md`).\n"
        "3. Put the new hash into `docs/smartbox-page.sha256`.\n",
    )


if __name__ == "__main__":
    main()
