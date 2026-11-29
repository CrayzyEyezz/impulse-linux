#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

command -v cargo >/dev/null

if command -v brew >/dev/null 2>&1; then
    export PKG_CONFIG_PATH="$(brew --prefix)/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
    export LIBRARY_PATH="$(brew --prefix)/lib${LIBRARY_PATH:+:$LIBRARY_PATH}"
fi
export RUST_FONTCONFIG_DLOPEN="${RUST_FONTCONFIG_DLOPEN:-1}"

crates=(agent agent-helper checks client disk fetch i18n impulse journal keyhook launchers model pe plugins remote sdk shell sound topmost tray updater video wand)
packages=()
for crate in "${crates[@]}"; do
    packages+=(-p "$crate")
done

run() {
    echo "> $*"
    "$@"
}

run cargo fmt --all -- --check
run cargo clippy --all-targets "${packages[@]}" -- -D warnings
run cargo test --quiet "${packages[@]}"

if [ -d web/panel/node_modules ] && command -v pnpm >/dev/null 2>&1; then
    run pnpm --dir web/panel verify
else
    echo "panel not installed: its checks skipped"
fi

echo "all checks passed"
