# Compares the `cargo deny list` output of the merge base ($base) and of
# the head ($head). The keys of the output are "NAME VERSION SOURCE".
# $base_ncp and $head_ncp hold one "NAME VERSION" line for each direct
# dependency of ncp.
#
# Prints one JSON object: the notice text and one item for each crate to
# report. The script adds a line for each version of the item, with the
# crates that use it.

# Gives an object that maps each crate name to the list of its versions,
# with the oldest version first.
def by_name: keys | map(split(" ")) | group_by(.[0])
  | map({key: .[0][0], value: map(.[1]) | sort_by(split(".") | map(tonumber? // .))}) | from_entries;

def duplicates: map(select(length > 1)) | length;

# Gives the names of the crates that have more versions in $to than in
# $from. A plain version update keeps the count, so it is not in the list.
def grown($from; $to): $to | to_entries
  | map(select((.value | length) > (($from[.key] // []) | length)) | .key);

# Gives "a", "a and b" or "a, b and c".
def and_list: if length < 2 then join("") else (.[:-1] | join(", ")) + " and " + .[-1] end;

($base[0] | by_name) as $b
| ($head[0] | by_name) as $h
| ($b | duplicates) as $before
| ($h | duplicates) as $after
| ($base_ncp | split("\n") - [""] | map(split(" "))) as $bd
| ($head_ncp | split("\n") - [""] | map(split(" "))) as $hd
| [grown($b; $h)[] as $name | ($b[$name] // []) as $old | $h[$name] as $new
    | {level: "warning", name: $name, versions: $new, anchor: "lock \(($new - $old)[0])",
       header: (if $old == [] then "The update adds the crate \($name):"
         else "The update increases the versions of \($name) from \($old | length) to \($new | length):" end)}] as $up
# A direct dependency of ncp that moves to a new version, while another
# crate still uses the old version. The update then keeps the old version.
| [($bd - $hd)[] as [$name, $old]
    | ($hd | map(select(.[0] == $name)) | .[0][1]) as $new
    | select($new != null and (($h[$name] // []) | index($old)) != null)
    | select(($up | map(.name) | index($name)) == null)
    | {level: "warning", name: $name, versions: $h[$name], anchor: "manifest",
       header: "The update keeps \($h[$name] | length) versions of \($name):"}] as $kept
| [grown($h; $b)[] as $name | $b[$name] as $old | ($h[$name] // []) as $new
    | {level: "notice", name: $name, versions: $new, anchor: "none",
       header: (if $new == [] then "The update removes the crate \($name) \($old | and_list)."
         else "The update decreases the versions of \($name) from \($old | length) to \($new | length):" end)}] as $down
| {
    notice: "Crates with multiple versions: \(if $before == $after then "\($after) (no change)" else "\($before) to \($after)" end)",
    items: ($up + $kept + $down)
  }
