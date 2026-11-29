#!/usr/bin/env bash
# Compares the crates of the release build at the merge base of BASE and
# HEAD with the crates at HEAD. The merge base keeps the later changes of
# BASE out of the report. The script exits with status 1 when HEAD adds a
# crate or another version of a crate, or when ncp moves to a new version of
# a crate and another crate still uses the old version.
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

# cargo tree does not read deny.toml. Give it the same targets as cargo-deny.
# The sed reads only a list with one target on each line.
read -ra targets <<< "$(sed -n '/^targets = \[/,/^\]/s/^ *"\([^"]*\)".*/--target=\1/p' "$head_dir/deny.toml" | xargs)"

# Prints "NAME VERSION" for each crate at depth 1 of a cargo tree output.
depth_1() {
  sed -n 's/^1\([^ ]*\) v\([^ ]*\).*/\1 \2/p' | sort -u
}

# Prints the crates that ncp at $1 uses directly.
ncp_dependencies() {
  cargo tree --manifest-path "$1/Cargo.toml" --locked -e normal,build --all-features \
    -p ncp ${targets[@]+"${targets[@]}"} --depth 1 --prefix depth | depth_1
}
ncp_dependencies "$base_dir" > "$tmp/base-ncp.txt"
ncp_dependencies "$head_dir" > "$tmp/head-ncp.txt"

jq -n -f "$dir/crate-changes.jq" \
  --slurpfile base "$tmp/base.json" --slurpfile head "$tmp/head.json" \
  --rawfile base_ncp "$tmp/base-ncp.txt" --rawfile head_ncp "$tmp/head-ncp.txt" \
  > "$tmp/changes.json"

# Prints the crates that use the crate $1 at version $2 directly, in the
# release build of HEAD, as "a 1.0, b 2.0 and c 3.0".
parents() {
  cargo tree --manifest-path "$head_dir/Cargo.toml" --locked -e no-dev --all-features \
    --workspace --exclude ncp-testkit ${targets[@]+"${targets[@]}"} -i "$1@$2" --depth 1 --prefix depth \
    | depth_1 | paste -sd , - | sed 's/,/, /g; s/\(.*\), /\1 and /'
}

# Prints the line of `name = "$1"` in the entry of version $2 in the
# Cargo.lock of HEAD. awk reads the file, so its early exit gives no SIGPIPE.
lock_line() {
  awk -v name="\"$1\"" -v version="\"$2\"" '
    $1 == "name" { line = NR; found = $3 == name }
    found && $1 == "version" && $3 == version { print line; exit }' "$head_dir/Cargo.lock"
}

# Prints the line of the dependency $1 in the manifest of ncp at HEAD. It
# finds `NAME = ...`, `NAME.workspace = ...` or `package = "NAME"` in a
# dependency table.
manifest=crates/ncp/Cargo.toml
manifest_line() {
  awk -v name="$1" '/^\[/ { dep = $0 ~ /dependencies\]$/ }
    dep && ($0 ~ "^" name " *[=.]" || $0 ~ "package *= *\"" name "\"") { print NR; exit }' "$head_dir/$manifest"
}

# A warning sets the exit status. A notice does not.
status=0
summary=()
while IFS=$'\t' read -r level name anchor header versions; do
  message="$header"
  summary+=("- $header")
  for version in $versions; do
    line="$version for $(parents "$name" "$version")"
    # %0A is a new line in the message of a workflow command.
    message+="%0A  $line"
    summary+=("  - $line")
  done
  case "$anchor" in
    lock\ *) location=" file=Cargo.lock,line=$(lock_line "$name" "${anchor#lock }")" ;;
    manifest) at="$(manifest_line "$name")"; location=" file=$manifest,line=${at:-1}" ;;
    *) location="" ;;
  esac
  if [ "$level" = warning ]; then status=1; fi
  echo "::$level$location::$message"
done < <(jq -r '.items[] | [.level, .name, .anchor, .header, (.versions | join(" "))] | @tsv' "$tmp/changes.json")

notice="$(jq -r .notice "$tmp/changes.json")"
echo "::notice::$notice"
{
  printf '## Crates in the release build\n\n%s\n' "$notice"
  if [ ${#summary[@]} -gt 0 ]; then
    printf '\n'
    printf '%s\n' "${summary[@]}"
  fi
} >> "${GITHUB_STEP_SUMMARY:-/dev/stdout}"
exit "$status"
