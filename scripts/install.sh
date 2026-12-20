#!/bin/sh
# Install Dotwarden (spec §2):  curl -fsSL <release>/install.sh | sh
#
# Downloads this release's bundle for the machine, verifies it against the
# release's SHA256SUMS and the bundle's own manifest, installs it to
# ~/.local/share/dotwarden/releases/<version>/, points
# ~/.local/share/dotwarden/current at it and links dotwarden and dw into
# ~/.local/bin. No sudo. Re-running it upgrades; it never deletes a release.
#
# This file is a template: the release workflow fills in the version and the
# newest prerelease. DOTWARDEN_DOWNLOAD_URL replaces the release's download
# URL (a mirror, or a local directory as file:///path).
set -eu

VERSION='@VERSION@'
PRERELEASE='@PRERELEASE@'
REPO_URL='https://github.com/ujjwal6792/dot-cli'

say() { printf '%s\n' "$*"; }
die() { printf 'install.sh: %s\n' "$*" >&2; exit 1; }

# Only https, unless the download location is overridden (a file:// mirror).
fetch() {
  if [ -n "${DOTWARDEN_DOWNLOAD_URL:-}" ]; then
    curl -fsSL "$1" -o "$2"
  else
    curl -fsSL --proto '=https' "$1" -o "$2"
  fi
}

# The whole script is one function, so a truncated download runs nothing.
main() {
  case "$VERSION" in
    *@*) die "this is the install.sh template; use the install.sh attached to a release" ;;
  esac
  case "$PRERELEASE" in *@*) PRERELEASE='' ;; esac
  base=${DOTWARDEN_DOWNLOAD_URL:-$REPO_URL/releases/download/v$VERSION}

  case "$(uname -s)-$(uname -m)" in
    Darwin-arm64) platform=darwin-arm64 ;;
    Darwin-x86_64) die "Intel Macs are not supported; dotwarden runs on Apple silicon (arm64) Macs" ;;
    Linux-x86_64|Linux-amd64) platform=linux-amd64 ;;
    Linux-aarch64|Linux-arm64) platform=linux-arm64 ;;
    *) die "unsupported system $(uname -s) $(uname -m); dotwarden runs on macOS arm64 and Linux" ;;
  esac

  command -v curl >/dev/null 2>&1 || die "curl is needed to download dotwarden"
  command -v tar >/dev/null 2>&1 || die "tar is needed to unpack dotwarden"
  if command -v sha256sum >/dev/null 2>&1; then sha256() { sha256sum "$@"; }
  elif command -v shasum >/dev/null 2>&1; then sha256() { shasum -a 256 "$@"; }
  else die "sha256sum or shasum is needed to verify the download"; fi

  root="$HOME/.local/share/dotwarden"
  bindir="$HOME/.local/bin"
  for link in "$bindir/dotwarden" "$bindir/dw"; do
    if [ -e "$link" ] && [ ! -L "$link" ]; then
      die "$link exists and is not a link; move it away and re-run"
    fi
  done

  # Work beside the releases, so the verified bundle is renamed into place, and
  # leave no empty directories behind if nothing is installed.
  mkdir -p "$root/releases"
  tmp=$(mktemp -d "$root/releases/.tmp.XXXXXX")
  trap 'rm -rf "$tmp"; rmdir "$root/releases" "$root" 2>/dev/null || true' EXIT

  fetch "$base/SHA256SUMS" "$tmp/SHA256SUMS" || die "cannot download $base/SHA256SUMS"
  name="dotwarden-$VERSION-$platform"
  archive="$name.tar.gz"
  want=$(awk -v f="$archive" '$2 == f || $2 == "*" f { print $1 }' "$tmp/SHA256SUMS")
  if [ -z "$want" ]; then
    # Stable releases publish fewer targets than prereleases (Linux x86-64 until
    # v1.1); Linux arm64 is in neither.
    case "$VERSION" in *-*) PRERELEASE='' ;; esac
    [ "$platform" = linux-arm64 ] && PRERELEASE=''
    if [ -n "$PRERELEASE" ]; then
      die "dotwarden $VERSION is not published for $platform yet.
Install the prerelease $PRERELEASE instead:
  curl -fsSL $REPO_URL/releases/download/v$PRERELEASE/install.sh | sh"
    fi
    die "dotwarden $VERSION is not published for $platform"
  fi

  say "Downloading $archive"
  fetch "$base/$archive" "$tmp/$archive" || die "cannot download $base/$archive"
  got=$(sha256 "$tmp/$archive" | cut -d' ' -f1)
  [ "$got" = "$want" ] || die "checksum mismatch for $archive (expected $want, got $got); nothing was installed"
  tar -xzf "$tmp/$archive" -C "$tmp"
  [ -d "$tmp/$name" ] || die "$archive does not hold $name/"
  grep -Eq '^[0-9a-f]{64}  bin/dotwarden$' "$tmp/$name/SHA256SUMS" 2>/dev/null \
    || die "$archive's manifest does not list bin/dotwarden; nothing was installed"
  (cd "$tmp/$name" && sha256 -c SHA256SUMS >/dev/null 2>&1) \
    || die "$archive does not match its own manifest; nothing was installed"

  dest="$root/releases/$VERSION"
  if [ -d "$dest" ]; then
    (cd "$dest" && sha256 -c SHA256SUMS >/dev/null 2>&1) \
      || die "$dest exists but does not match its manifest; move it away and re-run"
    say "dotwarden $VERSION is already in $dest"
  else
    mv "$tmp/$name" "$dest"
  fi

  old=""
  [ -L "$root/current" ] && old=$(readlink "$root/current")
  if [ -n "$old" ] && [ "$old" != "releases/$VERSION" ]; then
    ln -sfn "$old" "$root/previous"
  fi
  ln -sfn "releases/$VERSION" "$root/current"
  mkdir -p "$bindir"
  ln -sfn "$root/current/bin/dotwarden" "$bindir/dotwarden"
  ln -sfn "$root/current/bin/dw" "$bindir/dw"

  say "Installed dotwarden $VERSION ($platform) in $dest"
  [ -n "$old" ] && [ "$old" != "releases/$VERSION" ] && say "The previous version stays for 'dw self-update --rollback'."
  case ":$PATH:" in
    *":$bindir:"*) ;;
    *)
      say ""
      say "$bindir is not on your PATH. Add it to your shell's startup file:"
      say "  zsh:   echo 'export PATH=\"\$HOME/.local/bin:\$PATH\"' >> ~/.zshrc"
      say "  bash:  echo 'export PATH=\"\$HOME/.local/bin:\$PATH\"' >> ~/.bashrc"
      say "  fish:  fish_add_path ~/.local/bin"
      say "then open a new terminal and run: dw"
      ;;
  esac
}

main "$@"
