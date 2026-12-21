# Host census publisher

The optional Linux binary publishes the same five inputs as the Python service. It uses the existing Rust census parser. The host runs Docker CLI reads under GNU timeout and the dashboard keeps a read-only mount. No Docker socket goes into the dashboard.

From the repository root, with the stable toolchain, a C compiler and Python 3.12, run

~~~sh
cd deployment/brain/v2
cargo test --locked --bin canary-census
cargo build --release --locked --bin canary-census
python3 -B ../../wsl/compare_population.py target/release/canary-census
~~~

For a read-only comparison on the live WSL host, append
`--live-config "$HOME/canary-bots-wsl/deployment/wsl/runtime/config"` to the last command.
Both collectors receive one captured log tail in a private temporary directory.
A missing progress receipt on both sides can be valid. An empty census fails this smoke test.
For a sustained comparison, run the binary with `--directory` pointing at a separate private
folder and `--config-dir` pointing at the existing config folder. Run first with `--prepare`,
then without it. Use `--once` for a single poll. Never run two active writers on the same output.

The service refreshes the snapshot manifest and queries the monitor every 15 seconds.
It preserves the previous census through log rotation. A reader can still see the original
timestamp and age it out. Progress requires overlapping tails from one game boot.
An invalid worker configuration withdraws the source manifest. The public settings
are refreshed during preparation, with only selected fields from the private settings.

## Optional cutover and rollback

Only after an approved comparison, install the tested binary as `~/.local/bin/canary-census`.
Keep the Python service and its installed modules. Install
`canary-monitor-population-rust.conf` as
`~/.config/systemd/user/canary-monitor-population.service.d/rust.conf`.
Reload the user manager and restart just that service. Verify the five files,
the native online total, census age, XP receipt and spending visibility in the dashboard.
To roll back, remove only that drop-in, reload the user manager and restart the same service.
