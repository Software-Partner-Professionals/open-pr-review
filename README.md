# Review Loop

Plan a synthetic code or document review and record local checks in SQLite.
The Rust executable stops before model execution. The assessment examples
illustrate the handoff. No credentials or external services are used.

* [Build, install and run the offline smoke test](review-loop/references/setup.md)
* [Freeze a supplied patch or local branch and recheck it on resume](review-loop/references/setup.md#freeze-a-change)
* [Coordinate a review](review-loop/SKILL.md)
* [Read Contract 1](review-loop/references/contract.md)
* [Record and recover synthetic attempts, coverage and charges](review-loop/references/ledger.md)

## Build and verify

Use a POSIX host, stable Rust with Cargo, a C compiler for bundled SQLite and
the cached dependencies in Cargo.lock. The test suite and branch mode use
system Git with `--attr-source` support. The distribution, installation and
tests need no Python. Historical fixture names such as `src/client.py` are
opaque paths in synthetic data. Their contents are never executed.

From the checkout root, run these checks offline. Use a writable temporary
directory for build output. The checkout can stay read-only.

```sh
export CARGO_TARGET_DIR="$(mktemp -d)"
cargo fmt --check
cargo clippy --offline --locked --all-targets -- -D warnings
cargo test --offline --locked
```

Pin the skill, executable and configuration together by full commit ID.
The Rust release keeps `0.1.0-smoke.2`, Contract 1 and Frozen brief 1 so the
same inputs retain their original comparison IDs. The freeze command only
prepares inputs. Keep its reversible output private.
