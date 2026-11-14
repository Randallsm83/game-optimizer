# GPU detection

A user asks the tool what NVIDIA GPU and driver it sees. The CLI reads NVAPI and prints name, architecture, VRAM, driver and BIOS versions, clocks and temperature. Nothing is written.

## Sub-features

- `gpu-detect` prints the primary GPU (`detect-gpu`).
- `gpu-list` prints every NVIDIA GPU as a table or JSON array (`list-gpus`).
- `gpu-json` emits machine-readable output with the global `--json` flag.

## How to get to it (user POV)

- `game_optimizer.exe detect-gpu` in a terminal on the Windows box.
- `game_optimizer.exe list-gpus`.
- Either with `--json` before the subcommand.

## Driving it with verify.ps1

Preconditions:

- `remote.sh launch` printed `READY` and `remote.sh doctor` printed `DOCTOR: healthy`.

- **Detect.** Run `remote.sh drive gpu`. Step `01-detect-gpu.txt` shows `game_optimizer.exe --json detect-gpu`, `exit: 0`, and a JSON object whose `name` is `NVIDIA GeForce RTX 5080` and `architecture` is `Blackwell` on hal9k-win.
- **List.** Same run. Step `02-list-gpus.txt` shows `--json list-gpus`, `exit: 0`, and a JSON array with one entry for the RTX 5080. The AMD iGPU is not listed (NVAPI sees NVIDIA GPUs only).
- **No side effects.** `verdict.json` has `pass: true`, `proxy.log` is empty, and `fingerprint-before.json` equals `fingerprint-after.json`.

## Gotchas

- `temperature_c` and the clock fields change between runs; never assert on them.
- `list-gpus --json` reports `core_clock_mhz` and `memory_clock_mhz` as `null`, while `detect-gpu --json` fills them. That is current app behavior, not a harness fault.
- If NVAPI fails to initialise, doctor's `NVAPI reachable` check fails first. On hal9k-win NVAPI works from a plain ssh session; no desktop session is needed.
