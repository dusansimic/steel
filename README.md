# Steel

Steel is a native GNOME app for Serbian ID cards.

Steel is not an official app. It is not connected with the Ministry of Interior
or the Tax Administration.

![The data of a card, here of a fictional person](data/screenshots/card.png)

![The Sign In view](data/screenshots/sign-in.png)

## What it does

- It shows the data and the photo on the card. It saves them as a PDF file and
  prints them.
- It sets up Firefox and Chromium to log in to eUprava with the card.
- It does the work of the SmartBox app for ePorezi: it signs the login and the
  tax forms. Each signature asks for your PIN.
- It shows how long the certificates of the card are valid.
- It changes the PIN of the card.

Steel does not connect to the internet. It does not keep the data of your card.
A file with the data exists only when you save one.

The interface is in English and in Serbian (Cyrillic and Latin).

## Install

You need:

- a smart card reader,
- the smart card service of your computer. On Fedora:

  ```sh
  sudo dnf install pcsc-lite pcsc-lite-ccid
  sudo systemctl enable --now pcscd.socket
  ```

Get `steel-x86_64.flatpak` or `steel-aarch64.flatpak` from the
[releases page](https://github.com/dusansimic/steel/releases). If the page is
empty, there is no release yet. Then run, for example:

```sh
flatpak install --user steel-x86_64.flatpak
```

The release notes show how to check the download.

For eUprava, use a browser from the packages of your distribution. A browser from
Flathub or from the Snap store cannot use the card.

## What is not tested

All automatic tests use a virtual card. Nobody has tested Steel with a real card
yet. [Issue #1](https://github.com/dusansimic/steel/issues/1) has the list:

- the eUprava login in Firefox and Chromium with the module of Steel,
- the ePorezi login and signature with an empty PIN field on the page,
- the access to the card service from the Flatpak,
- the question for the number of PIN attempts, and whether it uses one.

The PIN change is not tested with a real card. After three wrong PINs the card
locks, and only the police (MUP) can unlock it.

## Development

You need [mise](https://mise.jdx.dev) and podman or docker.

```sh
mise trust
mise run ci
```

See [docs/development.md](docs/development.md).

## Licence

BSD 2-Clause. See [LICENSE](LICENSE).

[THIRD_PARTY.md](THIRD_PARTY.md) names the projects that Steel has code or
knowledge from. [data/licences.txt](data/licences.txt) has the notices of all
code of other people in the program. Steel installs both files, and About Steel
shows the notices. The Flatpak also has the PCSC lite library, with its notice.
