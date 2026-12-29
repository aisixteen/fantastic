#!/bin/sh
# Run the built end-to-end program in a rootless podman container (#1286): a test, and a model
# that drives one, sees neither this machine's home folder, nor its other files, nor the sources
# of the tests.
#
#   cargo build --manifest-path e2e/Cargo.toml --locked
#   e2e/target/debug/fantastic-e2e build --out /tmp/e2e-art --profile debug
#   E2E_ARTIFACTS=/tmp/e2e-art e2e/in-container.sh --no-model
#
# Every argument goes to the program as it is, and its exit code is this script's; 2 is this
# script's own refusal. Nothing is built or downloaded. README.md ("In a container") says what
# the container holds.
set -eu

die() {
    echo "in-container: $*" >&2
    exit 2
}

[ "$(uname -s)" = Linux ] || die "it needs Linux: the container runs on this machine's own /usr"
command -v podman >/dev/null 2>&1 || die "podman is not installed"
command -v awk >/dev/null 2>&1 || die "awk is not installed"
[ "$(id -u)" != 0 ] || die "start it as an ordinary user: podman run by root is not rootless"

E2E=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
REPO=$(CDPATH= cd -- "$E2E/.." && pwd -P)

# ── what is run ─────────────────────────────────────────────────────────────
# The container holds no source and no toolchain, so the kernels and the CLI are prebuilt.
[ -n "${E2E_ARTIFACTS:-}" ] ||
    die "E2E_ARTIFACTS is unset: build the binaries first (fantastic-e2e build --out <dir>) and name <dir>"
[ -d "$E2E_ARTIFACTS" ] || die "E2E_ARTIFACTS is not a folder: $E2E_ARTIFACTS"
artifacts=$(CDPATH= cd -- "$E2E_ARTIFACTS" && pwd -P)

# The newer of the debug and the release build.
target=${CARGO_TARGET_DIR:-$E2E/target}
program=
for p in "$target/debug/fantastic-e2e" "$target/release/fantastic-e2e"; do
    [ -x "$p" ] || continue
    if [ -z "$program" ] || [ "$p" -nt "$program" ]; then program=$p; fi
done
[ -n "$program" ] ||
    die "no built program in $target: cargo build --manifest-path e2e/Cargo.toml --locked"
program=$(CDPATH= cd -- "$(dirname -- "$program")" && pwd -P)/fantastic-e2e

# ── what is left behind, and what is not ────────────────────────────────────
stamp=$(date +%Y%m%d-%H%M%S)-$$
name=fantastic-e2e-$stamp
work=$(mktemp -d "${TMPDIR:-/tmp}/$name.XXXXXX")
run=
client=
cleanup() {
    trap '' INT TERM HUP
    podman rm --force --ignore --time 30 "$name" >/dev/null ||
        echo "in-container: the container may still be there: podman rm --force $name" >&2
    # a file podman made in the root belongs to one of the user's subordinate ids
    rm -rf "$work" 2>/dev/null || podman unshare rm -rf "$work"
    # a run that wrote nothing (--list, a refusal) leaves no folder
    [ -z "$run" ] || rmdir "$run/e2e" "$run/canvas" "$run" 2>/dev/null || :
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP

# podman's --volume and --tmpfs split at a colon
for p in "$REPO" "$artifacts" "$program" "$work"; do
    case $p in *:*) die "a path with a colon cannot be mounted: $p" ;; esac
done

# ── the root: this machine's /usr and /opt, a small /etc, nothing else ──────
root=$work/root
home=/home/e2e
mkdir -p "$root/etc" "$root/usr" "$root/opt" "$root/artifacts" "$root$home" "$root$REPO" \
    "$root/proc" "$root/sys" "$root/dev" "$root/run" "$root/tmp" "$root/var/tmp"
: >"$root/fantastic-e2e"

set -- "$root" /fantastic-e2e "$@"
set -- --volume /usr:/usr:ro "$@"
[ ! -d /opt ] || set -- --volume /opt:/opt:ro "$@"
for d in bin sbin lib lib32 lib64 libx32; do
    if [ -L "/$d" ]; then
        ln -s "$(readlink "/$d")" "$root/$d"
    elif [ -d "/$d" ]; then
        mkdir "$root/$d"
        set -- --volume "/$d:/$d:ro" "$@"
    fi
done

# /etc BY NAME: what the dynamic loader, TLS, fonts, Python and the browsers read. Nothing
# that is not on this list is copied, so no shadow file, ssh key or sudoers.
for f in alternatives ca-certificates/extracted chromium.d crypto-policies fonts gtk-3.0 \
    ld.so.cache ld.so.conf ld.so.conf.d localtime mime.types os-release \
    pki/ca-trust/extracted pki/tls/cert.pem pki/tls/certs pki/tls/openssl.cnf \
    protocols services ssl/cert.pem ssl/certs ssl/openssl.cnf; do
    [ -e "/etc/$f" ] || continue
    (cd /etc && cp -RP --parents -- "$f" "$root/etc/")
done
cat >"$root/etc/passwd" <<END
root:x:0:0:root:/:/bin/sh
e2e:x:$(id -u):$(id -g):e2e:$home:/bin/sh
nobody:x:65534:65534:nobody:/:/bin/false
END
cat >"$root/etc/group" <<END
root:x:0:
e2e:x:$(id -g):
nogroup:x:65534:
END
cat >"$root/etc/nsswitch.conf" <<END
passwd: files
group: files
hosts: files dns
END
# podman mounts its own over these three
: >"$root/etc/hosts"
: >"$root/etc/hostname"
: >"$root/etc/resolv.conf"

# ── the repo's place: a copy of what the program reads at run time ─────────
# The program looks for its files where it was built, so the copy is mounted there. No test's
# source is in it (probe.rs, case.rs), nor its README, nor .git. A file the program starts to
# read has to be added here.
tree=$work/tree
mkdir -p "$tree"
cd "$REPO"
keep() { cp -R --parents -t "$tree" -- "$@"; }
# the suite: each test's yamls, without their comments and titles, which say what is checked
# (in-container.awk), one folder deeper too (E190's scenarios); the scenarios (their README is
# checked at load), the UI registry
keep e2e/.e2e-root e2e/ui_registry.yaml
find e2e/tests src/tui/e2e/tests kiosk/e2e/tests -mindepth 3 -maxdepth 4 -type f \
    \( -name test.yaml -o -name kernel.yaml -o -name scenario.yaml \) >"$work/yamls"
while IFS= read -r f; do
    mkdir -p "$tree/${f%/*}"
    awk -f "$E2E/in-container.awk" "$f" "$f" >"$tree/$f"
done <"$work/yamls"
find e2e/scenarios -mindepth 2 -maxdepth 2 -type f \( -name README.md -o -name data.yaml \) \
    -exec cp --parents -t "$tree" -- {} +
# the model plug's sampling: the default, and the local one when there is one
for f in e2e/backends/*.json; do keep "$f"; done
# the product's own files a probe reads: the Python agent's helper (E149, E263 and every panel),
# the marker texts (E141), the system agents' facts and renderers (E91)
keep src/lib/rust/crates/bundles/fantastic-py-agent/res/fantastic_agent.py \
    src/lib/rust/crates/fantastic-ai/src/model_format/res/texts
for f in kiosk/src/fantastic-system-agents/src/renderers/*.js; do
    keep "$f" "kiosk/src/fantastic-system-agents/src/$(basename "$f" .js).rs"
done
# the third-party checkouts two paid tests read (src/fetch.rs), when they are here
for d in tmp/repos/coding/aider/aider tmp/repos/polyglot-benchmark/python/exercises/practice; do
    [ -d "$d" ] || continue
    mkdir -p "$tree/$d"
    set -- --volume "$REPO/$d:$REPO/$d:ro" "$@"
done

# THE RUN FOLDER, the one place of this machine that can be written: a new one for each run, so
# no earlier run's logs are in sight. The program writes in two places, both are in it.
run=$E2E/runs/container-$stamp
mkdir -p "$run/e2e" "$run/canvas" \
    "$tree/e2e/runs" "$tree/src/tui/e2e/runs" "$tree/e2e/dist" "$tree/src/target"
set -- --volume "$tree:$REPO:ro" --volume "$run/e2e:$REPO/e2e/runs" \
    --volume "$run/canvas:$REPO/src/tui/e2e/runs" "$@"
echo "in-container: this run's logs are in $run (e2e: the tests, canvas: the browser tests' files)" >&2

# ── the environment ─────────────────────────────────────────────────────────
# Passed BY NAME: podman reads the value from its own environment, so no value, a key's
# least of all, is on a command line. One that is unset here is unset there.
# The run and the model plug (src/runner.rs, src/ai/backends.rs, src/stores.rs):
# (E2E_TUI_FRAMES can only be a folder under e2e/runs here: that is the run's own)
for v in E2E_PROFILE LANES E2E_CHROME_LANES CHROME E2E_TUI_FRAMES \
    BACKEND FANTASTIC_AI_MODEL 'FANTASTIC_AI_MODEL_*' MAX_TOKENS CTX EFFORT CALL_FORM REPEAT_CHECK \
    OLLAMA_ENDPOINT OPENAI_ENDPOINT RESPONSES_ENDPOINT OPENAI_API_KEY \
    VLLM_ENDPOINT VLLM_API_KEY VLLM_DIALECT VLLM_KV_SLOTS VLLM_KV_OVERFLOW \
    ANTHROPIC_ENDPOINT ANTHROPIC_API_KEY ANTHROPIC_CACHING \
    ANTHROPIC_PRICE_INPUT_PER_MTOK ANTHROPIC_PRICE_OUTPUT_PER_MTOK; do
    set -- --env "$v" "$@"
done
# The settings of one test or another:
for v in IDLE MAX_PASSES NO_PROGRESS SEND_TIMEOUT E2E_WINDOW SHOW_SYSTEM \
    MAX_GROUPS EXERCISES MASTER_INPUT_CHARS_MAX QUEUE_SIZE SAMPLE_EVERY UNATTENDED \
    CYCLES TICK BUILDER_CTX PUZZLE_SEED CANARY_WAIT ARM \
    LATENCY_P95_MS E71_THROTTLE FIDELITY_K FIDELITY_ROUNDS CANVAS_WS_LOG CANVAS_COUNT_RO \
    LOAD_N LOAD_SECONDS LOAD_DISK_MB LOAD_BG LOAD_STREAM LOAD_NOBLUR LOAD_PROFILE LOAD_TRACE \
    LOAD_EXPERIMENTS; do
    set -- --env "$v" "$@"
done

# The container has no graphics device, but this machine's /usr may name a driver that needs one:
# the browser tests' X server crashes in it. Mesa's draws without a device.
mesa=/usr/share/glvnd/egl_vendor.d/50_mesa.json
if [ -f "$mesa" ]; then set -- --env "__EGL_VENDOR_LIBRARY_FILENAMES=$mesa" "$@"; fi

# ── the run ─────────────────────────────────────────────────────────────────
# A Ctrl-C (or a TERM, or a closed terminal) asks the program to stop: it stops its tests, which
# takes it some 12 s, and exits 130. It is killed after 30 s.
code=127
stopped=
signal=
on_signal() {
    signal=$1
    stopped=1
    [ -n "$client" ] || return 0
    podman stop --time 30 "$name" >/dev/null 2>&1 || kill "$client" 2>/dev/null || :
}
trap 'on_signal 130' INT
trap 'on_signal 143' TERM
trap 'on_signal 129' HUP

# tmpfs is noexec unless told otherwise, and tests run programs they put there. No label: a
# relabel would change the files of this machine. No log: the program writes its own.
memory=rw,exec,nosuid,nodev,mode=1777
podman run --rm --name "$name" --log-driver none \
    --userns keep-id --read-only --security-opt label=disable \
    --http-proxy=false --pids-limit=-1 --shm-size 2g \
    --tmpfs "/tmp:$memory" --tmpfs "$home:$memory" \
    --tmpfs "$REPO/e2e/dist:$memory" --tmpfs "$REPO/src/target:$memory" \
    --volume "$program:/fantastic-e2e:ro" --volume "$artifacts:/artifacts:ro" \
    --env E2E_ARTIFACTS=/artifacts --env "HOME=$home" --env LANG=C.UTF-8 --env SHELL=/bin/bash \
    --env PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin \
    --workdir "$REPO/e2e" --rootfs "$@" </dev/null & # the options go on, then the root and the program
client=$!
[ -z "$signal" ] || on_signal "$signal"

# A signal ends the wait early, not the run: wait again for the program's own exit code (127
# here is a client already waited for).
while :; do
    stopped=
    got=0
    wait "$client" || got=$?
    [ "$got" = 127 ] || code=$got
    [ -n "$stopped" ] || break
done
# a run that was stopped is never a pass
if [ -n "$signal" ] && [ "$code" = 0 ]; then code=$signal; fi
exit "$code"
