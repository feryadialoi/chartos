#!/bin/sh
# Installs chartos, and optionally its agent skill.
#
#   curl -fsSL https://raw.githubusercontent.com/feryadialoi/chartos/main/install.sh | sh
#   curl -fsSL https://raw.githubusercontent.com/feryadialoi/chartos/main/install.sh | sh -s -- --skill
#
# Downloads the latest prebuilt binary for this machine and checks its SHA-256 sum. With --build,
# or on a machine with no prebuilt binary, it builds main from source with cargo. Run from a
# clone (./install.sh), it builds the local checkout.
#
# Options:
#   --skill          Also install the agent skill to ~/.claude/skills/chartos (Claude Code) and
#                    ~/.agents/skills/chartos (Codex, OpenCode, Pi); SKILL_DIR=dir picks one folder
#   --skill-only     Install only the agent skill
#   --build          Build from source with cargo instead of downloading a binary
#   --dir DIR        Install into DIR (or set CHARTOS_INSTALL_DIR); default: where chartos already
#                    is, else ~/.local/bin
set -eu

REPO="https://github.com/feryadialoi/chartos"
API="https://api.github.com/repos/feryadialoi/chartos"
SKILL=0
BINARY=1
BUILD=0
DIR="${CHARTOS_INSTALL_DIR:-}"
SKILL_DIRS="${SKILL_DIR:-$HOME/.claude/skills/chartos $HOME/.agents/skills/chartos}"

while [ $# -gt 0 ]; do
  case "$1" in
    --skill) SKILL=1 ;;
    --skill-only) SKILL=1; BINARY=0 ;;
    --build) BUILD=1 ;;
    --dir) shift; DIR="${1:?--dir needs a folder}" ;;
    -h|--help) sed -n '2,17p' "$0" 2>/dev/null || true; exit 0 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
  shift
done

say() { printf '\033[1mchartos:\033[0m %s\n' "$*"; }
die() { say "$*" >&2; exit 1; }

# A local checkout is used when the script runs from one.
LOCAL=""
case "$0" in
  */install.sh|install.sh)
    d=$(cd "$(dirname "$0")" && pwd)
    [ -f "$d/Cargo.toml" ] && grep -q '^name = "chartos"' "$d/Cargo.toml" && LOCAL="$d"
    ;;
esac

# Where the binary goes: --dir, the install root an older `chartos update` passes, the folder of
# the chartos already on PATH (so an update replaces it instead of adding a second copy), or
# ~/.local/bin.
if [ -z "$DIR" ]; then
  if [ -n "${CARGO_INSTALL_ROOT:-}" ]; then
    DIR="$CARGO_INSTALL_ROOT/bin"
  elif old=$(command -v chartos 2>/dev/null) && [ -w "$(dirname "$old")" ]; then
    DIR=$(dirname "$old")
  else
    DIR="$HOME/.local/bin"
  fi
fi

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
# The folder holding skills/chartos/SKILL.md for what was installed.
SRC=""

# The release target of this machine, or nothing when no binary is built for it.
target() {
  case "$(uname -s)-$(uname -m)" in
    Darwin-arm64) echo aarch64-apple-darwin ;;
    Darwin-x86_64) echo x86_64-apple-darwin ;;
    Linux-x86_64) echo x86_64-unknown-linux-musl ;;
    Linux-aarch64|Linux-arm64) echo aarch64-unknown-linux-musl ;;
  esac
}

sha256() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1
}

# Puts the file $1 at $DIR/chartos through a rename, so a running copy keeps its old file.
place() {
  mkdir -p "$DIR"
  cp "$1" "$DIR/chartos.new" && chmod 755 "$DIR/chartos.new" && mv -f "$DIR/chartos.new" "$DIR/chartos"
}

# The latest release binary for this machine, checked against its sum. Fails, changing nothing,
# when there is none or it does not match.
download() {
  url="$REPO/releases/latest/download/chartos-$1.tar.gz"
  if ! curl -fsSL "$url" -o "$TMP/release.tar.gz" 2>/dev/null || ! curl -fsSL "$url.sha256" -o "$TMP/sum" 2>/dev/null; then
    return 1
  fi
  [ "$(sha256 "$TMP/release.tar.gz")" = "$(cut -d' ' -f1 < "$TMP/sum")" ] || die "checksum mismatch, not installing it"
  mkdir -p "$TMP/release"
  tar -xzf "$TMP/release.tar.gz" -C "$TMP/release"
  place "$TMP/release/chartos"
  SRC="$TMP/release"
}

# Builds the local checkout, or main from its source archive (no git clone).
build() {
  command -v cargo >/dev/null 2>&1 || die "cargo not found. Install Rust first: https://rustup.rs"
  if [ -n "$LOCAL" ]; then
    say "building $LOCAL"
    src="$LOCAL"
  else
    say "building $REPO (main)"
    curl -fsSL "$REPO/archive/refs/heads/main.tar.gz" | tar -xz -C "$TMP"
    src="$TMP/chartos-main"
  fi
  CARGO_INCREMENTAL=0 cargo build --locked --release --manifest-path "$src/Cargo.toml" --target-dir "$TMP/target"
  place "$TMP/target/release/chartos"
  SRC="$src"
}

if [ "$BINARY" = 1 ]; then
  t=$(target)
  if [ "$BUILD" = 1 ] || [ -n "$LOCAL" ]; then
    build
  elif [ -z "$t" ]; then
    say "no prebuilt binary for $(uname -s) $(uname -m), building from source"
    build
  elif ! download "$t"; then
    die "could not download the release for $t; try again, or pass --build to compile it here"
  fi
  say "installed $DIR/chartos ($("$DIR/chartos" --version))"
  case ":$PATH:" in
    *":$DIR:"*) ;;
    *) say "note: $DIR is not on PATH; add it, for example: export PATH=\"$DIR:\$PATH\"" ;;
  esac
  first=$(command -v chartos 2>/dev/null || true)
  if [ -n "$first" ] && [ "$first" != "$DIR/chartos" ]; then
    say "note: $first comes first on PATH; remove it to use the one just installed"
  fi
fi

if [ "$SKILL" = 1 ]; then
  if [ -z "$SRC" ]; then
    # --skill-only: the skill of the latest release, or of the local checkout.
    if [ -n "$LOCAL" ]; then
      SRC="$LOCAL"
    else
      tag=$(curl -fsSL "$API/releases/latest" 2>/dev/null | sed -n 's/.*"tag_name": *"\([^"]*\)".*/\1/p' | head -n 1)
      mkdir -p "$TMP/skill/skills/chartos"
      curl -fsSL "https://raw.githubusercontent.com/feryadialoi/chartos/${tag:-main}/skills/chartos/SKILL.md" \
        -o "$TMP/skill/skills/chartos/SKILL.md"
      SRC="$TMP/skill"
    fi
  fi
  for dir in $SKILL_DIRS; do
    mkdir -p "$dir"
    cp "$SRC/skills/chartos/SKILL.md" "$dir/SKILL.md"
    say "skill installed to $dir"
  done
fi
