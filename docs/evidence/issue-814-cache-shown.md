# The usage page shows what came from the cache

Part of [#814](https://github.com/undergroundrap/hatchling/issues/814), which asks for the rate to be counted and shown.

## What it was

The broker already kept, with each call it counts, the tokens the model's server said it read from its cache: they're what the call's cost is worked out from. Nothing showed them, so whether a chat's prompts were being read from the cache could only be told by opening the files.

## What it is

`read_usage` reports `cached_tokens`, for each day and each model (UI schema v39), and Settings says it under Usage: "2 model calls · 1.2K read (75% from cache) · 300 written" for today, and "50% from cache" beside a model.

- **Nothing is said when nothing came from a cache**, which is also how a server that doesn't say reads: most local ones.
- **It's a share of all that was read**, calls that didn't say included, and it's rounded down.
- **A call's count from the cache is never more than it read**, whatever its server says.

The calls counted over the last seven days show it as soon as this is installed, since each was kept with it.

## What it doesn't do

A run's own record keeps its tokens as before, not its cached ones: each call's is kept where usage is counted.

## The version

`UsageDay` and `UsageModel` are public in `hatchling-core`, so a new field is a breaking change to the crate, and this is the first since 0.10.0: the workspace moves to 0.11.0.

## Tests

- `hatchling-broker`, `what_was_read_from_the_cache_is_reported`: two days, three models, chat completions' words and Anthropic's, a server that doesn't say, and one that says more than it read.
- `hatchling-core`, `usage_is_read_as_counted_days_and_models`: the wire shape, and a report from before reads as none.
- `live-usage.test.mjs`: the words, the rounding, and nothing said when none was.

How both halves were tested: [the order's evidence](issue-814-prompt-order.md#tested).
