---
name: formal-verify-backup-restore
description: Check the undo promise of game-optimizer, that `optimize` followed by `backup restore` leaves the NVIDIA driver settings database as it was. Use when a change touches capture_nvidia_backup, driver_settings_to_profile, apply_nvidia_driver_settings, the backup step of optimize, the Restore arm of handle_backup, NvidiaProfileManager set_profile or get_profile_full, driver_profile_writes, read_known_settings, DriverSettings, NvidiaBackup, SettingsBackup, the encoders in src/drivers/settings.rs, or the DRS calls in src/drivers/drs.rs.
---

# Verify that `backup restore` undoes `optimize`

**The property.** After `optimize` writes a game's NVIDIA driver profile and `backup restore` re-applies the backup that `optimize` made, the driver settings database is what it was before `optimize`: the same profiles, the same executables attached, the same value for every setting.

**The harm when it breaks.** The tool prints `✅ Restore complete!` while the game keeps settings the optimizer wrote (V-Sync, anisotropic filtering, power mode, frame cap), and the user believes their own settings are back.

The README's "Safety notes" offer the backup as the way back from a driver write, and `optimize` ends by printing `To restore: game-optimizer backup restore <id>`. No test in the repo reaches this: the unit tests cover single encoders, and `tests/drs_roundtrip.rs` needs a live NVIDIA driver and only checks write then read.

## Does your change touch the verified code?

It does if it changes anything in this table. `check.sh` also prints which of these files changed since the sync commit.

Sync commit: `c88f73ff2273abb8410194e0dbf37dbf8aac6f71`

| Path | Functions and types | How the check uses them |
| --- | --- | --- |
| `src/main.rs` | `capture_nvidia_backup`, `apply_nvidia_driver_settings`, `driver_settings_to_profile` | Runs them unchanged. |
| `src/main.rs` | `optimize` from "Create backup" to the `apply_nvidia_driver_settings` call; `handle_backup`, arm `BackupAction::Restore` | Cannot call them (they need a GPU and stdin). `optimize_then_restore` in the harness repeats their calls in the same order with the same arguments. |
| `src/drivers/nvidia.rs` | `NvidiaProfileManager::new`, `get_profile_full`, `set_profile`, `driver_profile_writes`, `read_known_settings` | Runs them unchanged. |
| `src/drivers/settings.rs` | `nvapi_ids`, the `*_values` modules, `VSyncMode`, `PowerManagementMode`, `AnisotropicLevel`, `TextureFilterQuality` and their `to_nvapi_value`, `from_nvapi_value`, `tear_control_value`, `to_selector_value`, `from_raw`, `from_name` | Runs them unchanged. The harness also calls the encoders to learn which DWORDs the tool can write (`tool_values`). |
| `src/drivers/drs.rs` | `DrsApi::load`, `DrsSession` (`new`, `enumerate_profiles`, `get_applications`, `find_profile`, `create_profile`, `add_application`, `get_setting`, `set_setting_dword_status`, `save`, `Drop`), `string_to_wstring`, `wstring_to_string`, the `NVDRS_*` structs and `NVDRS_*_VER` | Runs them unchanged against the stand-in driver. The stand-in implements every NVAPI function `DrsApi::load` asks for. |
| `src/ai/prompts.rs` | `DriverSettings` | The generator fills every field. A new field stops the harness from compiling until it is added. |
| `src/backup.rs` | `SettingsBackup`, `NvidiaBackup`; `BackupManager::create_backup`, `BackupManager::get_backup` | Builds the real structs. Replaces the backup file with the same `serde_json` round trip the two methods perform. |

Move the sync commit forward only after you have read the changes to these files and confirmed that the table, the harness and `known-findings.txt` describe the code at the new commit. `/maintain-formal-verification-skill` does that pass when a change landed without it.

## Run the check

```sh
source ~/.config/zsh/agent-env.zsh && .omp/skills/formal-verify-backup-restore/check.sh
```

The first run downloads and builds every dependency; with the crates already downloaded it took 20 seconds on this Mac. Later runs take 5 to 10 seconds. It needs `cargo`, `perl`, `curl` and `tar`, and network access on the first run.

The check never builds inside the repo and never talks to a real driver. It copies `src/` and `Cargo.toml` to `~/.local/state/verify-game-optimizer/formal-verify-backup-restore/build/`, adds the harness as a test module of `main.rs`, and swaps in a private copy of the `nvapi-sys` crate (0.1.3, sha256 pinned in `check.sh`) whose `nvapi_QueryInterface` can only reach the stand-in driver. Each run leaves its evidence in `~/.local/state/verify-game-optimizer/formal-verify-backup-restore/evidence/<UTC time>-<pid>/`: `verdict.txt`, `cells.tsv`, `counterexamples.txt`, `env.txt`, `cargo-test.log`.

To check a copy of the repo instead of this checkout, set `GAME_OPTIMIZER_REPO=/path/to/copy`. The state directory follows `XDG_STATE_HOME` when it is set.

| Exit | Verdict line | Meaning |
| --- | --- | --- |
| 0 | `HOLDS` | Every cell held. The property holds within the scope below. |
| 3 | `KNOWN FINDINGS ONLY` | The property is violated exactly in the cells listed in `known-findings.txt`. This is the state at the sync commit. Your change broke nothing that held. |
| 1 | `NEW VIOLATION` | A cell that held at the sync commit is violated now. The counterexample is printed. |
| 4 | `FINDING NO LONGER REPRODUCES` | A recorded finding is gone. If you fixed it, delete its lines from `known-findings.txt`. |
| 2 | `HARNESS ERROR` | The cells did not run. Nothing is known about the property. |

## Read the result

The property is checked as 36 cells. A cell fixes where the game's driver profile starts and what is compared before and after. Each cell runs 512 generated cases from a fixed seed, so two runs on the same code give the same result.

| Cell | The game's profile before `optimize` | Holds when, after restore |
| --- | --- | --- |
| `setting/<ID>/tool-value` | Exists under the game's name. `<ID>` holds a DWORD the tool itself can write. | `<ID>` reads the same. |
| `setting/<ID>/other-value` | Exists under the game's name. `<ID>` holds any other DWORD, as NVIDIA Control Panel or another tool may have set. | `<ID>` reads the same. |
| `setting/<ID>/not-set` | Exists under the game's name. It has no value for `<ID>`. | It still has no value for `<ID>`. |
| `setting/bystanders/untouched` | Exists under the game's name. | Four settings `optimize` never writes read the same. |
| `apps/named/attached-executables-unchanged` | Exists under the game's name. | The same executables are attached. |
| `profile/by-exe/no-profile-left-behind` | Exists under another name with `<game>.exe` attached. | The driver has the same profiles. |
| `profile/absent/no-profile-left-behind` | Does not exist. | The driver has the same profiles. |
| `profile/others/untouched` | Any of the three. | The base profile and another game's profile are identical. |

`<ID>` is one of the 11 settings `optimize` can write: `FRL_FPS`, `PRERENDERLIMIT`, `VSYNCMODE`, `VSYNC_TEAR_CONTROL`, `PREFERRED_PSTATE`, `SHADER_DISK_CACHE`, `OGL_THREAD_CONTROL`, `ANISO_MODE_SELECTOR`, `ANISO_MODE_LEVEL`, `QUALITY_ENHANCEMENTS`, `CUDA_FORCE_P2_STATE`. `FRL_FPS` and `PRERENDERLIMIT` have no `other-value` cell, because the tool passes any number through.

A counterexample is the smallest failing case found, told as the driver calls the product code made:

```text
== setting/VSYNCMODE/other-value ==
smallest counterexample found:
before    profile "Elden Ring": VSYNCMODE = 0x00000000
recommend {"vsync":"off"}   (the DriverSettings optimize applies)
backup    {"existed":true,"profile_name":"Elden Ring","settings":{}}   (the NvidiaBackup optimize stores)
optimize  SetSetting on profile "Elden Ring": VSYNCMODE = 0x08416747
restore   makes no such driver call
after     profile "Elden Ring": VSYNCMODE = 0x08416747, expected 0x00000000
```

Read it top to bottom: the profile state before, the recommendation `optimize` applied, what `capture_nvidia_backup` stored, the driver calls `optimize` and `restore` made that concern this cell, and the state after.

## A real bug or a modeling error?

Work through these in order.

1. **Exit 2 with compile errors.** Errors under `src/formal_undo.rs` or `vendor/` mean the harness no longer fits the code: a `DriverSettings` field was added, a signature changed, or `DrsApi::load` asks for a new NVAPI function. Update the harness as described below. Errors anywhere else mean the product itself does not compile.
2. **Exit 2 with `HARNESS ERROR` in a panic.** The product code did not reach the stand-in driver. The usual cause is a new NVAPI function in `DrsApi::load` that the stand-in's `query_interface` table does not list, which makes `DrsSession::new` return `None`.
3. **Exit 1.** Find each line of the counterexample in the code. Every `SetSetting`, `CreateProfile` and `CreateApplication` line is a call the product made through `src/drivers/drs.rs`. It is a real bug when a user can have the `before` state and receive that recommendation. It is a modeling error only when the story depends on one of these:
   - the stand-in driver behaving unlike NVIDIA's (the assumptions are listed under Scope);
   - `optimize_then_restore` no longer matching the calls in `optimize` and `handle_backup`;
   - `tool_values` or the word lists in `recommendation()` no longer matching what `driver_profile_writes` and `driver_settings_to_profile` accept.
4. **Exit 1 on a cell you did not expect.** The cells share one cause more often than not. Fix the first counterexample and run again.

Do not make a violation go away by editing `known-findings.txt`, narrowing a generator, or relaxing a comparison. A new violation that you decide to keep is a finding: report it to the user in the counterexample's words, then record its cell.

## Update the verification when the change is intended

All of the verification is in `harness/formal_undo.rs`.

- **`optimize` writes a new setting, or `DriverSettings` gains a field.** Add the field to `recommendation()`, the setting ID to `OPTIMIZE_IDS` and `id_name`, and its encoder to `tool_values`. New cells appear on the next run.
- **`optimize` or the Restore arm calls different functions, or passes different arguments.** Copy the new call order into `optimize_then_restore`.
- **`DrsApi::load` asks for another NVAPI function.** Add a `drs_*` function with the same C signature and list it in `query_interface`.
- **A finding is fixed.** `check.sh` exits 4 and names the cells. Delete their lines from `known-findings.txt`.
- **The fix deletes profiles or settings on restore.** The stand-in already implements `NvAPI_DRS_DeleteProfile`, `NvAPI_DRS_DeleteApplication` and `NvAPI_DRS_DeleteProfileSetting`. The cells `setting/bystanders/untouched` and `profile/others/untouched` exist to catch a restore that deletes too much.

After any edit to the harness, show that the check can still fail:

```sh
source ~/.config/zsh/agent-env.zsh && .omp/skills/formal-verify-backup-restore/prove-can-fail.sh
```

It breaks the product code in a throwaway copy, one change at a time, and expects `check.sh` to report the guarded cell as a new violation. It takes about a minute and must end with `RESULT: every holding cell failed on its broken variant`. `STALE` means a substitution no longer matches the code: rewrite it so it breaks the current code again. `MISSED` means the harness has a hole: fix the harness, not the mutation. When a fix makes a new cell hold, add a mutation for it.

Then update the coverage table and move the sync commit.

## Scope

**Verified.** For every generated case, the real functions in the coverage table are run in the order `optimize` and `backup restore` run them, and the stand-in driver's database is compared before and after.

**Bounds.**

- 512 generated cases per cell from a fixed seed. This is testing with generated inputs, not a proof over all inputs.
- One `optimize` followed by one restore of the backup it made. Not covered: two `optimize` runs before a restore, restoring twice, `--no-backup`, and how `backup restore latest` picks a backup.
- One game name, `Elden Ring`, with `response.game` equal to the `game` argument, as quick mode sets it. An AI response that names the game differently is not covered.
- Profile settings are drawn from 15 setting IDs: the 11 above and four bystanders (`MAXWELL_B_SAMPLE_INTERLEAVE`, `LODBIASADJUST`, `AA_MODE_SELECTOR`, `OGL_IMPLICIT_GPU_AFFINITY`). All are DWORD settings.
- Recommendations use every string `driver_settings_to_profile` and `capture_nvidia_backup` know, the string `unrecognised`, and free numbers.

**Assumptions about the NVIDIA driver** (the `drs_*` functions in the harness):

- a profile holds one DWORD per setting ID; `GetSetting` returns what `SetSetting` stored, or `NVAPI_SETTING_NOT_FOUND` when the profile has no value;
- `SetSetting` accepts every setting ID. The README says driver 595+ rejects `CUDA_FORCE_P2_STATE`; on such a driver that setting is never written and has nothing to undo;
- session changes reach the database only on `SaveSettings`;
- `FindProfileByName` matches the exact name;
- an executable belongs to at most one profile.

**Not covered.**

- RTSS and Lossless Scaling. The Restore arm only prints a line for them, so there is no restore to verify.
- `backup import`, the backup directory and backup IDs in `BackupManager`.
- GPU detection, the Claude request, and parsing of the AI's JSON.
- Whether the `NVDRS_*` struct layouts match NVIDIA's header. The stand-in reads the same Rust structs as the code, so a wrong field offset passes here.
- Values the real driver inherits from the base profile or a predefined profile.
- Running this check on Windows. It has only been run on macOS arm64. It needs bash, perl, curl and tar there.

## Why this tool

The question is whether the code maps every prior driver state back to itself, so the check has to run the code, not a hand-written model of it. Kani is the verifier that would run on Rust code, but it is not installed here, and this path goes through `serde_json`, `String`, `HashMap` and C function pointers, which a bounded model checker handles poorly. The check therefore tests the real code with generated inputs, using proptest 1.12.0, pinned. There is no TLA+ model in this skill, so `/statechart` does not apply to its results.

The product has no seam between its logic and the driver, so the check puts one at the only place that needs no source change: `nvapi_QueryInterface`. Everything above it is the product's own code.

## Findings in the current code

At the sync commit the property is violated in 27 of 36 cells. They are listed in `known-findings.txt` with these causes.

- **F1. Restore cannot remove what `optimize` added** (12 cells). A setting the profile did not have keeps the optimizer's value, and a profile `optimize` created stays. When the game had no profile, the backup stores `"existed":false` with empty settings, `optimize` creates profile `Elden Ring` and writes to it, and restore writes no setting. Restore then attaches `Elden Ring.exe` to that profile.
- **F2. The backup leaves out settings that `optimize` writes** (8 cells). `capture_nvidia_backup` never records anisotropic filtering (`ANISO_MODE_SELECTOR`, `ANISO_MODE_LEVEL`), texture filtering quality (`QUALITY_ENHANCEMENTS`) or `VSYNC_TEAR_CONTROL`. Quick mode always recommends 16x anisotropic filtering and `quality`. Restore also writes `VSYNC_TEAR_CONTROL = 0x96861077` whenever the backup holds V-Sync on or off, whatever the value was before.
- **F3. The backup stores a name, and the name loses the value** (5 cells). `PREFERRED_PSTATE = 5` (`OPTIMAL_POWER`) is stored as `"optimal"` and restored as 2 (`DRIVER_CONTROLLED`). `SHADER_DISK_CACHE` other than 0 or 1 is restored as 0, and `CUDA_FORCE_P2_STATE` other than 0 or 1 as 1. For these three, restore changes the setting even when `optimize` left it alone. A `VSYNCMODE` other than passive, force off or force on is not stored at all, and `OGL_THREAD_CONTROL = 0` is stored as `"auto"`, which restore does not write: both keep whatever `optimize` wrote.
- **F4. Restore writes to a different profile than `optimize`** (1 cell). `capture_nvidia_backup` finds an existing profile by its executable, but `set_profile` looks up the game's name, finds nothing and creates a new profile. Restore then writes to the old profile and leaves the new one.
- **F5. Executables get attached and stay attached** (1 cell). `optimize` attaches the game name without `.exe`, and restore attaches `<game>.exe`.

## Files

- `check.sh`: the one command.
- `harness/formal_undo.rs`: the stand-in driver, the generators, the cells.
- `harness/nvapi_query_hook.rs`: the `nvapi_QueryInterface` that `check.sh` appends to its private copy of `nvapi-sys`.
- `known-findings.txt`: the cells violated at the sync commit.
- `prove-can-fail.sh`: breaks the code nine ways and expects the check to notice each.
