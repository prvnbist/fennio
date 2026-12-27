#!/bin/sh
# Installs fennio, file tools for AI agents.
#
#   curl -fsSL https://raw.githubusercontent.com/prvnbist/fennio/main/apps/website/public/install.sh | sh
#
# Downloads the program for this Mac from GitHub, checks it against the
# published checksum and puts it in ~/.local/bin. Does not use sudo and does not
# change your shell settings.
#
# Settings, given as environment variables:
#   FENNIO_INSTALL_DIR   where to put the program   [default: ~/.local/bin]
#   FENNIO_VERSION       version such as 0.1.0      [default: the newest]
#   FENNIO_DOWNLOAD_URL  folder to download from    [default: GitHub]

set -eu

fail() {
  echo "error: $1" >&2
  exit 1
}

# Everything is in a function, so that a script cut off halfway does nothing.
main() {
  [ "$(uname -s)" = Darwin ] || fail "fennio runs on macOS only"

  # A shell running under Rosetta reports an Intel processor, so ask the system.
  if [ "$(sysctl -n hw.optional.arm64 2>/dev/null || true)" = 1 ]; then
    target=aarch64-apple-darwin
  elif [ "$(uname -m)" = x86_64 ]; then
    target=x86_64-apple-darwin
  else
    fail "there is no fennio build for $(uname -m)"
  fi

  releases=https://github.com/prvnbist/fennio/releases
  if [ -n "${FENNIO_DOWNLOAD_URL:-}" ]; then
    url=$FENNIO_DOWNLOAD_URL
  elif [ -n "${FENNIO_VERSION:-}" ]; then
    url=$releases/download/v${FENNIO_VERSION#v}
  else
    url=$releases/latest/download
  fi
  folder=${FENNIO_INSTALL_DIR:-${HOME:?HOME is not set}/.local/bin}
  name=fennio-$target
  archive=$name.tar.gz

  temp=$(mktemp -d)
  trap 'rm -rf "$temp"' EXIT
  trap 'exit 1' HUP INT TERM

  echo "Downloading $url/$archive"
  curl -fsSL -o "$temp/$archive" "$url/$archive" ||
    fail "could not download $archive"
  curl -fsSL -o "$temp/$archive.sha256" "$url/$archive.sha256" ||
    fail "could not download the checksum"

  wanted=$(cut -d ' ' -f 1 "$temp/$archive.sha256")
  actual=$(shasum -a 256 "$temp/$archive" | cut -d ' ' -f 1)
  if [ -z "$wanted" ] || [ "$wanted" != "$actual" ]; then
    fail "the checksum does not match, so nothing was installed"
  fi

  tar -xzf "$temp/$archive" -C "$temp"
  version=$("$temp/$name/fennio" --version) ||
    fail "the downloaded program does not run on this Mac"

  mkdir -p "$folder" || fail "could not create $folder"
  # Copy next to the final place first, so an old version is replaced in one step.
  new=$folder/.fennio-new-$$
  if ! cp "$temp/$name/fennio" "$new" || ! chmod 755 "$new" || ! mv -f "$new" "$folder/fennio"; then
    rm -f "$new"
    fail "could not write to $folder"
  fi
  echo "Installed $version to $folder/fennio"

  case ":$PATH:" in
    *":$folder:"*)
      found=$(command -v fennio || true)
      if [ "$found" != "$folder/fennio" ]; then
        echo "Another fennio comes first on your PATH: $found"
      fi
      ;;
    *)
      echo
      echo "$folder is not on your PATH, so agents will not find fennio yet."
      echo "Add this line to your shell settings, for example ~/.zshrc:"
      echo
      echo "  export PATH=\"$folder:\$PATH\""
      ;;
  esac
  echo
  echo "Next: https://github.com/prvnbist/fennio#readme"
}

main
