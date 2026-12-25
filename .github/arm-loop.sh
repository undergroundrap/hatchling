#!/bin/bash
# On the ARM machine: builds each commit in a folder of its own, then repeats one test on all of them by turns, so a slow
# spell of the machine meets each alike: alone first, then four at a time, as the whole suite runs its tests there.
# <package> <test file> <test name> <rounds> <commit>...
set -u; p=$1 file=$2 name=$3 n=$4; shift 4; at=$PWD; declare -A bin
echo $$ | sudo tee /sys/fs/cgroup/hatchling-ci/runner/cgroup.procs > /dev/null
# <test file> as a:b:c and "beside" for the name: these files whole, by the suite's own runner, each round as the suite runs them.
suite() {
  local x=""; for f in ${file//:/ }; do x="${x:+$x + }binary($f)"; done
  for i in $(seq "$n"); do for c in "$@"; do
    cd "$at/../t-$c" || exit 1; cargo nextest run --workspace --locked --no-fail-fast -E "$x" > /tmp/s 2>&1
    sed 's/\x1b\[[0-9;]*m//g' /tmp/s | grep -E "^ +(FAIL|TIMEOUT|SIG)" | sort -u -k5 | sed "s/^ */-- round $i ${c:0:9} /"; echo "RESULT round $i ${c:0:9}:$(sed 's/\x1b\[[0-9;]*m//g' /tmp/s | grep -E 'Summary' | sed 's/^ *Summary//')"
  done; done; }
for c in "$@"; do
  git fetch -q --depth 1 origin "$c" && git worktree add -q --detach "$at/../t-$c" "$c" || { echo "NO COMMIT $c"; exit 1; }
  cd "$at/../t-$c" && cargo build -q --workspace --locked || { echo "DOESN'T BUILD $c"; exit 1; }
  if [ "$name" = beside ]; then cargo nextest run --workspace --locked --no-run > /tmp/b 2>&1 || { echo "DOESN'T BUILD $c"; tail -20 /tmp/b; exit 1; }; continue; fi
  bin[$c]=$(cargo test -p "$p" --locked --test "$file" --no-run --message-format=json 2> /dev/null | jq -r "select(.target.name==\"$file\" and .executable!=null)|.executable" | tail -1)
  [ -x "${bin[$c]}" ] || { echo "NO TEST PROGRAM $c"; exit 1; }
done
[ "$name" != beside ] || { suite "$@"; exit 0; }
out=$(mktemp -d)
one() { # <where its words go> <commit>: one try, "ok" or its words
  cd "$at/../t-$2/crates/$p" || exit 1
  if timeout 120 "${bin[$2]}" --exact "$name" > "$1" 2>&1 && grep -q "1 passed" "$1"; then echo ok > "$1"; fi
}
for beside in 1 4; do
  for c in "$@"; do mkdir -p "$out/$beside/$c"; done
  for i in $(seq $((n / beside))); do for c in "$@"; do
    for k in $(seq "$beside"); do one "$out/$beside/$c/$i-$k" "$c" & done; wait
  done; done
  for c in "$@"; do
    all=$(find "$out/$beside/$c" -type f | wc -l); no=$(grep -Lx ok "$out/$beside/$c"/* | wc -l)
    grep -Lx ok "$out/$beside/$c"/* | head -2 | while read -r f; do echo "-- $beside at a time, $c"; grep -A4 "panicked at" "$f" | cut -c1-1800; done
    echo "RESULT $beside at a time, ${c:0:9}: $no failed of $all"
  done
done
