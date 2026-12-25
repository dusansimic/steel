# Steel

Steel is a native GNOME app for Serbian ID cards.

- It shows the data on the card.
- It lets Firefox and Chromium use the card to log in to eUprava.
- It does the work of the SmartBox app for ePorezi.

Steel is not an official app. It is not connected with the Ministry of Interior
or the Tax Administration.

**Status:** in development. There is no release yet.

## Development

You need [mise](https://mise.jdx.dev) and podman or docker.

```sh
mise trust
mise run ci
```

See [docs/development.md](docs/development.md).

## Licence

BSD 2-Clause. See [LICENSE](LICENSE).
