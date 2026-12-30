#!/bin/sh
# Installs the latest Quarry on macOS or Linux, for the current user.
#
#   curl -fsSL https://raw.githubusercontent.com/Dipendra-creator/quarry/main/install.sh | sh
#
# It downloads the package for this computer from Quarry's GitHub releases, checks it
# against the release's SHA256SUMS.txt, and puts it here:
#
#   macOS   /Applications/Quarry.app (~/Applications if that folder is not yours to change)
#   Linux   ~/.local/opt/quarry, links in ~/.local/bin and a launcher entry
#
# It never uses sudo. QUARRY_VERSION=0.8.0 picks a version, QUARRY_DIR another folder.
set -eu

repo="https://github.com/Dipendra-creator/quarry"

say() { printf '%s\n' "$*"; }
fail() { printf 'Quarry was not installed: %s\n' "$*" >&2; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || fail "this script needs $1."; }

main() {
    need curl
    system=$(uname -s)
    cpu=$(uname -m)
    case "$system" in
        Darwin)
            platform=macos; ext=zip
            # A shell under Rosetta says x86_64 on Apple silicon.
            [ "$(sysctl -n hw.optional.arm64 2>/dev/null || true)" = 1 ] && cpu=arm64
            ;;
        Linux) platform=linux; ext=tar.gz; need tar ;;
        *) fail "there is no package for $system. On Windows, use install.ps1." ;;
    esac
    case "$cpu" in
        arm64 | aarch64) arch=arm64 ;;
        x86_64 | amd64) arch=x64 ;;
        *) fail "there is no package for a $cpu processor." ;;
    esac

    version=${QUARRY_VERSION:-}
    version=${version#v}
    if [ -z "$version" ]; then
        # The page of the latest release leads to its tag. This needs no API and has no limit.
        page=$(curl -fsSL -o /dev/null -w '%{url_effective}' "$repo/releases/latest") ||
            fail "GitHub did not say which release is the latest."
        version=${page##*/v}
    fi
    case "$version" in
        [0-9]*.[0-9]*.[0-9]*) ;;
        *) fail "\"$version\" is not a version." ;;
    esac

    file="Quarry-$version-$platform-$arch.$ext"
    work=$(mktemp -d)
    trap 'rm -rf "$work"' EXIT
    trap 'exit 1' HUP INT TERM

    say "Downloading Quarry $version for $platform $arch"
    curl -fL --progress-bar -o "$work/$file" "$repo/releases/download/v$version/$file" ||
        fail "$file could not be downloaded."
    curl -fsSL -o "$work/SHA256SUMS.txt" "$repo/releases/download/v$version/SHA256SUMS.txt" ||
        fail "the release's checksums could not be downloaded."

    wanted=$(awk -v file="$file" '$2 == file { print $1 }' "$work/SHA256SUMS.txt")
    [ -n "$wanted" ] || fail "the release has no checksum for $file."
    if command -v sha256sum >/dev/null 2>&1; then
        actual=$(sha256sum "$work/$file" | cut -d ' ' -f 1)
    else
        need shasum
        actual=$(shasum -a 256 "$work/$file" | cut -d ' ' -f 1)
    fi
    [ "$wanted" = "$actual" ] || fail "$file does not match its checksum."

    "install_$platform"
}

# Puts $1 in the place of $2, and brings the old one back if that fails.
swap() {
    # macOS can keep one app, here the terminal, from changing another that is signed.
    hint=""
    if [ "$platform" = macos ]; then
        hint=" If macOS says that your terminal may not change apps, use Check for Updates in Quarry, or allow the terminal in System Settings > Privacy & Security > App Management."
    fi
    old="$2.before-update"
    rm -rf "$old"
    if [ -e "$2" ]; then mv "$2" "$old" || fail "$2 could not be replaced.$hint"; fi
    if mv "$1" "$2"; then
        rm -rf "$old"
    else
        rm -rf "$2"
        if [ -e "$old" ]; then mv "$old" "$2"; fi
        fail "$2 could not be written."
    fi
}

install_macos() {
    dir=${QUARRY_DIR:-/Applications}
    if [ -z "${QUARRY_DIR:-}" ] && [ ! -w "$dir" ]; then dir="$HOME/Applications"; fi
    mkdir -p "$dir"
    if pgrep -f "$dir/Quarry.app/Contents/MacOS/quarry\$" >/dev/null 2>&1; then
        fail "it is open. Quit Quarry and run this again."
    fi
    ditto -x -k "$work/$file" "$work/app"
    # Copied next to its place first, so the last step is only a rename.
    rm -rf "$dir/.Quarry.new"
    ditto "$work/app/Quarry.app" "$dir/.Quarry.new"
    swap "$dir/.Quarry.new" "$dir/Quarry.app"
    say "Quarry $version is in $dir. Open it from there, or run:"
    say "  open \"$dir/Quarry.app\""
}

install_linux() {
    dir=${QUARRY_DIR:-$HOME/.local/opt/quarry}
    bin="$HOME/.local/bin"
    data=${XDG_DATA_HOME:-$HOME/.local/share}
    if [ -e "$dir" ] && [ ! -x "$dir/quarry-mcp" ]; then
        fail "$dir is there already and holds something else."
    fi
    mkdir -p "$(dirname "$dir")" "$bin" "$data/applications"
    rm -rf "$dir.new"
    mkdir "$dir.new"
    tar -xzf "$work/$file" -C "$dir.new" --strip-components 1
    swap "$dir.new" "$dir"
    ln -sf "$dir/quarry" "$bin/quarry"
    ln -sf "$dir/quarry-mcp" "$bin/quarry-mcp"
    sed -e "s|^Exec=.*|Exec=\"$dir/quarry\"|" -e "s|^Icon=.*|Icon=$dir/quarry.png|" \
        "$dir/quarry.desktop" >"$data/applications/io.github.dipendra-creator.quarry.desktop"

    say "Quarry $version is in $dir. Open it from your app launcher, or run:"
    say "  $bin/quarry"
    if command -v ldd >/dev/null 2>&1; then
        missing=$(ldd "$dir/quarry" 2>/dev/null | awk '/not found/ { print $1 }' | sort -u | tr '\n' ' ')
        if [ -n "$missing" ]; then
            say ""
            say "It needs these libraries, which your system does not have yet: $missing"
        fi
    fi
}

# Called last, so a download that breaks off half-way runs nothing.
main "$@"
