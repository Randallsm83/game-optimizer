#!/usr/bin/env bash
# Check that `optimize` followed by `backup restore` puts the NVIDIA driver database back.
# Usage, exit codes and how to read the output: SKILL.md in this directory.
set -uo pipefail

SKILL_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="${GAME_OPTIMIZER_REPO:-$(cd "$SKILL_DIR/../../.." && pwd)}"
STATE="${XDG_STATE_HOME:-$HOME/.local/state}/verify-game-optimizer/formal-verify-backup-restore"
BUILD="$STATE/build"
EVIDENCE="$STATE/evidence/$(date -u +%Y%m%dT%H%M%SZ)-$$"

PROPTEST_VERSION=1.12.0
NVAPI_SYS_CRATE=nvapi-sys-0.1.3
NVAPI_SYS_URL="https://static.crates.io/crates/nvapi-sys/$NVAPI_SYS_CRATE.crate"
NVAPI_SYS_SHA256=b29e9a9393c69ee856bfcf5f76ed1ef32d2c0dd6f58558fd43334278fc1e7ea7

die() {
    echo "HARNESS ERROR: $*" >&2
    exit 2
}

sha256() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | cut -d' ' -f1
    else
        shasum -a 256 "$1" | cut -d' ' -f1
    fi
}

for tool in cargo perl curl tar; do
    command -v "$tool" >/dev/null 2>&1 ||
        die "'$tool' is not on PATH (agent shells: source ~/.config/zsh/agent-env.zsh first)"
done
[ -f "$REPO/Cargo.toml" ] && [ -f "$REPO/src/main.rs" ] || die "$REPO is not the game-optimizer crate"

mkdir -p "$STATE" "$EVIDENCE"
mkdir "$STATE/lock" 2>/dev/null || die "another check is running (remove $STATE/lock if it is not)"
trap 'rmdir "$STATE/lock" 2>/dev/null' EXIT

# --- Coverage record: is the covered code still at the commit the harness was checked against?
# shellcheck disable=SC2016
SYNC_COMMIT="$(sed -n 's/^Sync commit: `\([0-9a-f]\{40\}\)`.*/\1/p' "$SKILL_DIR/SKILL.md")"
# shellcheck disable=SC2016
COVERED="$(sed -n 's/^| `\(src\/[^`]*\)`.*/\1/p' "$SKILL_DIR/SKILL.md" | sort -u)"
[ -n "$SYNC_COMMIT" ] && [ -n "$COVERED" ] || die "cannot read the sync commit and coverage table from SKILL.md"
{
    echo "repo: $REPO"
    echo "sync commit: $SYNC_COMMIT"
    if git -C "$REPO" rev-parse --git-dir >/dev/null 2>&1; then
        echo "repo HEAD: $(git -C "$REPO" rev-parse HEAD)"
        # shellcheck disable=SC2086
        drift="$({
            git -C "$REPO" diff --name-only "$SYNC_COMMIT" HEAD -- $COVERED 2>/dev/null
            git -C "$REPO" diff --name-only HEAD -- $COVERED 2>/dev/null
        } | sort -u)"
        if [ -n "$drift" ]; then
            echo "covered code CHANGED since the sync commit:"
            # shellcheck disable=SC2001
            echo "$drift" | sed 's/^/  /'
            echo "  -> compare the change with the coverage table in SKILL.md before trusting the verdict"
        else
            echo "covered code is unchanged since the sync commit"
        fi
    else
        echo "repo is not a git checkout: cannot compare with the sync commit"
    fi
    echo "cargo: $(cargo --version)"
    echo "rustc: $(rustc --version)"
} | tee "$EVIDENCE/env.txt"

# --- Scratch build: the product's own sources, plus the harness module and a private nvapi-sys.
grep -Eq '^\[(dev-dependencies|patch)' "$REPO/Cargo.toml" &&
    die "Cargo.toml now has [dev-dependencies] or [patch]; merge the two tables check.sh appends by hand"
mkdir -p "$BUILD"
rm -rf "$BUILD/src"
cp -R "$REPO/src" "$BUILD/src"
cp "$REPO/Cargo.toml" "$BUILD/Cargo.toml"
[ -f "$REPO/Cargo.lock" ] && cp "$REPO/Cargo.lock" "$BUILD/Cargo.lock"
cp "$SKILL_DIR/harness/formal_undo.rs" "$BUILD/src/formal_undo.rs"
printf '\n#[cfg(test)]\nmod formal_undo;\n' >>"$BUILD/src/main.rs"
cat >>"$BUILD/Cargo.toml" <<EOF

[dev-dependencies]
proptest = "=$PROPTEST_VERSION"

[patch.crates-io]
nvapi-sys = { path = "vendor/nvapi-sys" }
EOF

crate="$STATE/$NVAPI_SYS_CRATE.crate"
if [ ! -f "$crate" ] || [ "$(sha256 "$crate")" != "$NVAPI_SYS_SHA256" ]; then
    curl -fsSL "$NVAPI_SYS_URL" -o "$crate" || die "cannot download $NVAPI_SYS_URL"
    [ "$(sha256 "$crate")" = "$NVAPI_SYS_SHA256" ] || die "$crate does not match the pinned sha256"
fi
rm -rf "$STATE/vendor-new"
mkdir -p "$STATE/vendor-new"
tar -xzf "$crate" -C "$STATE/vendor-new" || die "cannot unpack $crate"
patched="$STATE/vendor-new/$NVAPI_SYS_CRATE"
perl -pi -e 's/^pub fn nvapi_QueryInterface\(/fn original_nvapi_query_interface(/' "$patched/src/nvapi.rs"
[ "$(grep -c '^fn original_nvapi_query_interface(' "$patched/src/nvapi.rs")" = 2 ] ||
    die "nvapi-sys no longer defines nvapi_QueryInterface the way check.sh patches it"
cat "$SKILL_DIR/harness/nvapi_query_hook.rs" >>"$patched/src/nvapi.rs"
# nvapi-sys warns heavily under the current rustc; keep the log for the product and the harness.
perl -pi -e 'print "#![allow(warnings)]\n" if $. == 1' "$patched/src/lib.rs"
# Replace the vendored copy only when it differs, so cargo does not rebuild it every run.
if ! diff -rq "$patched" "$BUILD/vendor/nvapi-sys" >/dev/null 2>&1; then
    rm -rf "$BUILD/vendor"
    mkdir -p "$BUILD/vendor"
    mv "$patched" "$BUILD/vendor/nvapi-sys"
fi
rm -rf "$STATE/vendor-new"

# --- Run the cells.
(
    cd "$BUILD" &&
        CARGO_TERM_COLOR=never CARGO_TARGET_DIR="$STATE/target" FORMAL_UNDO_OUT="$EVIDENCE" \
            cargo test --bin game_optimizer formal_undo:: -- --nocapture --test-threads=1
) >"$EVIDENCE/cargo-test.log" 2>&1
status=$?
if [ "$status" -ne 0 ] || [ ! -s "$EVIDENCE/cells.tsv" ]; then
    grep -E -A8 '^error|HARNESS ERROR|panicked at' "$EVIDENCE/cargo-test.log" | head -60
    echo "full log: $EVIDENCE/cargo-test.log"
    die "the cells did not run (cargo exit $status). Errors under src/formal_undo.rs or vendor/ mean the harness no longer fits the code; errors elsewhere mean the product does not compile"
fi

# --- Verdict: compare the violated cells with the recorded findings.
cut -f1,2 "$EVIDENCE/cells.tsv" | awk -F'\t' '$2 == "VIOLATED" { print $1 }' | sort >"$EVIDENCE/violated.txt"
grep -v '^#' "$SKILL_DIR/known-findings.txt" | awk 'NF { print $1 }' | sort >"$EVIDENCE/known.txt"
comm -23 "$EVIDENCE/violated.txt" "$EVIDENCE/known.txt" >"$EVIDENCE/new.txt"
comm -13 "$EVIDENCE/violated.txt" "$EVIDENCE/known.txt" >"$EVIDENCE/gone.txt"
total="$(wc -l <"$EVIDENCE/cells.tsv" | tr -d ' ')"
violated="$(wc -l <"$EVIDENCE/violated.txt" | tr -d ' ')"

{
    echo
    echo "cells: $total checked, $((total - violated)) hold, $violated violated ($(cut -f3 "$EVIDENCE/cells.tsv" | head -1) generated cases each)"
    if [ -s "$EVIDENCE/new.txt" ]; then
        echo "VERDICT: NEW VIOLATION - the undo property breaks where it held at the sync commit"
        sed 's/^/  NEW VIOLATION /' "$EVIDENCE/new.txt"
        code=1
    elif [ -s "$EVIDENCE/gone.txt" ]; then
        echo "VERDICT: FINDING NO LONGER REPRODUCES - remove these lines from known-findings.txt once you have confirmed the fix"
        sed 's/^/  NO LONGER VIOLATED /' "$EVIDENCE/gone.txt"
        code=4
    elif [ "$violated" -gt 0 ]; then
        echo "VERDICT: KNOWN FINDINGS ONLY - the undo property is violated exactly where known-findings.txt says, nowhere else"
        code=3
    else
        echo "VERDICT: HOLDS - every cell held"
        code=0
    fi
    echo "evidence: $EVIDENCE"
    echo "exit: $code"
} | tee "$EVIDENCE/verdict.txt"

# Show the counterexample of every cell that is news.
while IFS= read -r cell; do
    awk -v header="== $cell ==" '$0 == header { show = 1 } show && /^$/ { exit } show' "$EVIDENCE/counterexamples.txt"
    echo
done <"$EVIDENCE/new.txt"

exit "$(sed -n 's/^exit: //p' "$EVIDENCE/verdict.txt")"
