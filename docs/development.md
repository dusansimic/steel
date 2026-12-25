# Development

## What you need

- [mise](https://mise.jdx.dev)
- podman (rootless) or docker

Do not install GTK or other libraries on your computer. They are in the
development container: Fedora 44 with libadwaita 1.9. Thus the code cannot use
a newer API by accident.

## Start

```sh
mise trust
mise run setup
mise run ci
```

| Task                | What it does                                                                |
| ------------------- | --------------------------------------------------------------------------- |
| `mise run setup`    | Gets the published image, or builds it                                      |
| `mise run dev`      | Starts the app with a virtual card on your display                          |
| `mise run lint`     | Format, clippy, cargo-deny, shellcheck, actionlint, zizmor, ruff, data, po  |
| `mise run test`     | Unit and integration tests, coverage in `test-output/coverage/`             |
| `mise run test:gui` | Interface tests in a virtual X server, screenshots in `test-output/screenshots/`, sample PDF files in `test-output/pdf/` |
| `mise run test:e2e` | The real program with `pcscd` and a virtual card, in `test-output/e2e/`     |
| `mise run module`   | Builds the PKCS#11 module for x86_64 and aarch64                            |
| `mise run licences` | Writes the licence notices into `data/licences.txt`                         |
| `mise run test:stack` | Tests the module with `pcscd`, p11-kit and NSS                            |
| `mise run ci`       | All checks above, the same as GitHub                                        |
| `mise run shell`    | A shell in the container                                                    |

Arguments after the task name go to the command. For example,
`mise run test -- reset` runs only the tests that have `reset` in the name.

## Demo mode

`mise run dev` builds the app with the feature `demo` and starts it with
`--demo`. The app shows a fictional person, and no reader is necessary. A second
word selects a scenario, for example `mise run dev -- no-card`.
`mise run dev -- help` shows all scenarios. A release build does not have the
feature or the virtual card.

The container gets your Wayland or X11 display and your session bus. The bus
gives the light or dark style and the accent colour.

## The app

`app/` has the GTK app. The Blueprint files are in `app/ui/`. The build script
of the crate compiles them into a resource in the program, so `cargo build` and
Meson do the same.

`sheet.rs` draws the page for the printer and for the PDF file. GTK runs the
main loop while it makes a PDF, so do not call it in a future. GTK also does not
report a write error. Thus the PDF goes to a file in memory first, and Steel
writes it to the place that the user selected.

One worker thread owns the card (`worker.rs`). It sends one `State` for each
change, and the window shows only what the last state contains.

The `ePorezi` bridge (`crates/steel-bridge`) runs while the window is open. Its
requests go to the same worker (`signer.rs`), and `signing.rs` shows the PIN
dialog. Each insertion of a card has a number. A signature carries the number of
the card that the dialog was opened for, so no other card gets the PIN. Start
Steel with `--test-portal` to accept the test portal too.

The PIN change (`pin_change.rs`) goes the same way, and only one of the two
dialogs runs at a time.

The interface tests (`app/tests/gui.rs`) run one time in each language. `mise run
test:gui -- copy` runs only the tests that have `copy` in the name.

## Browser support for eUprava

The browser loads the PKCS#11 module, so Steel only installs it.
`browser_support.rs` has the files, and `browser.rs` the row and the dialogs.

| File                                        | Content                          |
| ------------------------------------------- | -------------------------------- |
| `~/.local/share/steel/libsrb-id-pkcs11.so`  | A copy of the module of Steel    |
| `~/.config/pkcs11/modules/steel.module`     | Tells p11-kit where the copy is  |

In the Flatpak, these are the directories of the host (`HOST_XDG_DATA_HOME` and
`HOST_XDG_CONFIG_HOME`, or the defaults). The first line of `steel.module` shows
that Steel wrote it. Steel does not delete a file without this line, and asks
before it replaces a file that is not as Steel wrote it. A new module replaces the old file, so a browser that loaded the old
one keeps it.

Meson installs the module into `LIBDIR/steel/`, and Steel finds it there. Run
`mise run module` before `meson setup`, or use `--reconfigure` after it. Without it, a development build cannot install the
support. A debug build takes the file that `STEEL_MODULE_SOURCE` names instead.

The interface tests use a new home directory for each test, and a fake browser
that only writes down the addresses that Steel opens.

## Translations

The text in the source is English. `po/sr.po` is Serbian Cyrillic and
`po/sr@latin.po` is Serbian Latin. After you change a text, get the new template
and merge it:

```sh
mise run shell
meson setup _build
meson compile -C _build steel-pot steel-update-po
```

Then translate the new texts. `mise run lint` fails when a text has no
translation, or when a file with text is not in `po/POTFILES`.

`po/sr@latin.po` has the exact transliteration of `po/sr.po`. `lint` compares it
with the result of the `recode-sr-latin` filter of gettext. To write the Latin
file from the Cyrillic file:

```sh
LC_ALL=C.UTF-8 msgfilter --keep-header -i po/sr.po recode-sr-latin |
    sed -e 's/^# Serbian translation/# Serbian (Latin) translation/' \
        -e 's/^"Language: sr\\n"$/"Language: sr@latin\\n"/' >po/sr@latin.po
```

The filter keeps Latin words, so a name such as `Steel` or `ePorezi` does not
change.

## Licence notices

The licences of the Rust crates and of the Zig packages demand their notices
with each binary. `mise run licences` (`build-aux/licences.py`) collects them
from the sources of the crates of the release program, without network. It
writes `data/licences.txt`, which Meson installs and About Steel shows.

Run it after each change of `Cargo.lock`, of the Rust version or of `vendor/`.
`mise run lint` fails when you forget it. A crate without a licence file gets
the standard MIT text, and the script stops if such a crate has another licence.

The script does not read the About dialog. When a project comes or goes, change
`THIRD_PARTY.md` and the legal sections in `app/src/about.rs`.

## Accessibility

`tests/e2e/test_accessibility.py` goes through the views and dialogs with the
keyboard. It checks that each control has a name in AT-SPI, that the focus
starts in the dialog, and that Escape closes it. Add a new view or dialog there.

- GTK gives the items of a menu no name. `menu_names.rs` corrects this.
- GTK drops an announcement of a widget that is not on the screen. Use
  `crate::announce`, which sends it from the window.

## Installation with Meson

```sh
mise run shell
meson setup _build --prefix="$PWD/_build/prefix"
meson install -C _build
```

## End to end tests

`tests/e2e/` starts the real app with `pcscd` and the virtual card. Python
drives the window through AT-SPI and `xdotool`. For a signature, Playwright
opens a test page (`tests/e2e/eporezi.html`) in Firefox or Chromium, at the
address of ePorezi. No request leaves the computer.

The tests use the real ports of the bridge, so they run one after the other in
the container. `mise run test:e2e -- -k e4` runs one scenario.

E9 (`tests/e2e/e9_euprava.py`) installs the browser support in Steel, and then
the Firefox of Fedora logs in to a local TLS server with the card. p11-kit
ignores the module files of the user root, so `test-e2e.sh` runs E9 as the user
`nobody`. The test is a separate run, so that the other tests do not collect it. When a test
fails, `test-output/e2e/<test>/` has the logs, the screenshots and the
Playwright trace.

The image contains Playwright and its browsers. Their versions are in
`build-aux/Containerfile`.

## The test with pcscd

`mise run test` skips the test that uses the real `pcscd` and the virtual
reader, because it needs root. With rootless podman, run `mise run shell` and
then:

```sh
cargo test -p steel-virtual-card --test pcscd -- --ignored
```

## The PKCS#11 module

`mise run module` builds `libsrb-id-pkcs11.so` from `vendor/`, with the patches
in `vendor/patches/` (see `vendor/README.md`), without network. The results are in
`target/module/x86_64/` and `target/module/aarch64/`. The browser of the host
loads the module, so it needs only `libpcsclite.so.1` and glibc 2.28 or newer.
`build-aux/check-module.sh` checks this after each build.

## The stack test

`mise run test:stack` runs the test with `pcscd` from the section above. Then it
logs in as a browser does: `pcscd`, the virtual reader, the virtual card, the
module, p11-kit and NSS, to a TLS 1.2 server that asks for a client
certificate. The list of commands that the card received is the proof. The logs
are in `test-output/stack/`. The test needs root in the container.

`tests/stack/threads.py` uses the module from many threads, as a browser can.
Without the patch in `vendor/patches/`, it stops with a segmentation fault.

- p11-kit ignores the module files of the user root. So the programs that use
  the card run as another user.
- The virtual card of this test keeps the PIN check when a program selects the
  application again. NSS asks for the token after the login, and the module then
  selects the application. Only a test with a real card shows that the real card
  does the same.
- `tstclnt -w` and `-W` answer each PIN request of NSS with the same PIN. With a
  wrong PIN, this locks the card. So the test types the PIN on a terminal, one
  time. Never give a stored PIN to a program that uses NSS.

## The container

`build-aux/in-container.sh` starts the container for each task. In the
container, `STEEL_IN_CONTAINER=1` is set and the same script runs the command
directly. GitHub uses this: its jobs run in the container.

- The repository has the same path in the container as on your computer.
- Build results go to `target/container/`, thus each worktree has its own.
- All worktrees share the downloaded crates in the volume `steel-cargo`.
- The containers have no names and publish no ports. You can run tasks in many
  worktrees at the same time.
- New files belong to you. With a docker daemon that runs as root, the script
  gives the container your user ID.
- The script turns off SELinux labels for the container, so that it does not
  change the labels of your files.

Set `STEEL_ENGINE=docker` to use docker when you also have podman. Set
`CARGO_BUILD_JOBS` to limit the number of build jobs.

## The image

`build-aux/Containerfile` defines the image. Its tag is a hash of the files that
go into it: the Containerfile, its ignore file, `mise.toml` and `mise.lock`
(`build-aux/image-tag.sh`). A change of one of these files gives a new image.

GitHub publishes the image as `ghcr.io/dusansimic/steel-dev:<tag>` and builds it
again each week, to get new system packages. Run `mise run setup` to get the new
one.

The package on ghcr.io must be public. Without this, `setup` cannot get it and
builds the image on your computer.

A pull request from a fork cannot publish an image. If it changes one of the
files above, a maintainer must run CI from a branch of this repository.

## Tool versions

`mise.toml` pins the tools and `mise.lock` their checksums. After you change a
version, run `mise lock --platform linux-x64,linux-arm64`.

`mise run` does not install these tools on your computer. For your editor
(for example rust-analyzer), run `mise install`. Code that uses GTK needs the
system libraries, so an editor outside the container cannot check it.

## Flatpak

| Task                       | What it does                                                        |
| -------------------------- | ------------------------------------------------------------------- |
| `mise run flatpak`         | Builds `target/flatpak/steel-ARCH.flatpak`, and installs it if you have flatpak |
| `mise run flatpak:smoke`   | Installs the bundle in an Ubuntu container and reads a virtual card |
| `mise run flatpak:sources` | Writes the crates of `Cargo.lock` for the offline build             |

The manifest is `build-aux/me.dusansimic.Steel.yaml`. Both tasks use privileged
containers, because flatpak makes its own sandbox. The first run downloads some
gigabytes. The volumes `steel-flatpak*` keep the downloads for all worktrees.

Run `flatpak:sources` after each change of `Cargo.lock`. `mise run lint` fails
when you forget it.

`build-aux/flatpak/srb-id-pkcs11.yaml` builds the PKCS#11 module from `vendor/`
into `/app/lib/steel/`. `mise run flatpak:smoke` installs the browser support
from the Flatpak and checks it with p11-kit of the test system.

## Releases

1. Set the version in `Cargo.toml`, `meson.build` and the metainfo (a new first
   `<release>`). Run `mise run flatpak:sources`, `mise run licences` and
   `mise run release:check`.
2. Merge, then push the tag `vVERSION`. `release.yml` runs CI for x86_64 and
   aarch64 and makes a draft release.
3. Do [release-check.md](release-check.md), then publish the draft.

## The watch checks

`watch.yml` runs them each week. It opens an issue when:

- the scripts of the ePorezi login page change (`mise run watch:eporezi`),
- an OpenSC release has the `srbeid` driver (`mise run watch:opensc`),
- a crate has a security problem (`mise run watch:advisories`).

On your computer the tasks only print the issue. After a change of the ePorezi
page that does no harm, put the new hash into `docs/smartbox-page.sha256`.
