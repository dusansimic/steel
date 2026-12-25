#!/usr/bin/env python3
"""Reports a security problem of a crate in Cargo.lock."""

import subprocess

from report import report

# The body of an issue has a limit of 65536 characters.
LIMIT = 60000


def main():
    # All downloads first, so that a network error does not look like a finding.
    subprocess.run(["cargo", "fetch", "--locked"], check=True)
    subprocess.run(["cargo", "deny", "fetch", "db"], check=True)
    result = subprocess.run(
        ["cargo", "deny", "--offline", "--color", "never", "check", "advisories"],
        capture_output=True,
        text=True,
        # A failure is the finding.
        check=False,
    )
    print(result.stdout + result.stderr, end="")
    if result.returncode:
        report(
            "cargo deny finds a security problem in a dependency",
            "`cargo deny check advisories` fails:\n\n"
            f"```\n{(result.stdout + result.stderr)[:LIMIT]}\n```\n",
        )


if __name__ == "__main__":
    main()
