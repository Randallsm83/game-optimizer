# RTSS and Lossless Scaling status

A user checks whether RivaTuner Statistics Server and Lossless Scaling are installed and configured, lists their per-game profiles, and asks the calculator how to reach a target FPS with LSFG frame generation. All of these read files or compute; the `set` subcommands are out of bounds.

## Sub-features

- `rtss-status` installed/running state and install path.
- `rtss-list` profiles from the RTSS `Profiles\*.cfg` files.
- `ls-status` Lossless Scaling install path and `Settings.xml` presence.
- `ls-list` profiles from `%LOCALAPPDATA%\Lossless Scaling\Settings.xml`.
- `ls-calc` LSFG mode/multiplier/cap recommendation for `--target` and `--native` FPS.
- `rtss-get` looks one profile up by name; it reads the same list as `rtss-list` and is not driven separately.

## How to get to it (user POV)

- `game_optimizer.exe rtss status`
- `game_optimizer.exe rtss list`
- `game_optimizer.exe ls status`
- `game_optimizer.exe ls list`
- `game_optimizer.exe ls calc --target 240 --native 80`

## Driving it with verify.ps1

Preconditions:

- Doctor is healthy. RTSS is installed through scoop (`C:\Users\ranmil\scoop\apps\rtss\current`, 8 `Profiles\*.cfg` files on 2026-11-13, registered in `HKLM\SOFTWARE\WOW6432Node\Unwinder\RTSS`). Lossless Scaling is installed via Steam (`A:\SteamGames\steamapps\common\Lossless Scaling`) with a `Settings.xml`.

- **RTSS status.** Run `remote.sh drive tools`. Step `01-rtss-status.txt`: `--json rtss status`, `exit: 0`, `{"installed": true, "running": false}` while RTSS is not running.
- **RTSS list.** Step `02-rtss-list.txt`: `--json rtss list`, `exit: 0`, and a non-empty array when the Profiles dir has `.cfg` files. Currently FAILS (prints `[]`): see Gotchas.
- **LS status.** Step `03-ls-status.txt`: `--json ls status`, `exit: 0`, and stdout must be valid JSON. Currently FAILS: see Gotchas.
- **LS list.** Step `04-ls-list.txt`: `--json ls list`, `exit: 0`, a JSON array of profiles starting with `"Title": "Default"`.
- **LS calc.** Step `05-ls-calc.txt`: `exit: 0`, `LSFG Calculation`, `Mode: FIXED`, `Multiplier: 3x`, `Cap at: 80 FPS`, `Output: ~240 FPS`.
- **No side effects.** `ls:Settings.xml` and `rtss:<dir>` hashes unchanged in the fingerprint; `proxy.log` empty.

## Gotchas

- Known product defect (commit c88f73f): the RTSS registry value `InstallPath` names `RTSS.exe` itself, and the app uses it as the install directory, so it looks for profiles in `...\RTSS.exe\Profiles`. `rtss status` prints `Path: C:\Users\ranmil\scoop\apps\rtss\current\RTSS.exe`, `rtss list` returns `[]`, `rtss get` finds nothing, and `rtss set` (never run it) would target a path under the exe. The journey reports `FAIL rtss list returns the profiles in the RTSS Profiles dir` with `listed=0 cfg-files=8`. Do not weaken the check.
- Known product defect (commit c88f73f): `ls status --json` builds JSON by string formatting and does not escape backslashes, so on Windows it prints `"settings_path": "C:\Users\..."`, which no JSON parser accepts. The journey reports `FAIL ls status exit 0 with JSON`. Do not weaken the check.
- `rtss status --json` is also hand-formatted; it parses today only because it contains no paths.
- `ls set` and `rtss set` write `Settings.xml` / RTSS profile `.cfg` files immediately, with no dry-run flag. Never run them here.
