#!/bin/sh
# repro.sh — the generic reproducible-build scripts (#599, item 2 of its tests):
# two builds of the same commit give the same checksum, and a changed byte
# fails the verify step. It builds a one-file crate with no dependencies
# (binary `hello`, no network), committed in a scratch git repository and
# cloned to two different paths; the second build also runs with another
# umask and TZ. Needs cargo and git.
# Run from anywhere: sh scripts/build/tests/repro.sh
set -eu

HERE=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
BUILD=$(CDPATH= cd -- "$HERE/.." && pwd)
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
FAIL=0

ok()   { printf 'ok: %s\n' "$1"; }
fail() { printf 'FAIL: %s\n' "$1" >&2; FAIL=1; }

# The crate. `debug = "line-tables-only"` puts source paths into the binary,
# so the two checkout paths would differ in it without the path remap.
mkdir -p "$T/origin/src"
cat > "$T/origin/Cargo.toml" <<'EOF'
[package]
name = "hello"
version = "0.1.0"
edition = "2021"

[[bin]]
name = "hello"
path = "src/main.rs"

[profile.release]
debug = "line-tables-only"

[workspace]
EOF
cat > "$T/origin/src/main.rs" <<'EOF'
fn main() {
    let built = option_env!("SOURCE_DATE_EPOCH").unwrap_or("unset");
    println!("hello, built at {built}");
    if std::env::args().count() > 3 {
        panic!("too many arguments");
    }
}
EOF
( cd "$T/origin" && cargo generate-lockfile --offline --quiet )
git -C "$T/origin" init -q
git -C "$T/origin" add -A
GIT_AUTHOR_DATE=1700000000 GIT_COMMITTER_DATE=1700000000 \
  git -C "$T/origin" -c user.name=repro -c user.email=repro@example.invalid commit -q -m hello
git clone -q "$T/origin" "$T/a"
git clone -q "$T/origin" "$T/checkout-b"

# build <checkout> <out dir>: the binary into <out dir>, and its SHA256SUMS.
build() {
  bin=$(cd "$1" && sh "$BUILD/fixed-env.sh" hello 2>/dev/null | tail -n 1)
  mkdir -p "$2"
  cp "$bin" "$2/"
  ( cd "$2" && sh "$BUILD/checksum.sh" hello > /dev/null )
}

# 1. two builds of the same commit, at different paths, umasks and TZs.
(unset SOURCE_DATE_EPOCH; umask 022; TZ=UTC build "$T/a" "$T/out-a")
(unset SOURCE_DATE_EPOCH; umask 077; TZ=Asia/Tokyo build "$T/checkout-b" "$T/out-b")
if cmp -s "$T/out-a/SHA256SUMS" "$T/out-b/SHA256SUMS"; then ok same_commit_same_checksum
else fail same_commit_same_checksum; cat "$T/out-a/SHA256SUMS" "$T/out-b/SHA256SUMS" >&2; fi

# 2. the epoch is the commit time.
if [ "$("$T/out-a/hello")" = "hello, built at 1700000000" ]; then ok epoch_is_the_commit_time
else fail "epoch_is_the_commit_time: $("$T/out-a/hello")"; fi

# 3. the checksum file is `<sha256>  hello`, one line.
if grep -Eq '^[0-9a-f]{64}  hello$' "$T/out-a/SHA256SUMS" && [ "$(wc -l < "$T/out-a/SHA256SUMS")" -eq 1 ]; then
  ok checksum_file_format
else fail checksum_file_format; cat "$T/out-a/SHA256SUMS" >&2; fi

# 4. verify: a rebuild in the other checkout matches the first build's file.
if (cd "$T/checkout-b" && sh "$BUILD/verify.sh" hello "$T/out-a/SHA256SUMS" 2>/dev/null); then ok verify_passes_on_a_rebuild
else fail verify_passes_on_a_rebuild; fi

# 5. one changed byte in the built binary: its checksum no longer verifies.
mkdir -p "$T/out-c"
cp "$T/out-a/hello" "$T/out-c/hello"
b=$(dd if="$T/out-c/hello" bs=1 skip=100 count=1 2>/dev/null | od -An -tu1 | tr -d ' ')
printf "$(printf '\\%03o' $(( (b + 1) % 256 )))" \
  | dd of="$T/out-c/hello" bs=1 seek=100 count=1 conv=notrunc 2>/dev/null
( cd "$T/out-c" && sh "$BUILD/checksum.sh" hello > /dev/null )
if cmp -s "$T/out-a/SHA256SUMS" "$T/out-c/SHA256SUMS"; then fail "changed_binary_byte_changes_checksum"
else ok changed_binary_byte_changes_checksum; fi
if (cd "$T/a" && sh "$BUILD/verify.sh" hello "$T/out-c/SHA256SUMS" 2>/dev/null); then fail changed_binary_byte_fails_verify
else ok changed_binary_byte_fails_verify; fi

# 6. one changed byte in the source (same commit, dirty tree): verify fails.
sed 's/hello, built/jello, built/' "$T/checkout-b/src/main.rs" > "$T/main.rs"
cp "$T/main.rs" "$T/checkout-b/src/main.rs"
if (cd "$T/checkout-b" && sh "$BUILD/verify.sh" hello "$T/out-a/SHA256SUMS" 2>/dev/null); then fail changed_source_byte_fails_verify
else ok changed_source_byte_fails_verify; fi

# 6b. checksum.sh hashes the raw binary and its release archives (owner 2026-12-12):
# hello, hello-<target>.tar.gz and hello-<target>.zip get a line each; other files none.
mkdir "$T/out-d" && cp "$T/out-a/hello" "$T/out-d/hello"
printf a > "$T/out-d/hello-x86_64.tar.gz"; printf b > "$T/out-d/hello-x86_64.zip"; printf c > "$T/out-d/notes.md"
( cd "$T/out-d" && sh "$BUILD/checksum.sh" hello > /dev/null )
if [ "$(wc -l < "$T/out-d/SHA256SUMS")" -eq 3 ] && grep -q '  hello-x86_64.tar.gz$' "$T/out-d/SHA256SUMS" \
   && grep -q '  hello-x86_64.zip$' "$T/out-d/SHA256SUMS" && ! grep -q notes.md "$T/out-d/SHA256SUMS"; then ok checksum_binary_and_archives
else fail checksum_binary_and_archives; cat "$T/out-d/SHA256SUMS" >&2; fi

# 7. a checksum file with no line for the binary fails verify.
printf '%064d  other\n' 0 > "$T/other.sums"
if (cd "$T/a" && sh "$BUILD/verify.sh" hello "$T/other.sums" 2>/dev/null); then fail missing_line_fails_verify
else ok missing_line_fails_verify; fi

if [ "$FAIL" != 0 ]; then echo "repro: FAILED" >&2; exit 1; fi
echo "ok: two builds of one commit verify, a changed byte does not"
