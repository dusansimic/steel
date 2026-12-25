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

| Task            | What it does                                                        |
| --------------- | ------------------------------------------------------------------- |
| `mise run setup` | Gets the published image, or builds it                             |
| `mise run lint`  | Format, clippy, cargo-deny, shellcheck, actionlint, zizmor         |
| `mise run test`  | Unit and integration tests, coverage in `test-output/coverage/`    |
| `mise run ci`    | `lint` and `test`, the same as GitHub                              |
| `mise run shell` | A shell in the container                                           |

Arguments after the task name go to the command. For example,
`mise run test -- reset` runs only the tests that have `reset` in the name.

## The test with pcscd

`mise run test` skips the test that uses the real `pcscd` and the virtual
reader, because it needs root. With rootless podman, run `mise run shell` and
then:

```sh
cargo test -p steel-virtual-card --test pcscd -- --ignored
```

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
