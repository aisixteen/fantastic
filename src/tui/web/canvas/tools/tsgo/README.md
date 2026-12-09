# Pinned tsgo — the TypeScript check with no npm

`scripts/tsgo.sh` typechecks the canvas (and the demo) with **typescript-go**
(`tsgo`, Microsoft's Go port of `tsc`), never the npm `typescript` package. The
build path touches **no npm registry and no node_modules**: the checker is one Go
binary, built from pinned source and verified by sha256.

## Layout

```
tools/tsgo/
  SHA256SUMS              # integrity manifest, verified by tsgo.sh before every run
  <platform>/tsgo         # the built binary (untracked), e.g. linux-x64/
```

`tsgo.sh` selects `<platform>` from `uname -sm` (the same names as
`tools/esbuild/`) and refuses to run if the binary's sha256 does not match
`SHA256SUMS`.

## Provenance / how it is built (pinned, reproducible)

`tsgo.sh` builds the binary itself when it is missing:

```sh
GOTOOLCHAIN=go1.26.11 CGO_ENABLED=0 GOFLAGS=-trimpath \
  GOBIN="$PWD/tools/tsgo/<platform>" \
  go install github.com/microsoft/typescript-go/cmd/tsgo@v0.0.0-20260820064610-89d5d5b2849a
```

- pinned: **typescript-go commit 89d5d5b2** (module pseudo-version
  `v0.0.0-20260820064610-89d5d5b2849a`, reports `Version 7.1.0-dev`), built with
  **go1.26.11**
- Go ≥ 1.21 on PATH is the only requirement (it fetches go1.26.11 itself); the
  toolchain and the module come through Go's checksum database.
- platforms in `SHA256SUMS`: `linux-x64`, `darwin-arm64`

## Adding a platform

Build it with the command above on that platform (or with `GOOS`/`GOARCH` set and
no `GOBIN` from another machine), hash it, and add the line to `SHA256SUMS`.
Changing the commit or the Go version re-hashes every platform.
