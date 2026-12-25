# Vendored sources

The Flatpak build has no network, so the sources are in this repository. They
are plain copies, because a repository with SHA-256 objects cannot have SHA-1
submodules. Do not edit these files. Local changes are patches in `patches/`.

| Directory | Origin | Commit | Licence | Not copied |
| --------- | ------ | ------ | ------- | ---------- |
| `srb-id-pkcs11/` | <https://github.com/ubavic/srb-id-pkcs11> | `7a1190ae50818287c68ae33576f86f28e1282ad4` | Unlicense | `.github/`, `.gitignore`, `testdata/` (test keys) |
| `zig-packages/pcsc-*/` | <https://github.com/ubavic/pcsc-z> | `93a8112734f30f2c8866434302819415b822edf4` | MIT | tests, examples, `_build/` (built libraries) |
| `zig-packages/base-*/` | <https://github.com/kofi-q/base-z> | `347191af7460c414dd6af5bb277e095259e33043` | MIT | files that the package does not list |

`srb-id-pkcs11` needs `pcsc-z`, and `pcsc-z` needs `base-z`. The name of a
package directory is the package hash from `build.zig.zon`. `zig build --system
vendor/zig-packages` uses these directories and downloads nothing.

`zig build --system` does not check the content of a directory. So
`zig-packages.hashes` gives the hash of each directory as it is here, and the
build stops if `zig fetch` prints another hash. The hash of `pcsc` there is not
the name of its directory, because `_build/` is not here.

## Patches

`mise run module` applies the patches to a copy of `srb-id-pkcs11/`. The build
stops if a patch does not apply.

| Patch | Reason |
| ----- | ------ |
| `0001-serialise-the-entry-points.patch` | A use after free when two threads use the module |
| `0002-erase-the-pin-and-close-failed-connections.patch` | Copies of the PIN stay in memory, and a failed `C_OpenSession` keeps its connection |

`mise run module` builds the module. Its unit tests need `testdata/`, so run
them in the original repository, with the patches applied.

## How to update

1. Replace `srb-id-pkcs11/` with the new commit:
   `git archive COMMIT LICENSE README.md build.zig build.zig.zon src`.
2. Read the URL and the hash of each package in `build.zig.zon`, and then in the
   `build.zig.zon` of each package.
3. For each package, check that `zig fetch` of a clean copy of the commit prints
   the hash. Then copy `LICENSE`, `README.md`, `build.zig`, `build.zig.zon` and
   `src/` into `zig-packages/HASH/`.
4. Write the hash that `zig fetch` prints for each `zig-packages/HASH/` into
   `zig-packages.hashes`.
5. Check that each patch is still necessary and applies.
6. Change the tables above and `THIRD_PARTY.md`. Run `mise run licences`, and change
   the legal sections of About Steel (`app/src/about.rs`) if necessary.
7. Run `mise run module` and `mise run test:stack`.
