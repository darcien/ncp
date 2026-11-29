#!/usr/bin/env bash
# Compares the crates of the release build at the merge base of BASE and
# HEAD with the crates at HEAD. The merge base keeps the later changes of
# BASE out of the report. The script exits with status 1 when HEAD adds a
# crate or another version of a crate.
#
# Usage: crate-changes.sh BASE HEAD
#
# Writes the summary to GITHUB_STEP_SUMMARY, or to stdout when it is unset.
set -euo pipefail

dir="$(dirname "$0")"
base="$(git merge-base "$1" "$2")"
head="$(git rev-parse "$2")"
tmp="$(mktemp -d)"

trap 'git worktree remove --force "$tmp/base" 2> /dev/null || true
  git worktree remove --force "$tmp/head" 2> /dev/null || true
  rm -rf "$tmp"' EXIT

# Renovate can change rust-toolchain.toml. Use the toolchain of this
# checkout for the two commits, so that a worktree does not install another.
RUSTUP_TOOLCHAIN="$(rustup show active-toolchain | cut -d ' ' -f 1)"
export RUSTUP_TOOLCHAIN

current="$(git rev-parse HEAD)"
base_dir=.
head_dir=.
if [ "$base" != "$current" ]; then
  base_dir="$tmp/base"
  git worktree add --quiet --detach "$base_dir" "$base"
fi
if [ "$head" != "$current" ]; then
  head_dir="$tmp/head"
  git worktree add --quiet --detach "$head_dir" "$head"
fi

# The release contains only ncp. ncp-testkit holds the test servers, so its
# crates and the dev-dependencies are not in the release build.
list_crates() {
  cargo deny --manifest-path "$1/Cargo.toml" --locked --exclude-dev --exclude ncp-testkit \
    list -l crate -f json
}
list_crates "$base_dir" > "$tmp/base.json"
list_crates "$head_dir" > "$tmp/head.json"
jq -n -f "$dir/crate-changes.jq" \
  --slurpfile base "$tmp/base.json" --slurpfile head "$tmp/head.json" > "$tmp/changes.json"

# cargo tree does not read deny.toml. Give it the same targets as cargo-deny.
# The sed reads only a list with one target on each line.
read -ra targets <<< "$(sed -n '/^targets = \[/,/^\]/s/^ *"\([^"]*\)".*/--target=\1/p' "$head_dir/deny.toml" | xargs)"

# Prints the crates that use the crate $1 at version $2 directly, in the
# release build of HEAD.
parents() {
  cargo tree --manifest-path "$head_dir/Cargo.toml" --locked -e no-dev --all-features \
    --workspace --exclude ncp-testkit ${targets[@]+"${targets[@]}"} -i "$1@$2" --depth 1 --prefix depth \
    | sed -n 's/^1\([^ ]*\) v\([^ ]*\).*/\1 \2/p' | sort -u | paste -sd , - | sed 's/,/, /g'
}

# Prints the line of `name = "$1"` in the entry of version $2 in the
# Cargo.lock of HEAD.
lock_line() {
  git show "$head:Cargo.lock" | awk -v name="\"$1\"" -v version="\"$2\"" '
    $1 == "name" { line = NR; found = $3 == name }
    found && $1 == "version" && $3 == version { print line; exit }'
}

status=0
while IFS=$'\t' read -r name version kind; do
  status=1
  line="$(lock_line "$name" "$version")"
  used_by="$(parents "$name" "$version")"
  # %0A is a new line in the message of a workflow command.
  echo "::warning file=Cargo.lock,line=$line,title=$kind::Adds $name $version%0AUsed directly by: $used_by"
done < <(jq -r '.annotations[] | [.name, .version, .kind] | @tsv' "$tmp/changes.json")

echo "::notice::$(jq -r .notice "$tmp/changes.json")"
jq -r .summary "$tmp/changes.json" >> "${GITHUB_STEP_SUMMARY:-/dev/stdout}"
exit "$status"
