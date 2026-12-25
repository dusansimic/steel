# An Ubuntu 26.04 system for the test of the installed Flatpak, see smoke.sh.
FROM docker.io/library/ubuntu:26.04
RUN apt-get update \
    && apt-get install --yes --no-install-recommends \
        ca-certificates flatpak pcscd vsmartcard-vpcd \
        # The virtual card
        gcc libc6-dev libpcsclite-dev pkg-config rustup \
        # The test
        opensc p11-kit \
        at-spi2-core dbus gir1.2-atspi-2.0 gir1.2-gtk-3.0 python3-gi \
        python3-pytest xauth xdotool xvfb \
    && rm -rf /var/lib/apt/lists/*
