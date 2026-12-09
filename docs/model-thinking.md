# Model thinking mode

Hatchling uses an OpenAI-compatible chat-completions API and checks tool
calling before every task. Some endpoints need thinking disabled to return
the required tool call. Choose this explicitly for an endpoint you tested:

```sh
# Set on the broker before starting scheduled runs or subagents:
export HATCHLING_SCHEDULER_MODEL_REASONING=disabled
# For an agent process you run directly:
export HATCHLING_MODEL_REASONING=disabled
```

Both settings accept exactly `provider-default`, `disabled`, or an effort:
`minimal`, `low`, `medium`, `high`, `xhigh` or `max`. Unset means
`provider-default`: Hatchling adds no reasoning parameter and the endpoint
chooses its behavior. Invalid values fail during configuration parsing,
even when scheduling is off. Help lists these settings from the declarations
the configuration readers use.

`disabled` adds only `"reasoning":{"enabled":false,"effort":"none"}` to
capability probes and task requests: the two names an endpoint may know
"off" by, in the one field. OpenRouter documents `effort` and takes
`enabled`; Ollama's OpenAI-style endpoint heeds only `effort`. An endpoint
that does not support this extension may refuse it. There is no model
substitution. Text-only or malformed capability replies still stop the
task. Hatchling does not replay provider-specific reasoning history.

## Choosing how hard the model thinks

The owner can choose it too, without a file or a restart (WO-063): in Settings, under Model, **How hard it thinks**, or the local API's `set_model_reasoning`. The control offers the model's default, off, and each level, says which one Hatchling is set up with, and offers to go back to it. A choice is kept for the server and model it was made for, and used over the operator's setting for that model alone, from the next run on. Choosing none goes back to the operator's.

An effort asks the model to think more or less (#877): every request, the
capability probe's too, carries `"reasoning":{"effort":"<level>"}`.
OpenRouter documents these levels, and maps one a model doesn't take to the
nearest it does. Its thinking budget is a share of the request's output
limit (about 80% at `high`, 20% at `low`), and Hatchling sets no limit of
its own on a hosted model's requests. Use `high` or `xhigh` for a hosted
model on work that rewards thinking, `low` or `minimal` where speed matters
more.

A local model may not heed the levels at all. `gemma4:12b` on Ollama 0.40.13
thought about as much at `low` as at `high`, and only `none`, thinking off,
changed it (2026-11-30). Check yours before relying on a level.

**A server that won't take something in a request refuses it** (400 or 422), and Hatchling doesn't send it again without it: the run ends, and the chat says the server refused the request (WO-063). Most often that's how hard the model was asked to think (Claude, for one, refuses `disabled`), so it says to choose Default for the model in Settings, or change `HATCHLING_SCHEDULER_MODEL_REASONING` (`HATCHLING_SCHEDULER_MODEL_OTHER_REASONING` for the second server). Other refusals happen too, such as a prompt past the server's real window: the server's reply is in the run's trace, under What the model saw, while traces are kept ([reading a trace](model-trace.md)), and `sudo hatchling-broker doctor` checks the setup.

An effort you chose is never turned off by Hatchling: the fallback below
applies only to `provider-default`. A reply that is all thinking is then
asked again as you set it, and if every try is, the chat says the model
thought and gave no answer.

## When a model's answer goes into its thinking

Some thinking models, on some servers, now and then put their whole
answer where their thinking goes and leave the answer itself empty.
`qwen3.5:9b` on Ollama did it on every answer that followed a tool's
result, on the machine it was measured on (2026-11, Ollama 0.40.13). The
chat used to say the model "answered with nothing".

Hatchling doesn't take a model's thinking for its answer. When a task
reply has thinking and nothing else, no text and no tool call, it asks
the same thing again with thinking off, and keeps thinking off for the
rest of that run. The next run starts as you set it. This happens only
with `provider-default`: with `disabled`, thinking is off from the first
request and there is nothing left to turn off.

The answer it gives then was written without thinking, and may be weaker.
The chat says so on the line under it: "Written with thinking off" (#876).
The broker counts it from the requests it forwards, so it's said whatever
the agent claims, and never for your own setting.

If the model's server refuses a request with thinking off, thinking is
left as it was for the rest of the run, and the chat says the model
thought about its answer and gave none. The same is said when the server
takes the request and the model only thinks all the same. The capability
probe never changes the mode.

To save the one request each run spends finding this out, set `disabled`
for a model that does it.

Scheduled runs and children receive the broker setting. The child-spawn
API has no thinking-mode override. This configures the ordinary client;
it is not broker enforcement against arbitrary requests from a hostile
cell. Destination grants, verified TLS, surrogate authentication and
redaction continue to apply independently.

The hosted-model guide in [WO-001](workorders/workorder-001-help-and-tested-quickstart.md)
will use this setting for the specific tested Nemotron example. Other models
may work with the provider default. This option does not require a paid plan
or another API key.

## When a model thinks without end

A thinking model can think in a loop and never answer. `gemma4:12b` on
Ollama did twice in one afternoon (2026-11-30): over four minutes each,
writing about 90 tokens a second, until the owner stopped it ([#872](https://github.com/undergroundrap/hatchling/issues/872)).

So every request to a local model, the capability probe's too, carries
`max_tokens`: the most the model may write in that call, its thinking
counted. It's the room each request keeps for the answer, an eighth of
the declared window, and never more than 16,384 tokens; without a
declared window, 8,192. That ends such a call in about a minute and a
half on that model, and an ordinary answer, thinking included, was under
2,000 tokens.

A hosted model's requests carry no bound of Hatchling's: its provider
keeps its own limits. On OpenRouter, a model's thinking effort is a share
of the request's `max_tokens` (`high` about 80%, `low` about 20%), so a
bound there would cut how much it thinks.

A call that reaches the bound ends cut off. If the model was still
thinking, and had said nothing yet, it ran on. Running on is most often
one try's luck, so it's asked again, thinking as you set it, among the
same tries as any stray reply. It's never asked with thinking off: an
answer the model didn't think about is likely wrong, and no answer is
better than that. If every try runs on, the chat says the model thought
about its answer and gave none, and you can ask again. Unlike a reply
that is all thinking, running on changes nothing for the run's next
request.

If the model had started its answer or a tool call when it was cut off,
the chat says it ran out of room, as when its window fills.

A server that won't take `max_tokens` refuses the request (400 or 422).
The capability probe is then asked again without forcing a tool call
(#1100), then without `max_tokens`, forced again, then without both, and
if the server takes it without `max_tokens`, no request of that run
carries the bound.

## The capability probe, once a day

Before a task, a run checks that its model calls tools: one short
request offering a single tool, with a call required (asked again
without that if its server won't take it). A model that
answers in text can't drive the agent, so its run stops there and the
chat says so.

The broker remembers a model that passed, by its server, its name and
its thinking setting, for a day at most (WO-061). The next runs of that
model don't ask again, and ask with or without `max_tokens` as the probe
that passed did. That saves a model call, about 3 seconds on a local
model, on every run.

- **The broker's own record.** A pass is noted only from the probe the
  broker forwarded and the model's reply calling the probe tool, never
  from anything the agent says.
- **Asked again** after a broker restart, after a day, when you switch
  the model, its server or its thinking setting, and after a run that
  failed because the model didn't call tools, misused them, or said
  nothing.
