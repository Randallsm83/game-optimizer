# Driver profile inspection

A user inspects what the NVIDIA driver (DRS store) holds for a game: which profiles exist, which executables they cover, and which settings are set with their raw DWORD and readable value. Reading opens a DRS session and loads settings but never saves.

## Sub-features

- `profiles-installed` lists profiles for games detected as installed (Steam, Epic, GOG, EA, Xbox) — the default.
- `profiles-all-filter` lists every profile, NVIDIA-predefined included, filtered by name (`--all --filter`).
- `profile-get` prints one profile's type, applications and every mapped setting (`get-profile <name|exe>`).

## How to get to it (user POV)

- `game_optimizer.exe list-profiles`
- `game_optimizer.exe list-profiles --all --filter "Elden Ring"`
- `game_optimizer.exe get-profile "Elden Ring"` or `get-profile eldenring.exe`
- Any of them with `--json`.

## Driving it with verify.ps1

Preconditions:

- Doctor is healthy.
- The DRS store contains the target profile (`Elden Ring` is NVIDIA-predefined and ships with the driver; override with `GO_PROFILE`).

- **Installed list.** Run `remote.sh drive profiles`. Step `01-list-profiles.txt`: `--json list-profiles`, `exit: 0`, a JSON array of `{name, applications, settings, is_predefined}`.
- **All, filtered.** Step `02-list-profiles-all-filter.txt`: `--json list-profiles --all --filter "Elden Ring"`, `exit: 0`, output contains `Elden Ring`.
- **Get.** Step `03-get-profile.txt`: `--json get-profile "Elden Ring"`, `exit: 0`, JSON with the profile name, `eldenring.exe`, and settings such as `Low Latency Mode`, `Power Management Mode`, `Vertical Sync` each with `id`, `value`, `display_value`.
- **No side effects.** `verdict.json` `pass: true`; DRS `nvdrsdb0.bin`/`nvdrsdb1.bin` hashes and mtimes unchanged; `proxy.log` empty.

## Gotchas

- `get-profile --json` prints settings from a hash map, so key order differs between two identical reads. Compare with keys sorted (the harness does); a plain text diff reports a false change.
- The installed-only list depends on launcher detection on that box; an empty array is valid when no installed game has a profile, so the journey asserts only exit code and JSON shape there.
- The settings shown are whatever the driver holds right now; another tool (NVIDIA App) may have changed them. Never assert exact values across days.
