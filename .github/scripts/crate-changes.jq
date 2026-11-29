# Compares the `cargo deny list` output of the merge base ($base) and of
# the head ($head). The keys of the output are "NAME VERSION SOURCE".
#
# Prints one JSON object: the notice text, the summary text and the crate
# versions to annotate.

# Gives an object that maps each crate name to the list of its versions.
def by_name: keys | map(split(" ")) | group_by(.[0])
  | map({key: .[0][0], value: map(.[1])}) | from_entries;

def duplicates: map(select(length > 1)) | length;

# Gives the crates that have more versions in $to than in $from. The kind is
# $none when $from has no version, else $some. A plain version update keeps
# the count, so it is not in the list.
def more($from; $to; $none; $some): $to | to_entries | map(
  (($from[.key] // []) | length) as $n | select(.value | length > $n)
  | . + {kind: (if $n == 0 then $none else $some end)});

def versions: if length == 0 then "none" else join(", ") end;

def change($from; $to): if $from == $to then "\($from)" else "\($from) -> \($to)" end;

($base[0] | by_name) as $b
| ($head[0] | by_name) as $h
| more($b; $h; "New crate"; "More versions") as $added
| more($h; $b; "Removed crate"; "Fewer versions") as $removed
| "Crates: \(change($b | length; $h | length)) (\(change($b | duplicates; $h | duplicates)) with multiple versions)" as $counts
| {
    notice: $counts,
    annotations: [$added[] | .key as $name | .kind as $kind
      | (.value - ($b[.key] // []))[] | {name: $name, version: ., kind: $kind}],
    summary: ([
      "## Crates in the release build", "", $counts, "",
      if $added + $removed == [] then "No crate added or removed."
      else
        "| Change | Crate | Versions before | Versions after |", "|---|---|---|---|",
        ($added[] | "| \(.kind) | \(.key) | \(($b[.key] // []) | versions) | \(.value | versions) |"),
        ($removed[] | "| \(.kind) | \(.key) | \(.value | versions) | \(($h[.key] // []) | versions) |")
      end
    ] | join("\n"))
  }
