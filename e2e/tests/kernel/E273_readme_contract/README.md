# `readme_contract` (E273) — host docs name no client tech

Free: no model, no kernel. A static scan: no host bundle `readme.md` and no `sentence` literal in a bundle source names a frontend or client technology (`DENY` in `probe.rs`). Ported from the former Python `integration_tests/decoupling/test_readme_contract.py`.

```sh
cargo run --manifest-path e2e/Cargo.toml --locked -- --only-free --id readme_contract
```
