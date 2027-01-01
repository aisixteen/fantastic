# The desktop app: installers

The desktop app (`fantastic-app`) is one window on a running canvas: it opens a
URL, or a folder's running canvas; the `fantastic` CLI ships inside it. Its installers are
on the same [release](https://github.com/aisixteen/fantastic/releases/latest),
beside `SHA256SUMS-app`:

| system | installer |
|---|---|
| macOS 14+, Apple silicon | `fantastic-app-aarch64-apple-darwin.dmg` (notarized) |
| Windows 10/11 x64 | `fantastic-app-x86_64-pc-windows-msvc-setup.exe` (per user, no admin) |
| x86_64 Linux: Ubuntu 24.04+, Debian 13+ | `fantastic-app-x86_64-unknown-linux-gnu.deb` (`sudo apt install ./…deb`) |

The `.deb` installs `/usr/bin/fantastic-app` and `/usr/bin/fantastic`, with
`Depends: libwebkit2gtk-4.1-0, libgtk-3-0` and `Recommends: fonts-dejavu-core`.
On a minimal system installed with `--no-install-recommends`, add
`fonts-dejavu-core` and `libgl1-mesa-dri`; `fantastic-app --fullscreen` then runs it
fullscreen, with no desktop environment. The session must set `SHELL`, as a
login does: the app starts each canvas in the login environment `$SHELL` prints.

Other Linux distributions: a Flatpak is planned
([#82](https://github.com/aisixteen/fantastic/issues/82)). There is no AppImage:
the distributions' WebKitGTK finds its helper processes at a path compiled into
the library, so an AppImage works only by patching that library.

Verify before you install:

```sh
spctl -a -vvv -t open --context context:primary-signature fantastic-app-aarch64-apple-darwin.dmg   # macOS: source=Notarized Developer ID
gpg --import fantastic-app-linux-signing-key.asc && gpg --verify fantastic-app-x86_64-unknown-linux-gnu.deb.asc fantastic-app-x86_64-unknown-linux-gnu.deb
```

```powershell
Get-AuthenticodeSignature .\fantastic-app-x86_64-pc-windows-msvc-setup.exe   # Status: Valid
```

The Linux key's fingerprint is the one in [`SECURITY.md`](../SECURITY.md#verifying-downloads).
CI builds and tests the installers; the maintainer signs them by hand.

