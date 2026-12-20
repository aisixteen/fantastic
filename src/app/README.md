# Aisixteen Fantastic, the desktop app

The Tauri 2 shell: one window on a canvas, opened by `fantastic-app [--fullscreen] [<folder> | <url>]`. A folder's canvas kernel runs IN THE APP'S OWN PROCESS (the fantastic kernel crates are linked in; there is no `fantastic` subprocess and no CLI): the app seeds a fresh folder, picks the folder's port, boots its kernel with its web host on that port on the loopback (`127.0.0.1`, through the options `--port`/`--host` pass), and the window opens the main canvas's page there. The app decides the address: it reads no record or file of the folder to learn it and asks no agent. The port is the one the app remembers for that folder when it is still free, else a free one; the app keeps each folder's port in its own data folder (`ports.json`, `{folder: port}`), written once the folder is served and again at its stop, so several instances on several folders run at once. A later folder stops the running kernel and boots its own; quitting the app stops it. A URL is opened as it is. `scripts/build/app.sh` builds it (a plain `cargo build`, no npm; installers need `cargo install tauri-cli --version 2.12.1 --locked`); `SMOKE.md` is
the by-hand check.

## Build the Flatpak locally

The Flatpak (#82) is built by `flatpak-builder` from `packaging/flatpak/oleksandr.aisixteen.fantastic.desktop.yml`,
offline: the crates are vendored by the `packaging/flatpak/*-sources.json`
files (regenerate them with `sh packaging/flatpak/generate-sources.sh` after a lockfile
changes). Linux only; install `flatpak` and `flatpak-builder` from your distro, then, from
the repository root:

```sh
flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
flatpak-builder --user --install-deps-from=flathub --force-clean --disable-rofiles-fuse \
  build-dir packaging/flatpak/oleksandr.aisixteen.fantastic.desktop.yml
```

`--install-deps-from=flathub` fetches the GNOME runtime and the Rust and Go SDK
extensions on the first run. To run the result without installing it:

```sh
flatpak-builder --run build-dir packaging/flatpak/oleksandr.aisixteen.fantastic.desktop.yml fantastic-app
```

or install it and start it:

```sh
flatpak-builder --user --install --force-clean build-dir packaging/flatpak/oleksandr.aisixteen.fantastic.desktop.yml
flatpak run oleksandr.aisixteen.fantastic.desktop
```

The sandbox in the manifest (the whole home, the network, the host-spawn portal) is a wide
PLACEHOLDER: the maintainer will revisit it. CI builds the Flatpak only on a manual run,
`gh workflow run ci.yml -f flatpak=true`; it uploads and publishes nothing.
