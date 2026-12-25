"""What the watch checks share: the GitHub API, warnings and issues.

A check opens an issue only when STEEL_WATCH_OPEN_ISSUES is `true`, as in
watch.yml. Without it, it only prints what it would open.
"""

import json
import os
import urllib.request

API = "https://api.github.com"
USER_AGENT = "steel-watch"
TIMEOUT = 30


def warn(message):
    """A warning on the page of the workflow run."""
    print(f"::warning::{message}", flush=True)


def github(path, data=None):
    """The JSON answer of the GitHub API. With `data`, a POST request."""
    headers = {
        "Accept": "application/vnd.github+json",
        "User-Agent": USER_AGENT,
        "X-GitHub-Api-Version": "2022-11-28",
    }
    if token := os.environ.get("GITHUB_TOKEN"):
        headers["Authorization"] = f"Bearer {token}"
    body = None if data is None else json.dumps(data).encode()
    request = urllib.request.Request(f"{API}/{path}", data=body, headers=headers)
    with urllib.request.urlopen(request, timeout=TIMEOUT) as response:
        return json.load(response)


def has_issue(repository, title, state):
    page = 1
    while issues := github(
        f"repos/{repository}/issues?state={state}&per_page=100&page={page}"
    ):
        # The list also has the pull requests.
        if any(i["title"] == title and "pull_request" not in i for i in issues):
            return True
        page += 1
    return False


def report(title, body, state="open"):
    """Opens an issue, unless one in `state` has the same title."""
    repository = os.environ.get("GITHUB_REPOSITORY", "dusansimic/steel")
    warn(title)
    if has_issue(repository, title, state):
        print(f"{repository} already has this issue.")
    elif os.environ.get("STEEL_WATCH_OPEN_ISSUES") == "true":
        github(f"repos/{repository}/issues", {"title": title, "body": body})
        print(f"Opened an issue in {repository}.")
    else:
        print(f"Dry run. The issue for {repository} is:\n\n# {title}\n\n{body}")
