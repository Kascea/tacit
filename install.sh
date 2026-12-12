#!/bin/sh
# Installs Tacit from its GitHub releases:
#
#   curl -fsSL https://raw.githubusercontent.com/Kascea/tacit/main/install.sh | sh
#   curl -fsSL https://raw.githubusercontent.com/Kascea/tacit/main/install.sh | sh -s -- v0.4.0
#
# Without a version it installs the latest release. Set TACIT_INSTALL_DIR to
# install somewhere other than /usr/local/bin.
set -eu

fail() {
    echo "tacit install: $*" >&2
    exit 1
}

# A function, so that a download that is cut off runs nothing.
main() {
    version="${1:-latest}"
    dir="${TACIT_INSTALL_DIR:-/usr/local/bin}"

    case "$(uname -s)" in
        Linux) os=linux ;;
        Darwin) os=macos ;;
        MINGW* | MSYS* | CYGWIN*)
            fail "on Windows, run this in PowerShell instead: irm https://raw.githubusercontent.com/Kascea/tacit/main/install.ps1 | iex" ;;
        *) fail "there is no build for $(uname -s)" ;;
    esac
    case "$(uname -m)" in
        x86_64 | amd64) arch=x64 ;;
        arm64 | aarch64) arch=arm64 ;;
        *) fail "there is no build for $(uname -m)" ;;
    esac

    archive="tacit-$os-$arch.tar.gz"
    releases=https://github.com/Kascea/tacit/releases
    if [ "$version" = latest ]; then
        url="$releases/latest/download"
    else
        url="$releases/download/v${version#v}"
    fi

    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp"' EXIT

    for file in "$archive" checksums.txt; do
        curl -fsSL --retry 3 -o "$tmp/$file" "$url/$file" || fail "could not download $url/$file"
    done

    expected="$(awk -v file="$archive" '$2 == file { print $1 }' "$tmp/checksums.txt")"
    [ -n "$expected" ] || fail "checksums.txt does not list $archive"
    if command -v sha256sum >/dev/null; then
        actual="$(sha256sum "$tmp/$archive")"
    else
        actual="$(shasum -a 256 "$tmp/$archive")"
    fi
    [ "${actual%% *}" = "$expected" ] || fail "the checksum of $archive does not match"

    tar -xzf "$tmp/$archive" -C "$tmp" tacit
    "$tmp/tacit" --help >/dev/null ||
        fail "the binary does not run on this system. On Linux it needs glibc 2.35 or newer"

    if mkdir -p "$dir" 2>/dev/null && [ -w "$dir" ]; then
        sudo=
    elif command -v sudo >/dev/null; then
        sudo=sudo
    else
        fail "cannot write to $dir. Set TACIT_INSTALL_DIR to another directory"
    fi
    $sudo mkdir -p "$dir"
    $sudo install -m 755 "$tmp/tacit" "$dir/tacit" || fail "could not install to $dir"

    echo "Installed tacit ($version) to $dir/tacit"
    case ":$PATH:" in
        *":$dir:"*) ;;
        *) echo "Add $dir to your PATH to run it as 'tacit'." ;;
    esac
}

main "$@"
