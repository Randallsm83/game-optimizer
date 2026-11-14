#!/usr/bin/env bash
# Drive game-optimizer on the Windows box from macOS/Linux.
# Usage: remote.sh launch | doctor | drive [journey|all] | cleanup
# Env: GO_WIN_HOST (default hal9k-win), GO_REPO (default D:\game-optimizer), GO_PROFILE (default "Elden Ring").
set -euo pipefail
host=${GO_WIN_HOST:-hal9k-win}
repo=${GO_REPO:-'D:\game-optimizer'}
profile=${GO_PROFILE:-Elden Ring}
here=$(cd "$(dirname "$0")" && pwd)
state=${XDG_STATE_HOME:-$HOME/.local/state}/verify-game-optimizer
action=${1:?usage: remote.sh launch|doctor|drive [journey|all]|cleanup}
journey=${2:-optimize-dry}

# scp paths are relative to the remote home; the harness lives in %TEMP%, so require the default TEMP layout.
tmp=$(ssh -o BatchMode=yes "$host" 'echo %TEMP%' | tr -d '\r')
[[ "$tmp" == *'\AppData\Local\Temp' ]] || { echo "unexpected remote TEMP: $tmp" >&2; exit 2; }
ssh -o BatchMode=yes "$host" 'if not exist "%TEMP%\verify-game-optimizer" mkdir "%TEMP%\verify-game-optimizer"'
scp -q "$here/verify.ps1" "$host:AppData/Local/Temp/verify-game-optimizer/verify.ps1"

rc=0
ssh -o BatchMode=yes "$host" "pwsh -NoProfile -NonInteractive -ExecutionPolicy Bypass -File %TEMP%\\verify-game-optimizer\\verify.ps1 -Action $action -Journey $journey -Repo \"$repo\" -GameProfile \"$profile\"" || rc=$?

if [[ "$action" == drive || "$action" == cleanup ]]; then
  mkdir -p "$state"
  # Pull evidence back so it survives even if the Windows TEMP is purged.
  scp -q -r "$host:AppData/Local/Temp/verify-game-optimizer/runs" "$state/" 2>/dev/null && echo "evidence copied to $state/runs"
fi
[[ "$action" == cleanup ]] && ssh -o BatchMode=yes "$host" 'del /q "%TEMP%\verify-game-optimizer\verify.ps1"'
exit "$rc"
