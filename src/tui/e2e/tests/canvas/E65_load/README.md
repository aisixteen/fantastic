# E65 load

A canvas under load, measured: `LOAD_N` two-way terminals (each streams a line
every 200 ms; a sample is typed into) over a heavy shader background (`raymarch-rings`, picked on the background agent). It reports
keystroke→echo latency, frame rate, row-store rows/s by kind and by agent/verb,
store growth on disk, and host call lines/s. A disk guard (`LOAD_DISK_MB`,
default 200) stops the load before the store fills the disk.

Step it: `LOAD_N=10`, then `100`, then `1000` — never straight to 1000.

    LOAD_N=10 cargo run --manifest-path e2e/Cargo.toml --locked -- probe src/tui/e2e/tests/canvas/E65_load
