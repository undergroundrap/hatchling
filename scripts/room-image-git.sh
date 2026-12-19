#!/bin/bash
# git in the agent's Room: before a command that can throw away uncommitted
# changes, it keeps a copy of them (#932). The image puts it ahead of the
# real git on a job's path, so a script or a Makefile that runs `git` gets
# it too. What git starts itself (a hook, an alias, `rebase --exec`) finds
# the real one, and so does /usr/bin/git by its path.
#
# The copy is a commit nothing points to, as `git stash create` makes. git
# shows it nowhere, and its own clean-up takes it after about two weeks.
# .git/hatchling-kept lists each with its time and command. A command is
# never stopped: one whose copy fails runs all the same, and it says so.
real=${HATCHLING_REAL_GIT:-/usr/bin/git}
# New files that come to more than this aren't copied, nor ignored ones.
# Changes to files git tracks are, whatever their size. Removing a worktree
# and updating a submodule aren't watched.
most_kib=${HATCHLING_KEEP_KIB:-65536}

# The options before the command say where the repository is.
args=("$@")
at=()
while (($#)); do
    case $1 in
        -C | -c | --git-dir | --work-tree | --namespace | --config-env)
            at+=("$1" "${2-}")
            shift
            (($#)) && shift
            ;;
        -*)
            at+=("$1")
            shift
            ;;
        *) break ;;
    esac
done

# Whether one of the arguments after the command is $1 or $2.
given() {
    local first=$1 second=$2 word
    shift 3
    for word in "$@"; do [[ $word == "$first" || $word == "$second" ]] && return 0; done
    return 1
}

case ${1-} in
    checkout | restore | reset | clean | switch | rm | checkout-index) ;;
    read-tree) given -u -u "$@" || exec "$real" "${args[@]}" ;;
    merge | rebase | cherry-pick | revert | am)
        given --abort --skip "$@" || exec "$real" "${args[@]}"
        ;;
    stash) [[ ${2-} == drop || ${2-} == clear ]] || exec "$real" "${args[@]}" ;;
    *) exec "$real" "${args[@]}" ;;
esac

top=$("$real" "${at[@]}" rev-parse --show-toplevel 2> /dev/null)
dir=$("$real" "${at[@]}" rev-parse --absolute-git-dir 2> /dev/null)
[[ $top && $dir ]] || exec "$real" "${args[@]}"
# The caller may have given git an index of its own, and a linked worktree's
# list is kept with the repository, not with the worktree.
own_index=$("$real" "${at[@]}" rev-parse --path-format=absolute --git-path index)
log=$("$real" "${at[@]}" rev-parse --path-format=absolute --git-common-dir)/hatchling-kept

command="git $*"
command=${command//[$'\t\n']/ }
command=${command:0:200}
kept='' head='' index=''

say() { printf 'hatchling: %s\n' "$*" >&2; }
note() { printf '%s\t%s\t%s\n' "$(date -u +%FT%TZ)" "$1" "$command" 2> /dev/null >> "$log"; }
here() {
    GIT_INDEX_FILE=${using:-$own_index} GIT_DIR=$dir GIT_WORK_TREE=$top GIT_OPTIONAL_LOCKS=0 \
        "$real" -C "$top" -c core.safecrlf=false "$@"
}
# git with an index of the copy's own, so the real one is never touched.
apart() {
    using=$index GIT_AUTHOR_NAME=hatchling GIT_AUTHOR_EMAIL=hatchling@localhost \
        GIT_COMMITTER_NAME=hatchling GIT_COMMITTER_EMAIL=hatchling@localhost here "$@"
}
# How to reach this repository from anywhere, for a command that's printed.
reach() {
    if [[ ! ${GIT_DIR-}${GIT_WORK_TREE-} && $("$real" -C "$top" rev-parse --absolute-git-dir 2> /dev/null) == "$dir" ]]; then
        printf 'git -C %q' "$top"
    else
        printf 'git --git-dir=%q --work-tree=%q' "$dir" "$top"
    fi
}
# Names for a message: the first few, and how many more.
named() {
    local text
    text=$(printf '%q, ' "${@:1:5}")
    (($# > 5)) && text+="and $(($# - 5)) more, "
    printf '%s' "${text%, }"
}

# Whether this clean takes ignored files too: -x or -X, alone or among others.
takes_ignored() {
    [[ $1 == clean ]] || return 1
    shift
    local word
    for word in "$@"; do
        [[ $word == -- ]] && return 1
        [[ $word == -[!-]* && $word == *[xX]* ]] && return 0
    done
    return 1
}

# The files git doesn't track, with these options, into $1; fails when they
# come to too much to copy.
untracked() {
    local into=$1 kib
    shift
    here ls-files -z --others --exclude-standard "$@" > "$into"
    kib=$(cd "$top" && du -ck --files0-from="$into" 2> /dev/null | tail -n 1 | cut -f 1)
    ((${kib:-0} <= most_kib))
}

# The copy of the index keeps its time. By it git tells which files changed
# too soon after it to be judged by their size and time, and reads those.
fresh() { if [[ -e $own_index ]]; then cp -p -- "$own_index" "$index"; else rm -f -- "$index"; fi; }

keep() {
    local look=(--porcelain --untracked-files=normal) add=(-A) force=() parents=() changed tree staged commit
    takes_ignored "$@" && look+=(--ignored)
    changed=$(here status "${look[@]}") || return 1
    # Nothing uncommitted is the usual case: one look, and no more.
    [[ $changed ]] || return 0

    index=$(mktemp "$dir/hatchling-index.XXXXXX") || return 1
    fresh
    head=$(here rev-parse --verify --quiet HEAD) && parents=(-p "$head")
    # What was staged is kept too. It can't be written out amid a merge.
    staged=$(apart write-tree 2> /dev/null)
    untracked "$index.new" || add=(-u)
    : > "$index.ignored"
    takes_ignored "$@" && untracked "$index.ignored" --ignored && force=(-f)
    # One file git can't add, such as a repository with no commit in it,
    # mustn't cost the copy of the rest.
    if ! apart add --sparse "${add[@]}" "${force[@]}" -- . 2> /dev/null; then
        fresh
        apart add -u -- . 2> /dev/null || return 1
        if [[ ${add[0]} == -A ]]; then
            grep -zv '/$' "$index.new" > "$index.plain"
            apart --literal-pathspecs add --sparse --ignore-errors \
                --pathspec-from-file="$index.plain" --pathspec-file-nul 2> /dev/null
        fi
    fi
    tree=$(apart write-tree) || return 1
    if [[ $staged && $staged != "$tree" ]]; then
        commit=$(apart commit-tree "$staged" "${parents[@]}" -m "What was staged") || return 1
        parents+=(-p "$commit")
    fi
    kept=$(apart commit-tree "$tree" "${parents[@]}" -m "Kept before: $command") || return 1
    # A list that can't be written costs the line, not the copy.
    note "$kept"
    return 0
}

# Says what the command changed or removed that wasn't committed, and what
# of it has no copy. The Room has no /dev/fd, so no <( ): files stand in.
tell() {
    local files=() gone=() name none
    none=$(here hash-object -t tree /dev/null)
    here diff-tree -r -z --name-only --no-renames --diff-filter=d "${head:-$none}" "$kept" | sort -z > "$index.was"
    # A repository inside this one is only pointed to by the copy, so it's
    # not among these.
    apart diff --no-ext-diff --ignore-submodules --name-only -z | sort -z |
        comm -z -12 "$index.was" - > "$index.lost"
    mapfile -d '' -t files < "$index.lost"
    if ((${#files[@]})); then
        say "that changed or removed files with uncommitted changes: $(named "${files[@]}")." \
            "A copy of them as they were is kept. To put one back:" \
            "$(reach) --literal-pathspecs restore --source=${kept:0:12} -- $(printf '%q' "${files[0]}")"
    fi
    apart ls-files -z | sort -z > "$index.held"
    sort -z "$index.new" "$index.ignored" | comm -z -23 - "$index.held" > "$index.unheld"
    while IFS= read -r -d '' name; do
        [[ -e $top/$name || -L $top/$name ]] || gone+=("$name")
    done < "$index.unheld"
    # One git tracks now was written over.
    here ls-files -z | sort -z | comm -z -12 "$index.unheld" - > "$index.taken"
    while IFS= read -r -d '' name; do
        gone+=("$name")
    done < "$index.taken"
    ((${#gone[@]})) && say "that removed or wrote over files no copy was kept of: $(named "${gone[@]}")"
    return 0
}

if [[ $1 == stash ]]; then
    before=$(here stash list --format=%H)
    "$real" "${args[@]}"
    code=$?
    after=$(here stash list --format=%H)
    dropped=()
    while read -r commit; do
        [[ $commit && $'\n'$after$'\n' != *$'\n'$commit$'\n'* ]] || continue
        note "$commit"
        dropped+=("$commit")
    done <<< "$before"
    case ${#dropped[@]} in
        0) ;;
        1) say "that dropped a stash. It's still there for now: $(reach) stash apply $dropped" ;;
        *) say "that dropped ${#dropped[@]} stashes. They're still there for now, listed in $log. The last: $(reach) stash apply $dropped" ;;
    esac
    exit "$code"
fi

trap '[[ $index ]] && rm -f -- "$index" "$index".*' EXIT
keep "$@" || say "couldn't keep a copy of the uncommitted changes first"
"$real" "${args[@]}"
code=$?
[[ $kept ]] && tell
exit "$code"
