# game-optimizer AGENTS.md

AI-assisted Windows CLI that recommends and **applies** optimal game settings via NVIDIA DRS (NVAPI), RTSS, and Lossless Scaling. Backups are mandatory before any DRS write.

## Stack

Rust 2021 / `x86_64-pc-windows-msvc`. NVAPI loaded at runtime via `nvapi-sys` — no admin required. Async via `tokio`. CLI via `clap` derive. AI uses Anthropic Claude (`reqwest` + JSON-schema-validated responses).

## Commands

```powershell
cargo build --release
cargo test --lib          # 18+ unit tests; value encoders, setting-ID coverage, header sanity
cargo clippy --no-deps    # zero errors expected
.\target\release\game_optimizer.exe optimize "Elden Ring" --quick --fps 144 -y
.\target\release\game_optimizer.exe backup list
.\target\release\game_optimizer.exe backup restore <id> -y
```

Global flags: `--json`, `-v/--verbose`, `--debug`. **No** workspace lint/format wrapper — invoke cargo directly.

## Code map

```
src/
├── main.rs                 CLI subcommands (clap)
├── lib.rs                  public re-exports
├── config.rs               XDG config (~/.config/game-optimizer/)
├── backup.rs               SettingsBackup, BackupManager, GameProfile import/export
├── hardware/               GPU detection (NVAPI), system info
├── drivers/
│   ├── drs.rs              NVAPI DRS FFI — size-asserted struct layouts
│   ├── settings.rs         setting-ID map + value encoders + DriverProfile
│   └── nvidia.rs           NvidiaProfileManager: find/create/write/read/delete/reset
├── data/                   Steam/Epic/GOG/EA/Xbox detection, PCGamingWiki, benchmarks, cache
├── ai/                     Claude client + prompt templates + DriverSettings JSON schema
├── tools/                  RTSS integration, Lossless Scaling (quick-xml)
└── commands/               handlers for `detect-gpu`, `list-gpus`, etc.
```

## Hard invariants

- **Struct layouts pinned** — `src/drivers/drs.rs` has compile-time `assert!(size_of::<...>() == ...)` for `NVDRS_BINARY_SETTING` (4100), `NVDRS_SETTING_VALUE` (4100), `NVDRS_APPLICATION` V4 (20492), `NVDRS_SETTING` V1 (12320). If NVIDIA bumps a struct version, `cargo check` fails loudly instead of the driver returning `NVAPI_INCOMPATIBLE_STRUCT_VERSION (-9)`.
- **Predefined profiles never deleted** — `delete-profile` refuses NVIDIA-shipped profiles.
- **AI output is schema-validated** — unknown enum strings dropped, never written.
- **Backups before every write** — `optimize` always creates a `SettingsBackup` first unless `--no-backup`. `backup restore` uses the same write path.
- **Setting IDs from public NVAPI header** — only `CUDA_FORCE_P2_STATE` is community-sourced (and documented as such).

## Notes

- Driver 595+ returns `NVAPI_SETTING_NOT_FOUND (-137)` for `CUDA_FORCE_P2_STATE` — this is expected on current drivers, not a regression.
- Writes do **not** require admin on standard configurations; they require a successful `CreateSession` + `LoadSettings`.
- `set-profile <GAME>` treats its argument as both the profile name and an executable: it finds or creates that profile and attaches `<GAME>.exe` (`src/main.rs:864`). Do not point it at "Base Profile" or at an existing profile whose name is not its exe name. There is no CLI command for the global profile; write it through the library instead (`NvidiaProfileManager::set_setting`, `src/drivers/nvidia.rs:359`).
- `list-profiles --json` always emits empty `settings` (`src/drivers/nvidia.rs:133`). It says nothing about a profile's values, so never use it as a backup or as a read-back. Read real values with `get-profile <name>`.
- `get-profile` shows effective values, inherited ones included. To tell whether a profile stores its own value, check `setting_location == 0` on the result of `DrsSession::get_setting` (`src/drivers/drs.rs:499`). Deleting that setting (`DrsSession::delete_profile_setting`) removes a user override, but where NVIDIA ships a predefined value for that profile the delete restores the predefined value instead of the global one. Re-read the value and location after every delete rather than assuming the profile now inherits.
- The installed-games filter of `list-profiles` matches names fuzzily and keeps every user-created profile (`src/main.rs (629-680)`), so its result includes non-games and games that are not installed. Vet the list before a bulk write.
- NVIDIA App caches driver settings and does not re-read them on a tab switch. After a DRS write made outside the app, restart the app before trusting what its Graphics page shows.
- For broader workspace conventions, see [D:\AGENTS.md](file:///D:/AGENTS.md). For the TUI counterpart, see [nvopt/](file:///D:/nvopt/AGENTS.md).
