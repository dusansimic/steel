#!/usr/bin/env python3
"""Reports a security problem of a crate in Cargo.lock."""

import json
import subprocess
import sys

from report import report

# The body of an issue has a limit of 65536 characters.
LIMIT = 60000


def finding(line):
    """The text of one problem, or None for another line of the output."""
    entry = json.loads(line)
    fields = entry["fields"]
    if entry["type"] != "diagnostic" or fields["severity"] != "error":
        return None
    crates = ", ".join(label["span"] for label in fields.get("labels", []))
    link = (fields.get("advisory") or {}).get("id")
    link = f" https://rustsec.org/advisories/{link}" if link else ""
    return f"- {fields['message']} ({crates}){link}"


def main():
    # All downloads first, so that a network error does not look like a finding.
    subprocess.run(["cargo", "fetch", "--locked"], check=True)
    subprocess.run(["cargo", "deny", "fetch", "db"], check=True)
    result = subprocess.run(
        ["cargo", "deny", "--offline", "--format", "json", "check", "advisories"],
        capture_output=True,
        text=True,
        # A failure is the finding.
        check=False,
    )
    # The JSON lines go to stderr.
    findings = [text for line in result.stderr.splitlines() if (text := finding(line))]
    if findings:
        report(
            "cargo deny finds a security problem in a dependency",
            "`cargo deny check advisories` fails:\n\n"
            + "\n".join(findings)[:LIMIT]
            + "\n",
        )
    elif result.returncode:
        print(result.stderr, end="")
        sys.exit("cargo deny did not work")
    else:
        print("The dependencies have no known security problem.")


if __name__ == "__main__":
    main()
