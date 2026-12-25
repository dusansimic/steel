#!/usr/bin/env python3
"""Reports an OpenSC release that has the driver for the Serbian ID card. From
then on, Linux distributions can get the card without our PKCS#11 module."""

import urllib.error

from report import github, report, warn

# Only the name of the file is used here. Do not copy code from OpenSC (LGPL).
DRIVER = "repos/OpenSC/OpenSC/contents/src/libopensc/card-srbeid.c"


def has_driver(ref):
    try:
        github(f"{DRIVER}?ref={ref}")
    except urllib.error.HTTPError as error:
        if error.code == 404:
            return False
        raise
    return True


def main():
    release = github("repos/OpenSC/OpenSC/releases/latest")["tag_name"]
    if not has_driver(release):
        print(f"OpenSC {release} does not have the srbeid driver.")
        # Without this check, a new name of the file would hide the driver.
        if not has_driver("master"):
            warn("the srbeid driver is not on the OpenSC master branch either")
        return
    report(
        f"OpenSC {release} has the srbeid driver",
        f"The release {release} of OpenSC has the driver for the Serbian ID card:\n"
        f"https://github.com/OpenSC/OpenSC/releases/tag/{release}\n\n"
        "When Fedora ships this release, the browser can see the card two times. "
        "Then release Steel without its PKCS#11 module.\n",
        # One issue for each release, also after somebody closed it.
        state="all",
    )


if __name__ == "__main__":
    main()
