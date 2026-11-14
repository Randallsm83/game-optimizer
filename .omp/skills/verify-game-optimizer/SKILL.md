---
name: verify-game-optimizer
description: Drive the game-optimizer Windows CLI (game_optimizer.exe — NVIDIA DRS profiles via NVAPI, RTSS, Lossless Scaling, AI/heuristic optimize) on hal9k-win the way a user does, through read-only and dry-run journeys only, and capture proof that the driver store, RTSS, Lossless Scaling and backups were not touched. Use when you need to prove CLI behavior of game-optimizer, check what `optimize --dry-run` really skips, or confirm a change did not start writing to the GPU driver.
---

# verify-game-optimizer

The app is a Rust CLI for Windows x86_64 with an NVIDIA GPU. It cannot run on macOS. The real target is `hal9k-win` (RTX 5080), checkout `D:\game-optimizer` (also reachable as `C:\Users\ranmil\projects\game-optimizer`, a junction to the same volume). Proven against Windows commit `c88f73ff2273abb8410194e0dbf37dbf8aac6f71` (`feat(ai): route Claude calls through optional Caveman gateway`), NVIDIA driver 621.14, on 2026-11-13.

Safety rule: the CLI writes the NVIDIA driver profile store for every game on the machine. This skill only runs read-only commands and `--dry-run` paths. Never run `set-profile`, `delete-profile`, `reset-profile`, `remove-application`, `rtss set`, `ls set`, `config set`, `config init`, `backup restore` or `backup import` without `--dry-run`, or `optimize` without `--dry-run`.

Two helpers, both in `scripts/`:

- `scripts/remote.sh` runs on macOS/Linux. It copies `verify.ps1` to `%TEMP%\verify-game-optimizer\` on the Windows host over ssh, runs it, and pulls evidence back. Env: `GO_WIN_HOST` (default `hal9k-win`), `GO_REPO` (default `D:\game-optimizer`), `GO_PROFILE` (default `Elden Ring`).
- `scripts/verify.ps1` runs on Windows (pwsh 7). Use it directly when you are already on the Windows box: `pwsh -NoProfile -File .omp\skills\verify-game-optimizer\scripts\verify.ps1 -Action <launch|doctor|drive|cleanup> [-Journey <name>|all] [-Repo D:\game-optimizer] [-GameProfile "Elden Ring"]`.

Everything below is shown with `remote.sh`, run from the repo root on the Mac.

## Launch

```bash
.omp/skills/verify-game-optimizer/scripts/remote.sh launch
```

Builds `D:\game-optimizer\target\release\game_optimizer.exe` with `cargo build --release --locked`, writes `%TEMP%\verify-game-optimizer\build.json` (commit, dirty files, exe SHA-256), creates the scratch dirs, and records whether `%LOCALAPPDATA%\game-optimizer` existed before this run (`prestate.json`, kept from the first launch until cleanup). Ready when it prints `READY exe=... commit=<sha>`.

There is no server: each drive step starts the exe as a short-lived child process. NVAPI and the DRS store work from the plain ssh session (verified), so no desktop session, scheduled task or desktop lease is needed.

Build trap: over ssh, the rustup `cargo.exe`/`rustc.exe` proxies in `scoop\apps\rustup\current\.cargo\bin` are symlinks that fail with `No application is associated` or `os error 448 (untrusted mount point)`. The helper calls `rustup run stable cargo` and sets `RUSTC` to `rustup which --toolchain stable rustc`. Do the same for any manual cargo command over ssh.

## Doctor

```bash
.omp/skills/verify-game-optimizer/scripts/remote.sh doctor
```

Read-only. Checks the exe exists, `build.json` matches the repo `HEAD` and the exe hash, `--version` runs, `--json detect-gpu` reaches NVAPI and names an NVIDIA GPU, the DRS store `C:\ProgramData\NVIDIA Corporation\Drs\nvdrsdb0.bin` exists, port 41611 is free, and launch created the scratch dirs. Healthy prints `DOCTOR: healthy` and exits 0; otherwise `FAIL` lines and exit 1. A `build.json matches repo HEAD` failure means the checkout moved: run launch again.

## Drive

```bash
.omp/skills/verify-game-optimizer/scripts/remote.sh drive <journey>   # gpu | profiles | optimize-dry | optimize-dry-ai | backup | tools | all
```

Every journey:

1. Fingerprints every place a write could land (DRS `nvdrsdb0.bin`/`nvdrsdb1.bin`/`nvdrssel.bin` size+mtime+SHA-256, the real `~\.config\game-optimizer\config.toml`, the real cache dir, `%LOCALAPPDATA%\game-optimizer\backups`, Lossless Scaling `Settings.xml`, any RTSS `*.cfg`).
2. Starts a refusing HTTP proxy on `127.0.0.1:41611` (a pwsh job) that logs each request line and answers 403, so no request leaves the box.
3. Runs each command with `XDG_CONFIG_HOME`/`XDG_CACHE_HOME`/`XDG_DATA_HOME` pointed at `%TEMP%\verify-game-optimizer\scratch`, `ANTHROPIC_API_KEY` and `CAVE_GATEWAY_URL` removed, and `HTTP(S)_PROXY`/`ALL_PROXY` set to the proxy. The user's config, cache and API key are never read.
4. Fingerprints again and fails the journey on any difference, and (except `optimize-dry-ai`) on any proxy request.

What each journey runs and asserts is in `features/` (start at `features/README.md`). It prints `PASS`/`FAIL` per check and `journey <name> -> PASS|FAIL`, and exits non-zero when any journey fails.

Observed truth about dry-run (2026-11-13, commit c88f73f):

- `optimize --quick --dry-run` makes no network request and changes nothing in the fingerprint; the DRS profile reads back identical.
- `optimize --dry-run` without `--quick`, when an Anthropic key is configured, is NOT offline: before any preview it CONNECTs to `www.pcgamingwiki.com`, `www.eurogamer.net`, `www.hardwareunboxed.com` and `api.anthropic.com` (with a real key that is a billed LLM request), and writes `benchmarks_<game>.json` into the cache dir. With no key configured it prints `Claude API key not configured. Using quick mode.` on stderr and takes the heuristic path. The `optimize-dry-ai` journey forces the AI branch with a dummy key behind the refusing proxy to prove this without reaching Anthropic.
- `backup import --dry-run` changes nothing, but any `backup` subcommand creates an empty `%LOCALAPPDATA%\game-optimizer\backups` on first use. `backup restore --dry-run` is not driven: the box has no backups and creating one requires a real `optimize` write.

## Evidence

Each journey writes `%TEMP%\verify-game-optimizer\runs\<yyyyMMdd-HHmmss>-<journey>\` on Windows; `remote.sh drive` and `remote.sh cleanup` copy the whole `runs` tree to `${XDG_STATE_HOME:-$HOME/.local/state}/verify-game-optimizer/runs/` on the Mac.

A run dir contains:

- `NN-<step>.txt`: the exact command line, which extra env the harness set (values hidden), exit code, stdout, stderr.
- `proxy.log`: one timestamped request line per attempted connection (empty file = no network).
- `fingerprint-before.json`, `fingerprint-after.json`: the side-effect check.
- `build.json`: the commit and exe hash that produced the run.
- `verdict.json`: journey, profile, `pass`, and each check with its evidence path.
- Journey extras: `export.json` (backup), `scratch-cache.txt` plus copied cache files (optimize-dry-ai).

Proof standard: the command is the user's real CLI invocation; the after-state is a second read-only view (fingerprint, `get-profile` before/after compared with JSON keys sorted, `backup list` before/after); side effects are observed (files hashed, network seen at the proxy), not inferred from the `--dry-run` flag. No mocks: the only stand-ins are the refusing proxy and the dummy API key, both at the network boundary.

## Cleanup

```bash
.omp/skills/verify-game-optimizer/scripts/remote.sh cleanup
```

Stops a leftover proxy only by the PID the harness recorded in `scratch\proxy.pid` (never by name), removes `%LOCALAPPDATA%\game-optimizer` only if `prestate.json` says it did not exist before and it still holds no files (it prints `KEPT ...` otherwise), deletes `scratch\`, `build.json` and `prestate.json`, and keeps `runs\`. `remote.sh` then pulls `runs\` to the Mac state dir and deletes the staged `verify.ps1` copy, leaving only `%TEMP%\verify-game-optimizer\runs\` on Windows. The release exe in `D:\game-optimizer\target\release\` stays: `target\` is the project's normal git-ignored build output. Run cleanup after every failed iteration too.

## Helpers

- `scripts/remote.sh launch|doctor|drive [journey|all]|cleanup` (macOS/Linux, executable). Requires key-based `ssh hal9k-win` with cmd as the default remote shell and `%TEMP%` under `%USERPROFILE%\AppData\Local\Temp` (it checks and exits 2 otherwise).
- `scripts/verify.ps1 -Action launch|doctor|drive|cleanup [-Journey gpu|profiles|optimize-dry|optimize-dry-ai|backup|tools|all] [-Repo <path>] [-GameProfile <name>] [-ProxyPort 41600-41699]` (Windows pwsh 7). Same behavior, run on the box itself.
- Isolation: one harness instance per Windows user at a time. Runs share `%TEMP%\verify-game-optimizer` and port 41611; doctor fails if the port is taken. The DRS store is global to the machine, so a concurrent writer (NVIDIA App, another tool) can change the fingerprint: if `no driver/RTSS/LS/backup/config change` fails, check `fingerprint-*.json` mtimes and rerun before calling it a product regression.

For keeping the map honest as the app changes, use `/maintain-verification-skill`.
