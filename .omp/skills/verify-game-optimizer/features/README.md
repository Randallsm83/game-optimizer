# game-optimizer verification map

This directory is the maintained source for verifying the user-facing behavior of the `game_optimizer` CLI on the Windows box. Read the index before driving the app, then use the matching feature file as the recipe.

## Baseline preconditions

- The app runs only on Windows x86_64 with an NVIDIA GPU. From macOS, drive it on `hal9k-win` through `scripts/remote.sh`; on Windows, run `scripts/verify.ps1` directly.
- `remote.sh launch` built `D:\game-optimizer\target\release\game_optimizer.exe` and `remote.sh doctor` prints `DOCTOR: healthy`.
- The default driver profile under test is the NVIDIA-predefined `Elden Ring` profile (`eldenring.exe`). Override with `GO_PROFILE`.
- Every journey isolates the app from the user's config, cache and API key (`XDG_CONFIG_HOME`, `XDG_CACHE_HOME`, `XDG_DATA_HOME` point to `%TEMP%\verify-game-optimizer\scratch`; `ANTHROPIC_API_KEY` and `CAVE_GATEWAY_URL` are removed) and routes all HTTP through a refusing proxy on `127.0.0.1:41611` that logs each request line and answers 403.

## Driving conventions

- Read-only and dry-run paths only. Never run `set-profile`, `delete-profile`, `reset-profile`, `remove-application`, `rtss set`, `ls set`, `backup restore` or `backup import` without `--dry-run`, `optimize` without `--dry-run`, or `config set`/`config init`. They write the NVIDIA driver store, RTSS or Lossless Scaling for every game on the machine.
- Run one journey with `remote.sh drive <journey>`; `remote.sh drive all` runs the six in order.
- Use `--json` output for assertions; the text output carries emoji and box-drawing characters.

## Proof and skip reporting

- Each journey writes `%TEMP%\verify-game-optimizer\runs\<timestamp>-<journey>\` on Windows and `remote.sh` copies it to `${XDG_STATE_HOME:-~/.local/state}/verify-game-optimizer/runs/`.
- A run holds one `NN-<step>.txt` per command (command line, exit code, stdout, stderr), `proxy.log`, `fingerprint-before.json`, `fingerprint-after.json`, `build.json` (commit and exe hash) and `verdict.json`.
- The fingerprint covers `C:\ProgramData\NVIDIA Corporation\Drs\nvdrsdb0.bin`, `nvdrsdb1.bin`, `nvdrssel.bin` (size, mtime, SHA-256), the user's real `config.toml`, the real cache dir, `%LOCALAPPDATA%\game-optimizer\backups`, Lossless Scaling `Settings.xml` and any RTSS `*.cfg`. A dry-run that changes any of them fails.
- Report an unreachable path with the attempted command and the unmet precondition. Do not report a skipped entry point as verified through a different path.

## Feature entry contract

Each feature file starts with an H1 title and one paragraph describing the user-visible behavior, then exactly four H2 sections: `Sub-features`, `How to get to it (user POV)`, `Driving it with verify.ps1`, `Gotchas`.

## Features

- [GPU detection](./gpu-detection.md) (`gpu`) covers `detect-gpu` and `list-gpus` through NVAPI.
- [Driver profile inspection](./driver-profiles.md) (`profiles`) covers `list-profiles` and `get-profile` reads of the NVIDIA DRS store.
- [Optimize preview](./optimize-dry-run.md) (`optimize-dry`, `optimize-dry-ai`) covers `optimize --dry-run` in heuristic and AI mode, and what the dry-run really skips.
- [Backups and profile portability](./backups.md) (`backup`) covers `backup list`, `backup export` and `backup import --dry-run`.
- [RTSS and Lossless Scaling status](./rtss-lossless.md) (`tools`) covers `rtss status`, `rtss list`, `ls status`, `ls list` and `ls calc`; it currently fails on two known product defects listed in that file.
