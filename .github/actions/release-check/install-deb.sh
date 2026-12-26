#!/usr/bin/env bash
# install-deb.sh <folder> <version>: installs each .deb in the folder that is
# for this machine's architecture in a clean Ubuntu container, and checks its
# version and that its programs find their libraries. Does nothing for a release
# without a .deb. A release for several architectures runs this on each.
set -euo pipefail

directory=$(realpath "$1") version=$2
shopt -s nullglob
debs=("$directory"/*.deb)
if [ ${#debs[@]} = 0 ]; then
  echo "this release has no .deb"
  exit 0
fi

host=$(dpkg --print-architecture)
installed=0
for deb in "${debs[@]}"; do
  arch=$(dpkg-deb --field "$deb" Architecture)
  if [ "$arch" != "$host" ] && [ "$arch" != all ]; then
    echo "$(basename "$deb") is for $arch, not checked on $host"
    continue
  fi
  installed=$((installed + 1))
  docker run --rm --volume "$directory:/release:ro" --env VERSION="$version" \
    --env DEB="/release/$(basename "$deb")" ubuntu:24.04 bash -euc '
      export DEBIAN_FRONTEND=noninteractive
      apt-get update -qq
      apt-get install -y -qq --no-install-recommends "$DEB" > /dev/null
      package=$(dpkg-deb --field "$DEB" Package)
      installed=$(dpkg-query --show --showformat="\${Version}" "$package")
      case "$installed" in
        "$VERSION" | "$VERSION"-*) ;;
        *) echo "::error::$package has version $installed, not $VERSION"; exit 1 ;;
      esac
      programs=$(dpkg --listfiles "$package" | grep "^/usr/bin/.")
      for program in $programs; do
        libraries=$(ldd "$program" 2>&1 || true)
        if grep "not found" <<< "$libraries"; then
          echo "::error::$program does not find its libraries"
          exit 1
        fi
      done
      echo "$package $installed installs, with" $programs
    '
done

if [ "$installed" = 0 ]; then
  echo "::error::no .deb of this release is for $host"
  exit 1
fi
