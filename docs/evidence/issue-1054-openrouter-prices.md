# A call on OpenRouter is held at its own model's price

[#1054](https://github.com/undergroundrap/hatchling/issues/1054).

## What it was

Hatchling's price list has OpenAI's and Anthropic's models. OpenRouter's others have no price there, and don't say the most they write. A call's real cost is in its reply, and since 0.10.0 OpenRouter is asked for it when a reply ends early. Three cases were left, each counted or held at the dearest price on the list ($60 and $270 a million tokens), and 1,048,576 tokens written, about $283:

- a call the owner stops (its input, at $60 a million: about $3 for 50,000 tokens);
- one whose answer doesn't begin, or takes too long: $283;
- a call under way: held at $283, so under any limit below that a second was refused until the first ended.

## What it is

Before a paid call goes to a model the list doesn't price, OpenRouter is asked what the model costs: `GET /api/v1/models/<model>/endpoints`, which it answers to anyone. The call is held, and counted if it's cut off, at that.

- **Never low.** OpenRouter may send the call on to any of the model's hosts. So each part of the price is the dearest of every host listed, its tiers, its hours and its long-prompt prices, and before any discount. What's read is priced at the dearest way it may be (as input, from the cache, or written to it). What's written is the most the call says it may write, or else the most any host writes, or all it holds when it doesn't say. What was sent is priced at a token for every byte, not for every three: the dearest price made up for an estimate that's short, and a model's own doesn't.
- **Or not at all.** When one host's price doesn't read, is nothing, or is for something not known here, or its model searches the web by itself, there's no price, and the call is held and counted as before. So it is when OpenRouter doesn't answer.
- **Only for calls written as Hatchling's own are.** What the agent writes itself may be charged otherwise, as a PDF is by the page, so it's held and counted as before.
- **The model named is the one billed.** A paid call that names fallback models, a preset or a dearer tier, or uses a tool the provider runs, was already refused. One that chooses who serves it (`provider`) now is too.
- **No key.** It's asked with no credential, by the egress authority, only where the operator allows OpenRouter. A model's id is held to its letters. Four numbers leave the authority.
- **About once in ten minutes** for each model, so a run asks once; or after a minute, when there was no price to be had.

## What to know

- A price that rises counts as it was for up to ten minutes.
- The first call to a model in ten minutes waits for the answer, 10 seconds at most once connected.
- A call stopped as it streams is still counted at what its stream had got to, so thinking the model didn't show isn't seen, as on every provider.
- A whole reply that says neither its cost nor its tokens, and about which OpenRouter can't be asked, is still priced at the dearest.

## Tests

- `prices`: `a_models_price_is_its_dearest_hosts`, `a_price_that_isnt_all_there_is_none`, `a_call_costs_what_the_price_listed_says`.
- `offered_prices`: `a_price_is_asked_once_while_its_fresh`, `the_prices_kept_are_bounded`, `only_a_model_with_no_price_is_asked_about`, `a_price_learned_serves_every_session`.
- `usage`: `a_call_is_held_and_counted_at_the_price_openrouter_lists`.
- `serve`: `a_cheap_call_that_breaks_off_leaves_the_limit`, the issue's own case, under a $1 limit.
- `egress_authority`, `egress_path` and `hatchling-egress`'s `proxy`: the ask itself, what it may name, and that it takes no key.
