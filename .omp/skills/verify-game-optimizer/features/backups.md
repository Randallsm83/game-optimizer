# Backups and profile portability

A user lists the settings backups the tool made before past writes, exports a shareable game profile file built from heuristic settings for the current GPU, and previews importing such a file. Restore and real import re-apply driver settings and are out of bounds here.

## Sub-features

- `backup-list` lists backups (all, or `--game <name>`).
- `backup-export` writes a GameProfile JSON/TOML file (`--output <path>`, `--format json|toml`).
- `backup-import-dry` reads a GameProfile file and previews what it would apply (`--dry-run`).
- `backup-show` and `backup-restore --dry-run` need an existing backup; none exists on hal9k-win, so they are not driven.

## How to get to it (user POV)

- `game_optimizer.exe backup list`
- `game_optimizer.exe backup export "Elden Ring" --output elden.json`
- `game_optimizer.exe backup import elden.json --dry-run`

## Driving it with verify.ps1

Preconditions:

- Doctor is healthy.

- **List before.** Run `remote.sh drive backup`. Step `01-backup-list-before.txt`: `--json backup list`, `exit: 0` (`[]` when there are no backups).
- **Export.** Step `02-backup-export.txt`: `backup export "Elden Ring" --output <run>\export.json`, `exit: 0`, `Exported profile:`; `export.json` in the run dir is valid JSON with `game_name`, `target_hardware` (`NVIDIA GeForce RTX 5080`), `nvidia_settings`, `rtss_fps_limit`.
- **Import preview.** Step `03-backup-import-dry-run.txt`: `backup import <run>\export.json --dry-run`, `exit: 0`, `Importing profile: Elden Ring`, `Original HW`, `Target FPS: 244`, `NVIDIA: Yes`, `RTSS: 241 FPS`, `Dry-run mode - no changes applied.`
- **List after.** Step `04-backup-list-after.txt` equals step 01. Fingerprint unchanged except `backups` going from `absent` to an empty directory on a first-ever run; `proxy.log` empty. `verdict.json` `pass: true`.

## Gotchas

- Every `backup` subcommand creates `%LOCALAPPDATA%\game-optimizer\backups` before doing anything. Cleanup removes `%LOCALAPPDATA%\game-optimizer` only if launch recorded it absent and it still holds no files.
- Backups live in `%LOCALAPPDATA%\game-optimizer\backups`, not under `XDG_DATA_HOME`, so the harness cannot isolate them; it fingerprints them instead.
- `backup export` without `--output` writes `<Game>_<fps>.json` into the current directory. The harness always passes `--output` inside the run dir.
- Export uses the config's `target_refresh_rate` (244 by default; the harness isolates the user config), so `Target FPS` is 244 and the RTSS cap 241.
- Do not run `backup import` without `--dry-run`, `backup restore` without `--dry-run`, or `backup delete`.
