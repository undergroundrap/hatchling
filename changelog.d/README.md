# Changelog entries

Each pull request with a user-visible change writes its changelog entry here,
as a file of its own, instead of editing `CHANGELOG.md`. No two pull requests
then touch the same lines, so they don't conflict (#879).

**Name:** `<added|changed|fixed>-<number>.md`. The number is the issue the
pull request closes or is part of, or the pull request's own. For a second
entry for the same one, add words: `fixed-872-quiet.md`.

**Content:** the lines as they'll read under that heading in `CHANGELOG.md`,
written as every entry is ([MAINTAINING.md](../MAINTAINING.md#changelog)):
what the user saw before and sees now, naming the work order when there is
one, and `**Breaking for <crate>:**` when it's breaking. For example,
`fixed-878.md`:

```markdown
- **An answer cut short by room, time or tokens no longer says the agent ran out of steps** ([#878](https://github.com/undergroundrap/hatchling/issues/878)). …
```

**At a release**, `python3 scripts/changelog-gather.py` moves every entry into
`CHANGELOG.md`'s Unreleased section, at the top of its heading, newest first,
and deletes the files ([docs/releasing.md](../docs/releasing.md#cutting-a-release)).
`scripts/release-notes.sh` refuses a release while one is left here.
