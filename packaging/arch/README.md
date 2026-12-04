# Arch Linux package (AUR)

`PKGBUILD` builds two packages from the release tarball `Better-Kumo-Linux-x64-<version>-webkit.tar.gz`; nothing
is compiled:

| Package | Installs | Depends on |
|---|---|---|
| `better-kumo-bin` | `/usr/bin/better-kumo`, `/usr/bin/kumo-mcp`, the app-menu entry and icon (from `packaging/linux`, as in the `.deb`) | GTK 3, WebKitGTK 4.1, libayatana-appindicator (loaded at run time), D-Bus |
| `kumo-mcp-bin` | `/usr/bin/kumo-mcp` only, for a server without a desktop | glibc, libgcc |

They conflict, since both own `/usr/bin/kumo-mcp`; `better-kumo-bin` provides `kumo-mcp`. The AUR repository is
`better-kumo-bin` (the pkgbase); both packages appear on the AUR from it.

The copy here is the one last checked by hand and need not be the newest version. On every release the `aur` job
of `.github/workflows/release.yml`:

1. runs `update.sh <version> <tarball>`, which sets `pkgver`, resets `pkgrel` and fills in the checksums;
2. runs `check.sh` in `archlinux:base-devel`: `makepkg` (downloading from the published release), `namcap`,
   installing both packages and checking with `ldd -r` that every library resolves; it writes `.SRCINFO`;
3. uploads `PKGBUILD` and `.SRCINFO` as the `aur` artifact and, when the `AUR_SSH_KEY` secret is set, pushes them
   to `ssh://aur@aur.archlinux.org/better-kumo-bin.git`.

`AUR_SSH_KEY` is the private half of an SSH key added to the maintaining AUR account (My Account → SSH Public Key).
The first push creates the package on the AUR.

Check it locally (on Apple Silicon this runs emulated and takes a few minutes):

```sh
docker run --rm --platform linux/amd64 -v "$PWD/packaging/arch:/pkg" archlinux:base-devel /pkg/check.sh
```

A change to the PKGBUILD alone (dependencies, files) without a new release needs `pkgrel` raised by hand and pushed
to the AUR with a new `.SRCINFO`.

`namcap` reports `libayatana-appindicator` as possibly unneeded: Better Kumo loads it with `dlopen`, so it is not
in the program's linked libraries, but the tray needs it.
