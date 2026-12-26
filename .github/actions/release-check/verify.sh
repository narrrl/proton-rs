#!/usr/bin/env bash
# verify.sh <folder> <owner/repo> <git ref>: checks that SHA256SUMS names every
# file in the folder with its right checksum, and that a workflow of the
# repository built each file from that ref.
set -euo pipefail

directory=$1 repo=$2 ref=$3
cd "$directory"

listed=$(sed -E 's/^[0-9a-f]{64} [ *]//' SHA256SUMS | LC_ALL=C sort)
present=$(find . -maxdepth 1 -type f ! -name SHA256SUMS -printf '%f\n' | LC_ALL=C sort)
if [ "$listed" != "$present" ]; then
  echo "::error::SHA256SUMS does not name the files of the release"
  diff <(echo "$listed") <(echo "$present") || true
  exit 1
fi
sha256sum --check --strict SHA256SUMS

for file in *; do
  echo "$file"
  gh attestation verify "$file" --repo "$repo" --source-ref "$ref" > /dev/null
done
echo "every file was built by $repo from $ref"
