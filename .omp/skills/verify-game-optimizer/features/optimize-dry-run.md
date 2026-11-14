# Optimize preview (dry-run)

A user asks the tool to optimize a game but only preview it: the CLI builds recommended NVIDIA driver settings (heuristic with `--quick`, Claude otherwise), an RTSS FPS cap and optional Lossless Scaling settings, prints the preview, and stops before the backup and write steps with `Dry-run mode - no changes applied.`

## Sub-features

- `optimize-quick-dry` heuristic preview, no network (`--quick --dry-run`).
- `optimize-quick-dry-json` the same preview as JSON with `driver_settings`, `rtss_fps_limit`, `reasoning`.
- `optimize-ai-dry` AI preview: gathers PCGamingWiki and benchmark data, then calls Claude, then previews (`--dry-run` without `--quick`).
- `optimize-no-key-fallback` without a configured key the AI path falls back to the heuristic preview with a stderr warning.

## How to get to it (user POV)

- `game_optimizer.exe optimize "Elden Ring" --quick --dry-run --fps 144`
- `game_optimizer.exe --json optimize "Elden Ring" --quick --dry-run --fps 144`
- `game_optimizer.exe optimize "Elden Ring" --dry-run` (AI; needs `ANTHROPIC_API_KEY` or `claude_api_key` in config)

## Driving it with verify.ps1

Preconditions:

- Doctor is healthy; the target profile exists in the DRS store.

- **Quick preview.** Run `remote.sh drive optimize-dry`. Step `02-optimize-quick-dry-run.txt`: `exit: 0`, `Optimization Preview for: Elden Ring`, a `NVIDIA Driver Settings` block (frame rate limit 141 for `--fps 144` with VRR on), `RTSS FPS Limit: 141`, and `Dry-run mode - no changes applied.`
- **Quick preview, JSON.** Step `03-optimize-quick-dry-run-json.txt`: `exit: 0`, parseable JSON containing `driver_settings`.
- **Driver untouched.** Steps `01-get-profile-before.txt` and `04-get-profile-after.txt` are equal once JSON keys are sorted; the fingerprint (DRS db files, backups, LS, RTSS, config) is unchanged; `proxy.log` is empty. `verdict.json` `pass: true`.
- **AI preview reaches the network.** Run `remote.sh drive optimize-dry-ai`. The harness sets a dummy `ANTHROPIC_API_KEY` and the refusing proxy answers 403. `proxy.log` shows `CONNECT www.pcgamingwiki.com:443`, `CONNECT www.eurogamer.net:443`, `CONNECT www.hardwareunboxed.com:443`, `CONNECT api.anthropic.com:443` in that order. Step `02-optimize-ai-dry-run.txt`: stdout `Gathering game data...`, `Generating AI recommendations...`, stderr `API request failed: error sending request for url (https://api.anthropic.com/v1/messages)`, `exit: 1`, no preview. `benchmarks_elden_ring.json` was written to the cache (copied into the run dir). DRS profile and fingerprint unchanged.

## Gotchas

- `--dry-run` only skips the backup and the writes. With a real key, the AI preview makes network requests to three sites and a billed Claude request, and writes a benchmark cache file. Never drive the AI path with the user's real key; the harness strips it and isolates `XDG_CONFIG_HOME`, because the user's `config.toml` may hold `claude_api_key`.
- The benchmark cache has a one-week TTL. A cache hit skips the eurogamer/hardwareunboxed requests, so the harness empties its scratch cache before `optimize-dry-ai`.
- The real `config.toml` sets defaults (`target_resolution`, `target_refresh_rate`, `gsync_enabled`). The harness isolates it, so defaults come from code (`7680x2160`, 244 Hz, G-Sync on); pass `--fps` explicitly to keep results stable.
- Without `--dry-run`, `optimize -y` writes the driver profile, RTSS and Lossless Scaling. Never drop the flag.
