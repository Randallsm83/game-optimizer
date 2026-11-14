#!/usr/bin/env bash
# Shows that every cell that holds today is able to fail: breaks the product code in a
# throwaway copy, one change at a time, and expects check.sh to report the guarded cell as a
# NEW VIOLATION. Run it after editing the harness. See SKILL.md.
set -uo pipefail

SKILL_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="${GAME_OPTIMIZER_REPO:-$(cd "$SKILL_DIR/../../.." && pwd)}"
STATE="${XDG_STATE_HOME:-$HOME/.local/state}/verify-game-optimizer/formal-verify-backup-restore"
MUTANT="$STATE/mutant"
REPORT="$STATE/evidence/prove-can-fail-$(date -u +%Y%m%dT%H%M%SZ).txt"
mkdir -p "$STATE/evidence"
missed=0
stale=0

# mutate <cell that must fail> <file> <perl substitution> <what the change breaks>
mutate() {
    local cell=$1 file=$2 expr=$3 what=$4 out code
    rm -rf "$MUTANT"
    mkdir -p "$MUTANT"
    cp -R "$REPO/src" "$MUTANT/src"
    cp "$REPO/Cargo.toml" "$MUTANT/Cargo.toml"
    perl -pi -e "$expr" "$MUTANT/$file"
    if cmp -s "$REPO/$file" "$MUTANT/$file"; then
        echo "STALE  $cell <- $what: the substitution no longer matches $file"
        stale=1
        return
    fi
    out="$(GAME_OPTIMIZER_REPO="$MUTANT" "$SKILL_DIR/check.sh" 2>&1)"
    code=$?
    if [ "$code" -eq 1 ] && echo "$out" | grep -qx "  NEW VIOLATION $cell"; then
        echo "CAUGHT $cell <- $what"
    else
        echo "MISSED $cell <- $what (check.sh exit $code)"
        missed=1
    fi
}

{
    mutate setting/FRL_FPS/tool-value src/main.rs \
        's/settings\.frame_rate_limit = Some\(v\);/let _ = v;/' \
        'capture_nvidia_backup stops capturing the frame rate limit'
    mutate setting/PRERENDERLIMIT/tool-value src/main.rs \
        's/settings\.low_latency_mode = Some\(v\);/let _ = v;/' \
        'capture_nvidia_backup stops capturing low latency mode'
    # shellcheck disable=SC2016
    mutate setting/VSYNCMODE/tool-value src/drivers/settings.rs \
        's/(x if x == vsync_values::FORCEOFF => Some\(Self::)Off/${1}On/' \
        'VSyncMode::from_nvapi_value decodes FORCEOFF as On'
    mutate setting/PREFERRED_PSTATE/tool-value src/main.rs \
        's/"adaptive" => Some\(PowerManagementMode::Adaptive\)/"adaptive" => None/' \
        'driver_settings_to_profile drops power_management "adaptive"'
    mutate setting/SHADER_DISK_CACHE/tool-value src/main.rs \
        's/shader_cache_values::ON => "on"/shader_cache_values::ON => "off"/' \
        'capture_nvidia_backup records an enabled shader cache as "off"'
    mutate setting/OGL_THREAD_CONTROL/tool-value src/main.rs \
        's/thread_control_values::DISABLE => "off"/thread_control_values::DISABLE => "auto"/' \
        'capture_nvidia_backup records disabled threaded optimization as "auto"'
    mutate setting/CUDA_FORCE_P2_STATE/tool-value src/main.rs \
        's/Some\(v != 0\)/Some(v == 0)/' \
        'capture_nvidia_backup inverts cuda_force_p2'
    mutate setting/bystanders/untouched src/drivers/nvidia.rs \
        's/if let Some\(mfaa\) = profile\.mfaa \{/if let Some(mfaa) = profile.mfaa.or(Some(true)) {/' \
        'driver_profile_writes always writes MFAA'
    mutate profile/others/untouched src/drivers/nvidia.rs \
        's/match session\.find_profile\(&profile_name\) \{/match session.find_profile("Unrelated Game") {/' \
        'set_profile writes into another game'"'"'s profile'
    rm -rf "$MUTANT"

    echo
    if [ "$stale" -ne 0 ]; then
        echo "RESULT: STALE - rewrite the substitutions marked STALE so they break the current code again"
    elif [ "$missed" -ne 0 ]; then
        echo "RESULT: MISSED - the check did not notice a broken variant; fix the harness, not the mutation"
    else
        echo "RESULT: every holding cell failed on its broken variant"
    fi
} | tee "$REPORT"
echo "report: $REPORT"

grep -q '^RESULT: every holding cell failed' "$REPORT"
