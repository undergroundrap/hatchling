# Using a hosted model

Hatchling uses an OpenAI-compatible chat-completions API through the broker.
The model must support function calling: the agent checks that capability
before asking its task, with one short call that offers one tool and asks for
a call to it (`tool_choice: "required"`). A server that refuses that call as
written (HTTP 400 or 422) is asked again without forcing the tool call, which
no task call sends anyway (#1100); then without `max_tokens`, where the agent
sends it, forced again; then without both. Unforced, the check still passes
only on a call to its tool. The agent currently sends
`model`, `messages` and `tools`, plus `reasoning` when thinking is turned off,
and to OpenRouter a tool-call turn's `reasoning_details`, where they can go
back ([model thinking mode](model-thinking.md)); it does not send `response_format`.

**Streaming (WO-064).** The agent asks for each task call's reply as a
stream (`"stream": true`, with `stream_options: {"include_usage": true}`), and
puts it back together before reading it. A hosted call does, and so does a
call to a server on this machine while it carries `max_tokens`. The
capability probe is one short call, and is sent whole. Measured on one hosted
model through OpenRouter, the first byte of a streamed reply came in 0.5 to
0.9 s, against 20 to 378 s for the same call sent whole, which showed
nothing until it ended.

While a streamed reply comes in, the egress proxy counts its events, and the chat's token count and its minute without
a reply follow them (UI v31):
a long answer shows a count that moves, and a quiet model is one that has
sent nothing. The count is a number the proxy makes without reading the
events; the agent still gets the whole reply, scrubbed, when it ends.

- A server that won't take a request asking for a stream (HTTP 400 or 422) is
  asked again without one. If that is answered, it isn't asked for a stream
  again while the agent runs; if it's refused too, the refusal was of
  something else in the request (a context too long, say), and the next
  request still asks for a stream. So such a refusal costs two calls each
  time. A server that ignores `stream` and answers whole is read as before.
- An error the provider sends partway through a stream keeps its class: a
  400 or 422 is a request refused as written, a 401 to 403 a key refused,
  as when the same status comes at once.
- A streamed reply repeats its envelope in every event: about 200 bytes a
  token from a local server, and 55 to 101 from the hosted model measured,
  against 2 to 4 sent whole. So the egress proxy holds an event stream that
  answers a `POST` to a bound of its own:
  - from a server on this machine, 6.25 MiB: the most a bounded call may
    write (16,384 tokens) at 200 bytes a token, twice over;
  - over HTTPS, a hosted model's, 16 MiB. A hosted call carries no
    `max_tokens`, so this stands for 131,072 tokens at 128 bytes a token.

  Any other answer stays within 1 MiB. A reply past its bound fails the
  call, as one past 1 MiB always has.
- An error the provider sends as an event, after part of the reply (as
  OpenRouter does when its upstream fails mid-answer), is asked again as a
  server's failure (5xx) is, among the same three tries. One whose `code`
  says the request was refused (a 4xx) isn't, unless it's a 429.
- When the provider has too many requests (429), Hatchling waits and asks
  again, up to seven times: 2 seconds the first time and up to a minute later,
  about three minutes in all. If the provider's `Retry-After` says to wait
  longer, up to two minutes, it waits that long. One that comes as an event,
  after the answer began, is waited for twice at most, as each such call may be
  billed. Nothing is waited for in the last 30 seconds of a run's time, nor is
  a longer `Retry-After`, or an OpenAI account that's out of credit. While it
  waits, the chat says the model is busy (not for one that comes as an event).
  If the provider still can't take it, the run ends, and the chat says so.
- A stream that ends with neither `[DONE]` nor a finish reason was cut off on
  its way, and is a bad reply, not a short answer.
- Its usage is read from the stream's last event. A stream that leaves a count
  out is counted from what was sent: its request at a token for every three
  bytes, and its events, at least a token each. Leaving usage out doesn't
  step around your usage limits. A hosted event carries 3 to 11 tokens, so
  that count is low for a hosted stream; OpenRouter sent usage in every
  stream measured.
- An upstream that echoes its credential in a form the agent would put
  back together is caught too: split across a stream's events so that no
  event holds it whole, written in JSON escapes, inside a tool call's
  arguments (which the agent decodes again), or in an error sent
  mid-stream. The egress authority reads the reply with the agent's own
  code, decodes its strings and keys as the agent does, and refuses it if
  they say the credential. It reads one reply at a time: an upstream that
  splits the credential across two replies is beyond it.

Follow the README's build/install and root configuration steps, or
[install it as a service](install.md). The endpoint is the API base URL, before
`/chat/completions`; allowlist entries and grants use exactly `host:port`.
Hosted destinations use HTTPS. `local:localhost:PORT` is credentialed local HTTP;
`local-keyless:` is the explicit choice for a local server needing no key.

## The quick way, on a service install

**Installing with a hosted model, and none on this machine** (no GPU needed): `sh get-hatchling.sh --hosted openrouter`, `--hosted openai` or `--hosted anthropic`, or from a clone, `sudo scripts/install.sh --from release --hosted <provider>` ([install](install.md#quick-install)). Windows Setup offers the same four as one choice, a model on this PC, OpenRouter, OpenAI or Anthropic, and its next page sets more up beside it. Each asks for the key at the same prompt as below, in your own terminal, and sets up what the same `use-hosted` does, the spend limit OpenAI's and Anthropic's set included. `--add` sets more up beside it, to switch to in the app: `--hosted openrouter --add openai,anthropic` asks for each key in turn, at its own prompt, in a terminal. Piped, the input is the first provider's key alone: one added needs its key in the vault already, or is set up after, its key piped to `sudo hatchling-broker use-hosted <provider> --add`. `get-hatchling.sh` ends by naming that command for each provider not set up, and the app's Settings has them to copy. What follows switches an install you already have.

Installed as a service ([install](install.md)), you don't have to pick between a local model and a hosted one: set both up, and switch whenever the work calls for it. Your conversation, memory and schedules stay with Hatchling either way. One command switches to a hosted model: the model, its server, its window, thinking, and the egress that reaches it, all together. It asks for the server's key at its prompt when the vault doesn't hold one yet (a key typed, piped or pasted, never an argument), backs up the settings, and restarts the broker:

```bash
sudo hatchling-broker use-hosted openrouter
```

That's OpenRouter's free `nvidia/nemotron-3-ultra-550b-a55b:free`, with its 1,000,000-token window and thinking off. Another of its models is `--model <id>` (add `--window <tokens>` to see the context meter against it); another provider is `--endpoint https://<host>/<path> --model <id>`. A key not given stops it before anything changes.

**OpenAI's or Anthropic's own API**, with a key from them:

```bash
sudo hatchling-broker use-hosted openai
sudo hatchling-broker use-hosted anthropic
```

- **`openai`** is OpenAI's `gpt-6.2-astra`, through its Responses API, with a 272,000-token window. The model takes 922,000 tokens in, but a call that sends more than 272,000 costs twice as much for what it sends and half as much again for what it writes, so the window stops there. `--window <tokens>` gives it more.
- **`anthropic`** is Anthropic's `claude-opus-5-5`, through its Messages API, with its 1,000,000-token window.

Each is the model its maker's documentation says to start with (2026-12-05). `--model <id>` uses another of theirs, and `--window <tokens>` gives that one's window. Thinking stays on. `--thinking off` turns it off only for a model that allows it: neither default model does, and a call to one that doesn't is refused by its API. Each switch grants egress to its own host alone, and seals the key for that host.

Every call is paid. If no spend limit is set, the switch sets one of $100 a month ([A spend limit](#a-spend-limit)); a limit you set stays as it is. The switch also says what one chat run could cost at the model's standard price. A chat run's calls stop once they've sent 2,000,000 tokens, one read from the cache counted at its price ([A run's token budget](#a-runs-token-budget)), and the call that passes that finishes. So what a run sends counts as at most that and one window more, and costs at most what that many would. At the prices of 2026-12-04, that's at most $24 on `claude-opus-5-5` (3,000,000 tokens) and $22.72 on `gpt-6.2-astra` (2,272,000, its window held at 272,000), plus what it writes, at $20 and $40 a million. A chat run's calls ask for the standard tier by name, so an account set to a faster, dearer tier by default doesn't change that ([What a paid call may ask for](#what-a-paid-call-may-ask-for)). A switch by `--endpoint` to OpenAI's or Anthropic's API, or to a model OpenRouter charges for, sets the limit too. The limit needs somewhere to count what calls cost, beside the scheduler's store (`HATCHLING_SCHEDULER_DIR`, an absolute path). With none, the switch is refused before it asks for the key, and nothing changes. When the limit can't be set, the settings aren't changed.

**Who sees what you send.** Direct to OpenAI or Anthropic, your prompts go to that company and no one else, under its API's data terms, with the key you got from it. Through OpenRouter, OpenRouter sees each prompt too and passes it on to the provider. With your own provider key on OpenRouter (its BYOK), the provider charges that key, and one OpenRouter key reaches many providers. Either is a fair choice; direct is one party fewer.

**From Windows, with Hatchling in WSL2**, give it the key from the clipboard: open PowerShell yourself, paste this command and don't press Enter yet, copy the key from your provider's page, then press Enter.

```powershell
(Get-Clipboard -Raw).Trim() | wsl -d <distro> -- sudo hatchling-broker use-hosted openrouter; Set-Clipboard -Value ' '
```

Back to the model on your own machine:

```bash
sudo hatchling-broker use-local --model qwen3.5:9b
```

It checks the local server has the model first. The old server stays allowed and set up either way, so after the first switch you needn't run a command again: switch in the app, under **Settings → General → Model**, which asks before your words go to a hosted server. Those are your next messages, the conversation so far and what Hatchling remembers, which every answer is made from. Starting a new conversation before you switch keeps the old one out of them. The memory loop runs on whichever server is in use, and sends a hosted one only the messages you sent to that server ([#806](https://github.com/undergroundrap/hatchling/issues/806)): the others wait, and the Memory page says how many. You can let it send that server all of them, there. A model you chose in the app's Settings was one on the old server, so it's forgotten.

A switch takes effect at the next run, and a run that's started keeps the model it started with. Each run reaches only its own model's server: the other's host is taken out of what it may reach, and so is the key sealed for it, even when the old server stays allowed.

### More than two servers

The service's settings hold two servers: the one in use (`HATCHLING_SCHEDULER_MODEL_*`) and the one switched from (`HATCHLING_SCHEDULER_MODEL_OTHER_*`). Any number more are files, one each, in a directory the setting `HATCHLING_SCHEDULER_MODEL_SERVERS` names, say `/etc/hatchling/models`. Each is `<name>.json`, named in lower-case letters, digits and inner dashes (not `first` or `other`, the settings' own two).

One command sets one up, and changes nothing else: the model in use stays as it is.

```bash
sudo hatchling-broker use-hosted anthropic --add                    # anthropic.json
sudo hatchling-broker use-local --model qwen3.5:9b --add            # local.json
sudo hatchling-broker use-hosted --endpoint https://<host>/v1 --model <id> --add --name <name>
```

Each writes the file, named for the provider unless `--name` names it, in the directory the setting names, or in `/etc/hatchling/models`, which it then names. It asks for the key at its prompt when the vault holds none, sets a spend limit for a paid model when none is set, and lets egress reach the host, as a switch would. Then every file in the directory must load as the broker will read it, or the new one is taken back out and the settings aren't changed. A server set up already, in use, switched from, or in the directory under another name, is said so, and nothing changes; one set up again under its own name has its file replaced. The directory, and the one holding it, where the file is written first, must be the operator's alone, as the broker checks them, and every file there readable by all. By hand, a file is:


```json
{"version": 1, "endpoint": "https://api.anthropic.com/v1", "model": "claude-opus-5-5", "api": "messages", "context_window": 1000000}
```

`endpoint` and `model` are needed. `api` is `chat-completions` (the default), `messages` or `responses`; `reasoning` is as `HATCHLING_SCHEDULER_MODEL_REASONING` takes it; `context_window` is at least 8192. A file names no key: the vault keeps each server's key under its host, as `secret add --for <host:port>` puts it there, and egress must allow and grant the host, for runs and the chat (`hatchling-broker doctor` says so when it doesn't). Only the operator may set one up: the directory and each file must be root's, readable by all (each of the service's processes reads them, under its own user) and writable by no one else, say `0755` and `0644`. Every file in the directory must be a server, so keep editors' backups elsewhere. They're read when the service starts, so restart it after a change; a file that's wrong stops the start, naming the file and the field.

The owner switches between them all in Settings, under General, Model, which lists every server set up and asks before a switch sends their words somewhere new. Or from a terminal, as themselves:

```bash
hatchling-broker models                 # every server, by name, the one in use marked
hatchling-broker models use anthropic   # says where your words would go; type yes
```

`use` switches from your next message, and `first` goes back to the server Hatchling was installed with. A server the operator moved after you were shown it isn't switched to: list them again, and look before you switch.

Each run reaches only its own model's server, of all of them.

## OpenRouter example, by hand

A hosted model gives the agent far more room than a local one: this one's window is 1,000,000 tokens, against the 32,768 a local install gets. Use an OpenRouter key with a $0 credit limit for the free-model check. You
enter it at a prompt that doesn't show it, or pipe it in from a password
manager. Use the exact model, rather than an automatic router:

```bash
export HATCHLING_SCHEDULER_MODEL_ENDPOINT=https://openrouter.ai/api/v1
export HATCHLING_SCHEDULER_MODEL_NAME=nvidia/nemotron-3-ultra-550b-a55b:free
export HATCHLING_SCHEDULER_MODEL_REASONING=disabled
# The model's context window, as its provider lists it: the chat's context
# meter measures each answer against it.
export HATCHLING_SCHEDULER_MODEL_CONTEXT_WINDOW=1000000
export HATCHLING_EGRESS_ALLOWLIST=openrouter.ai:443
export HATCHLING_EGRESS_GRANTS=openrouter.ai:443
export HATCHLING_API_GRANTS=egress:openrouter.ai:443,channel-send:local
```

This model needs thinking turned off: with it on, the free endpoint sometimes
answers the capability check in text, and the agent refuses to start the task.
Other models may work with the provider's default. A free endpoint can still
fail now and then; if `first-run.py` reports no answer within five minutes,
check the broker's log and run it again.

The broker reads a hosted API's key from its vault, under a name it makes from
the destination. `hatchling-broker secret add --for` makes the same name
(`egress-openrouter-ai-443` here). It reads the key at a prompt that shows
a `*` for each character, never the character itself, or from a pipe, and
seals it at once. A paste shows its stars as it lands, so you can see it went
in before you press Enter; Backspace and Ctrl-U take characters back, and
Ctrl-C cancels. It says how many characters it read (`Read 73 characters.`):
an OpenRouter key is over 70, so a count far off is a paste that went wrong,
seen without the key being shown. Line breaks at the end of a paste are dropped;
one in the middle is refused. Wait for the prompt before you paste: what's
typed before it appears is shown, as at any prompt (`sudo`'s too), since the
terminal echoes it before Hatchling can hold it back. The key is never in a
file, an argument, the environment or your shell's history:

```bash
hatchling-broker migrate-vault
hatchling-broker secret add --for openrouter.ai:443
hatchling-broker &
sudo -u "#$SUDO_UID" python3 docs/examples/first-run.py "$HATCHLING_API_SOCKET"
```

The first output is a schedule acknowledgment. Success is the later `agent:`
answer. The cell asks the broker for a destination-bound surrogate; the broker
checks the grant, replaces it with the vault credential, and supplies the
Authorization header over verified TLS. The agent receives no provider key.
The egress grant is all it needs: no cell can read a vault secret.

**From Windows, with Hatchling in WSL2**, let the command take the key from the clipboard, so you type nothing and nothing shows. Open PowerShell yourself (not a terminal an AI agent opens for you: see [testing with an agent](testing-with-an-agent.md)), paste this command and **don't press Enter yet**. Copy the key from your provider's page, then press Enter:

```powershell
(Get-Clipboard -Raw).Trim() | wsl -d <distro> -- sudo hatchling-broker secret add --for openrouter.ai:443; Set-Clipboard -Value ' '
```

It reads the clipboard only when it runs, trims the stray spaces and line breaks a copy can carry, hands the key to Hatchling through a pipe, and then clears the clipboard, whether or not the key went in. It should say how many characters it read, then `Sealed egress-openrouter-ai-443 in the vault.` If you use Windows' clipboard history (Win+V), delete the key's entry there too: it keeps its own copy, which a command can't clear on its own.

A broker that's running uses the key from its next request: there's no need
to stop it. To change the key, add `--replace`; without it, `secret add`
refuses a name that's already in the vault, before it asks for anything.
Keep the vault's master key as well as its sealed files (and its `.store-key`)
when backing it up.

**Installed as a service,** set the model in `/etc/hatchling/hatchling.env`
(the endpoint, the name, the allowlist entry and the grants above), then add
the key with `sudo`: the command takes the service's settings.

```bash
sudo hatchling-broker secret add --for openrouter.ai:443
```

Then restart Hatchling, as it reads that file only when it starts:

```bash
sudo systemctl restart hatchling
```

To change only the key later, `secret add --replace` is enough: it needs no
restart.

**When the server answers, and not with its model,** a run that ends for it says so in the chat (#1276). "Not found" (HTTP 404) most often means that the server doesn't have the model you chose, or not for your account, so it says to choose another. An error of the server's own is said as that, and to try again in a while: HTTP 500 to 599, or an error that came with HTTP 200 in place of the answer, as services that pass calls on to others may send it. Of those, one that says 404 or `not_found_error` is "not found" too, and one about a limit, the key or your credit isn't said to be the server's own. Hatchling goes by the reply it got itself, and doesn't show the server's own words there. When no answer came at all, it says to check that the server is running. It may say that too when a limit, a refused key or used-up credit came with HTTP 200.

**When the server turns the request away** (HTTP 401, 402 or 403), the run ends and the chat says so (#926). The key may be wrong, out of credit, or over a spending limit you set with the provider, or the provider refused the request itself, for its region or its content. The server's reply, in the run's trace under What the model saw, says which; the chat never shows the key, or the account in the reply. If it's the key, give Hatchling a new one with `--replace`, as above. A server on this machine gets no key from Hatchling (a `local-keyless:` destination), so one that asks for a key needs its own check turned off.

**While the key is refused, nothing that needs the model runs without you** (#1444). A script you approved needs none, and still runs. A run of its own would only be refused again, so schedules, what starts on an event and Hatchling's background work wait with that model on that server, still due. A run refused at its first call waits too, still due when it was, and doesn't count as a try or a failure. A one-time schedule that waits like this isn't lost if you pause meanwhile: it still runs after you resume. Hatchling tells you once in the chat, with the provider's name and since when, and once when it's over: at once after you change the key or the model, and otherwise ten minutes after a call is answered, if none is refused again by then. What waited doesn't wait for that message. It starts, once each:

- when a chat message is answered, which you can try at any time;
- when you give it a new key for a model's server with `secret add --replace`, or choose another model or server;
- when one of the runs that wait gets through: one is tried an hour, so a limit you raised at the provider is noticed.

A provider can also refuse what a request says, with the same status (HTTP 403). That isn't the key, and nothing waits for it. Nor is a refusal after the run has had an answer: it may be of that one call, too large for the credit that's left, say. That run fails and you're told, as with any failure.

**When only one run is too large for the credit that's left,** and it's refused at its first call (HTTP 402), Hatchling can't tell that from a key with none left. The rest waits with it. Each hour it tries another of those that wait, so the large one doesn't take every try. When one gets through, what waited starts, the large one too. It's refused again and the rest waits again, and you aren't told each time: refused within ten minutes of the call that got through, it's the refusal you know of. A large one that's next due later than that is a new refusal, so you may see both messages each time it runs. That goes on until you add credit or raise the limit, or make that schedule's task smaller or cancel it.

Hatchling keeps none of this across a restart. Every schedule that's due starts then, and if the key is still refused, those runs wait again and Hatchling tells you again, with the time since the restart. If the key works by then, it doesn't say that it's over. An event that was waiting to start something is lost.

**While a model's calls are used up, what runs without you waits until its provider takes more** (#1444). Providers limit how many calls you can make, and a day's limit is one of them. When a call is turned away as one too many (HTTP 429) and the provider says when to come back, Hatchling waits for that time with the same things as for a refused key: schedules, what starts on an event and its background work, with that model on that server. A script you approved needs no model, and still runs.

- **Which times count:** more than two minutes away, and at most a day (and ten minutes more, for a computer whose clock is a little behind). If two answers give two times, the later one counts. A run waits a shorter one out itself. At a longer one it doesn't ask again, since each call could count against the same limit: it ends at the first. Hatchling reads the time from the answer's headers: `Retry-After`, in seconds or as a date; else `X-RateLimit-Reset` where `X-RateLimit-Remaining` is 0, as OpenRouter sends them; else Anthropic's `anthropic-ratelimit-…-reset` where the matching `-remaining` is 0. When the provider gives no time, a run asks again for about three minutes and then fails, and nothing waits. When it says that the account is out of credit (OpenAI's `insufficient_quota`), the run fails at once, and nothing waits.
- **What becomes of the run:** if none of its calls was answered and it did nothing, it's still due when it was, and doesn't count as a try or a failure. If it had an answer already, it ends as any failed run does, and the rest waits.
- **When only one run is turned away each time,** because its request alone is larger than the limit allows, Hatchling can't tell that from calls that are used up, and the rest waits with it. So the same run isn't put back for ever. Once it was put back three times in a row, its next start is its last try, but not before an hour after the first time: until then it's put back as before. If it's turned away on that too, it has failed, and the rest doesn't wait for that. Of a schedule, or of what starts on an event, the chat says how often it was tried, and what can help: a smaller task, another time of day, or another model, which you can choose in Settings. When Hatchling's work on your memory fails like this, it isn't told in the chat. A one-time schedule isn't tried again after that. One that runs again and again starts at its next time as always, and that start is a last try too: turned away until a time more than two minutes off, it fails at once, and the rest doesn't wait for it. That goes on until one of its runs gets an answer. Meanwhile you're told of it once a day at most. The Schedule page keeps the last one you were told of, or that couldn't be told, in place of the one before. One left out of the chat because you were told that day isn't kept, and only counts under What happened, on the Notifications page. Sometimes a run starts early, because a chat message was answered, and is turned away again before the time the provider gave. It's put back then too, and that isn't one of the three. All of this begins anew when you change a key, the model or its server, and after a restart. A schedule that failed like this is also counted anew once you change it. So on a computer that's off every night, Hatchling may never find out that a daily run is too large. With a limit for each day, the first time it's turned away holds everything until the limit starts over, and by then the computer was off and the count is gone. The rest can wait with it like that every day. What helps then is another model, or a smaller task.
- **What you're told:** a chat message that gets no answer for it says until when, and that you can choose another model. If the provider has said since that the account is out of credit, the chat gives no time, because credit doesn't come back by itself. Once something has waited, the chat says which model at which provider takes no more calls, and until when. It says so once, and once more when it's over: when no call has been turned away for ten minutes, and an hour after it last told you at the earliest. A limit that's met again before that is the one you know of, so you aren't told of it anew each time. You're told a new time only when it's more than an hour later than the one you were told, and at most once an hour. After you change the key or the model, or this computer's clock was set back by more than two minutes, it says at once that it's over. What waited doesn't wait for that message. If nothing had to wait, you aren't told.
- **When it's over:** at the time the provider gave. Sooner when a chat message is answered, which you can try at any time, or when you give Hatchling a new key, or choose another model or server. Also when this computer's clock is set back by more than two minutes, because the time was by the clock before. Nothing is tried in between, as with a refused key, because a call that's turned away can count against the same limit.

If the key is refused after that, the key goes first: Hatchling tells you about it, and tries once an hour. The other way round, a call that's turned away until a time shows that the provider takes the key again, so Hatchling tells you about the calls alone. After a restart Hatchling doesn't know that the calls are used up, so what's due starts, and the first run that's turned away tells it again.

**OpenRouter lists the calls as Hatchling's** (#974). Each model call to
`openrouter.ai` carries two headers that name the app it comes from, as
OpenRouter's [app attribution](https://openrouter.ai/docs/app-attribution)
asks: `HTTP-Referer: https://github.com/undergroundrap/hatchling` and
`X-OpenRouter-Title: Hatchling`. Your OpenRouter activity then shows Hatchling
instead of an unknown app. The app is public there: it has an app page, and a
place in OpenRouter's rankings with the total usage of every install. The
values are the same for every install, and say nothing of you, your install or
the task. A model call to another provider, or to a server on this machine,
carries neither, and nor does anything else the agent fetches from OpenRouter.

**OpenRouter is asked to keep a run on one server** (#1049). It may have several
to choose from for one model, and one's prompt cache is no use on another. So
each of a run's calls for its task names the same session (`session_id`, random
and new for each run), and OpenRouter tries to keep them on the server that
answered first. It does so only where reading from the cache is cheaper, and not
where you've set an order of providers. If the first server is a dearer one, the
run tends to stay on it until it ends. No other provider is sent a session.

For another compatible provider, replace the base URL, model and destination
together, and give `secret add --for` the new destination. OpenRouter is an example, not a runtime
dependency. See its [model page](https://openrouter.ai/nvidia/nemotron-3-ultra-550b-a55b:free)
and [API documentation](https://openrouter.ai/docs/api/reference/overview).

## Anthropic's API, by hand

Hatchling speaks Anthropic's Messages API as well as chat completions (WO-066). `HATCHLING_SCHEDULER_MODEL_API` says which one the model's server speaks, and `HATCHLING_SCHEDULER_MODEL_OTHER_API` the second server's. Unset is `chat-completions`, which OpenRouter and servers on this machine speak. OpenAI's own endpoint takes `responses` (below):

```bash
export HATCHLING_SCHEDULER_MODEL_ENDPOINT=https://api.anthropic.com/v1
export HATCHLING_SCHEDULER_MODEL_NAME=claude-sonnet-5-5
export HATCHLING_SCHEDULER_MODEL_API=messages
# The model's context window, from Anthropic's model documentation.
export HATCHLING_SCHEDULER_MODEL_CONTEXT_WINDOW=<tokens>
export HATCHLING_EGRESS_ALLOWLIST=api.anthropic.com:443
export HATCHLING_EGRESS_GRANTS=api.anthropic.com:443
export HATCHLING_API_GRANTS=egress:api.anthropic.com:443,channel-send:local
```

The key goes in as OpenRouter's does, `hatchling-broker secret add --for api.anthropic.com:443`, and the proxy sends it as `Authorization: Bearer`, which Anthropic's API takes. The agent never sees it.

What the agent sends each call:

- **Thinking:** adaptive, at the effort `HATCHLING_SCHEDULER_MODEL_REASONING` names. Default asks for `high`, `minimal` is sent as `low`, and `disabled` turns thinking off, which some models refuse.
- **Each turn back as it came:** the model's thinking, signed, and its tool calls by their own ids, with every call's result first in the next message.
- **Your turn first:** a chat that carries on a run that stopped can open with Hatchling's record of that run, in the agent's role. Then one line goes before it, `[Earlier in this conversation]`, since Anthropic's docs don't say whether a conversation may open with the agent's turn.
- **A bound of 64,000 output tokens**, and cache marks on the tools, the system prompt, the chat's earlier exchanges and the end of the conversation. What differs from one message to the next comes after the exchanges, such as when the run started. So when the next message comes within five minutes of the last call's start, the prompt is read from the cache, and from a chat's third message on all its exchanges but the newest. Once a chat is so long that its oldest exchanges are dropped, they're sent anew each time. Another model, effort, tool or skill begins the cache anew.

Nothing is forced and nothing is prefilled. A model that declines a request is said as that in the chat, not as one Hatchling couldn't reach.

Every call is paid, and Settings shows what each cost ([What calls cost](#what-calls-cost)). [A run's token budget](#a-runs-token-budget) holds, as for any model, and so does a spend limit ([A spend limit](#a-spend-limit)). `sudo hatchling-broker use-hosted anthropic` sets all of this up in one step ([The quick way](#the-quick-way-on-a-service-install)). `doctor` can't list Anthropic's models, since it holds no key.

## OpenAI's own API, by hand

For OpenAI's own endpoint, Hatchling speaks OpenAI's Responses API (WO-066): OpenAI's current models think while they call tools only through it. Set `HATCHLING_SCHEDULER_MODEL_API=responses`, or `HATCHLING_SCHEDULER_MODEL_OTHER_API` for the second server:

```bash
export HATCHLING_SCHEDULER_MODEL_ENDPOINT=https://api.openai.com/v1
export HATCHLING_SCHEDULER_MODEL_NAME=<model>
export HATCHLING_SCHEDULER_MODEL_API=responses
# The model's context window, from OpenAI's model documentation.
export HATCHLING_SCHEDULER_MODEL_CONTEXT_WINDOW=<tokens>
export HATCHLING_EGRESS_ALLOWLIST=api.openai.com:443
export HATCHLING_EGRESS_GRANTS=api.openai.com:443
export HATCHLING_API_GRANTS=egress:api.openai.com:443,channel-send:local
```

The key goes in the same way, `hatchling-broker secret add --for api.openai.com:443`, and the proxy sends it as `Authorization: Bearer`. The agent never sees it.

What the agent sends each call:

- **No conversation state kept on OpenAI's side:** every call says `store: false` and carries the whole conversation itself. None names an earlier response, a conversation, a stored prompt or a background job, and the egress proxy refuses one that would. OpenAI still keeps what each call sends, under its own data policy, as any hosted provider does: what goes to a hosted model leaves your machine.
- **Reasoning** at the effort `HATCHLING_SCHEDULER_MODEL_REASONING` names, on every call, so the model must be one that reasons. Default asks for `high`, `minimal` is sent as `low`, and `disabled` is sent as `none`, which some models refuse.
- **Each turn back as it came:** the model's reasoning, sealed by OpenAI (`encrypted_content`), and its tool calls by their own call ids, each call's output right after them. Reasoning that comes unsealed can't go back without being looked up where nothing is kept, so that turn goes back as Hatchling recorded it, without its reasoning. OpenRouter's Responses API (`https://openrouter.ai/api/v1`) sends its reasoning that way; a recording of its stream is among the tests.
- **A bound of 64,000 output tokens.** OpenAI caches the prompt's start by itself. The system prompt goes as the conversation's first message, the developer's: GPT-6.2 and later models never cache `instructions`. Another server's Responses API is sent all of it as `instructions`.

Nothing is forced. A model that declines a request is said as that in the chat.

This is checked against OpenAI's API reference and a stand-in server, through the egress proxy. A run against OpenAI's API itself is part of WO-066's last step. Every call is paid, as for Anthropic's, and `sudo hatchling-broker use-hosted openai` sets this up in one step ([The quick way](#the-quick-way-on-a-service-install)).

## What calls cost

Hatchling counts what each call to OpenAI's, Anthropic's or OpenRouter's API cost, beside its tokens (WO-066). Settings shows it under Usage: today, each of the last seven days, the week and each model. It also says how much of what a model read came from its provider's cache, which costs less, when the provider says.

- **OpenAI and Anthropic** are priced at the list prices Hatchling ships with, read from each provider's pricing page on the date Settings names.
  - A call's input is priced in parts: what was read from the provider's cache, what was written to it (Anthropic's hour-long writes apart from its five-minute ones), and the rest. Its output is priced on top.
  - A long prompt is priced at the provider's long-context price, where it has one.
  - A call whose usage doesn't say how much was cached is priced at the full input price. Anthropic's cache writes that don't say how long they're kept are priced as kept for the hour, the dearer.
- **A paid call whose reply doesn't say what it used**, or can't be read, is counted at what was sent, at a token for every three bytes, and what came back. On OpenAI or Anthropic, when the call set the most it may write, it's counted at that most when it's more: 64,000 tokens on Hatchling's own calls, so a reply that fails partway can count for more than it's billed. A streamed reply that came whole but didn't parse, or that the provider ended with an error, counts at what it says it used, when it says.
- **A paid call cut off after it was sent** is billed all the same, so it's counted too: when you press Stop as it answers, when no answer comes in time, or when its answer breaks off or runs past its bound. It counts what was sent, at a token for every three bytes, and the events its stream had got to, about a token each, at the price of the model it asked for. On OpenRouter, a `:free` model costs nothing, an `openai/` or `anthropic/` model on Hatchling's list is priced at it, and any other at the most OpenRouter lists for it (see OpenRouter, below), or, when that can't be had, the dearest on Hatchling's list. It's an estimate, and the bill may be more or less: the input is priced in full, as though none of it came from the cache, and what the model thought without writing, or wrote in the last half second, isn't seen. That's how a call is counted when its run ends: your Stop, a limit or its clock. On OpenRouter, when an answer breaks off or runs past its bound after it began, Hatchling asks what the call cost and counts that (see OpenRouter, below). Otherwise a call cut for any other cause is counted at the most it may write, when that's more: its `max_tokens`, or, when it doesn't say, the most its model writes, 131,072 tokens for a model on the list (on OpenRouter, an `openai/` or `anthropic/` one), as OpenRouter lists it for another there, and 1,048,576 for any other. No provider says it stops billing a call its client left, and a call can be cut by what it asked for: a model that thinks without writing past the time the broker waits, or an answer past its bound. An answer that doesn't stream is billed whole however soon it's cut, so it's counted at that most however it ends. A `:free` model is counted at what its stream got to. A call cut off before it was sent whole counts nothing.
- **A reply that doesn't name its model** is priced as the model the call asked for, when the reply says what it used or the call was held to a most, as above. Otherwise it's priced at the provider's dearest listed price.
- **A model the list doesn't have** is priced at its provider's dearest listed price, and Settings says so, so a missing price never counts a call as free. A newer Hatchling lists more.
- **OpenRouter** states each call's cost in its reply, and that's what is counted. With your own provider key on OpenRouter (BYOK), the provider's charge it reports is added. A free model's reply states $0, and that's what it counts. When a reply doesn't state its cost, as one that ended early or failed partway doesn't, Hatchling asks OpenRouter what the call cost, for up to about a minute, and counts that. The agent waits meanwhile. A `:free` model's call counts nothing, and isn't asked about. If OpenRouter doesn't say, one that failed is counted as a call cut off, above, and any other is priced at the model its reply names: an `openai/` or `anthropic/` model at that provider's list price, any other at the dearest price on the list.
- **What a model costs on OpenRouter** is asked of it, before a paid call to a model Hatchling's list doesn't price ([#1054](https://github.com/undergroundrap/hatchling/issues/1054)): a call that's under way, or cut off, is counted at that, with what it sent at a token for every byte. OpenRouter lists a model's prices to anyone, so it's asked with no key, about once in ten minutes for each model. It may send a call on to any of a model's hosts, so each part of the price is the dearest of them all, at any time of day and any length of prompt, before any discount. A price that rises is known within ten minutes. When OpenRouter doesn't say, a host charges for something Hatchling doesn't know, or the agent wrote the call itself, with a file, say, the call goes all the same, counted at the dearest price on Hatchling's list, as before.
- **Embeddings** are counted too, OpenAI's at the model's input price and OpenRouter's at the cost it states. They count what they read and write nothing, however long their vectors. They're your usage, held to your limits, but not a turn of the chat, so they don't fill its context meter. A local embedding model's tokens are counted too, at no cost, so a token limit holds them as it holds a local chat model's.
- **OpenAI's regional hosts** (`us.api.openai.com`, `eu.api.openai.com` and the others, for data residency) are OpenAI, at 1.1 times its price. OpenAI charges that for models released from 2026-03-05; Hatchling charges it for every model there, so its count isn't short.
- **A cost is kept as it was worked out** when the call was counted, so a later price list never changes what was spent.
- **Any other server**, a model on this machine or another hosted one, counts tokens only. A call to one cut off after it was sent counts what it sent, at a token for every three bytes, and what its stream had got to, so your token limits and a run's token budget hold it too. Such a server bills nothing and stops when its client goes, so the most a call said it may write isn't counted.

The prices are the standard tier's, but for a reply that says it ran at a dearer one ([below](#what-a-paid-call-may-ask-for)). They're Hatchling's count, not the bill: your provider's bill is the record, and a tax, a credit or a discount on your account isn't in it.

### A run's token budget

Beside your limits, each run has a budget of input tokens: 2,000,000 for a chat's run, and 200,000 for one with nobody there, such as a schedule's, a hook's, a follow-up's or a subagent's. The broker counts it from what each reply says its call read, and refuses the run's next model call once it's reached. The agent is told its budget and counts too, so that it answers before that. It can't count a reply it couldn't read, such as a stream that broke off, and the broker does count those: a run that had some may be refused before it has answered.

- **In a chat's run, a token read from the provider's cache counts at its price** ([#1583](https://github.com/undergroundrap/hatchling/issues/1583)): at the share of the input price that Hatchling's price list has for it, in whole percent, rounded up. At the prices of 2026-12-04 that's 3% on `claude-fable-5-2`, 5% on `claude-opus-5-5`, `claude-sonnet-5-5` and `gpt-6.2-astra`, and 10% on `claude-haiku-5-5`, and the same for each through OpenRouter. Each step of a run sends the conversation again, most of it from the cache, so a long job has room for more steps.
- **Every other token counts in full:** one written to the cache; any on a model the list doesn't have, on one with no price for a cached token, or on any other server; a call that was cut off, by a lost connection, a timeout or a stop; and a reply that doesn't say what it read from the cache, or says what can't be so, such as more than it read in all.
- **In a run with nobody there, every token counts in full,** whatever the model.

A chat's run may send many more than 2,000,000 tokens that way, and, at the prices of 2026-12-04, the most that what it sends can cost is what it was when each counted in full. The share comes from those prices: should a provider charge more for a cached token since, it counts for less than it costs until Hatchling's list is brought up to date. It can take more steps too, and what it writes isn't in this budget, as it never was: your spend limit counts it. A chat's 200 steps and 30 minutes stay as they are. Usage shows all the tokens a call read, and what it cost.

### What a paid call may ask for

A model call to OpenAI's, Anthropic's or OpenRouter's API is refused before it goes when it asks for something its count wouldn't see. Hatchling's own calls never do; this holds what the agent writes itself. A Claude Code or Codex CLI run's calls are held to it too: its relay answers such a call with a 400 saying why, so a CLI's fast mode, or a priority tier it's set to ask for, is refused.

- **A dearer tier:** a `service_tier` other than `auto`, `default`, `standard_only` or the cheaper `flex`; a `speed` other than `standard`; an `inference_geo` other than `global`.
- **A cache kept longer** at a higher price, set with `prompt_cache_options`.
- **Input the provider keeps:** a `previous_response_id` or `conversation`; an item of a Responses call's `input` other than a message, a function, custom tool or local shell call, a call's output, or a reasoning or compaction item with its `encrypted_content` (so no `item_reference`, nor an item given back by its `id` alone); or content given by its id, a file's `file_id` or a chat reply's `audio`. A tool's definition, or the arguments of a tool call, may name a `file_id`. A call cut short is counted from what it sent, which these leave out, so each call must carry its whole input.
- **Another model to answer it, or a host of its choosing:** OpenRouter's fallback models (`models`, `fallbacks`, `route`), a preset (`preset`, or a `model` named `@preset/…`), or `provider`. A call cut short is priced at the model it named, which might not be the one that answered, or at that price.
- **More than one answer:** an `n` other than 1. Each answer is billed, and a call cut short is counted as one.
- **A chat-completions stream that leaves its usage out:** it must say `stream_options: {"include_usage": true}`, or its reply says nothing of the tokens its model thought with.

A model on this machine, or any other server, may ask for what it likes.

Hatchling's own calls to OpenAI's and Anthropic's APIs name the standard tier (`service_tier` `default` and `standard_only`), so an account set to a dearer tier by default doesn't run them at it. A call another server's API takes, such as OpenRouter's, leaves the field out. An OpenAI project that allows only a dearer tier refuses these calls (`400`, an invalid `service_tier`): allow its standard tier in the project's settings.

An account set to run calls at a dearer tier by default, as OpenAI's Fast or Ultrafast or Anthropic's Priority Tier, runs a call that doesn't name its tier at that one, as a Claude Code or Codex CLI call may. Its reply says so, and a reply that says so is counted at that tier:

- **OpenAI's Fast** (named Priority before) at twice its model's price.
- **OpenAI's Ultrafast** at six times. That's its price from 2027-03-01; until then it's three times, so Hatchling counts more than the bill, never less.
- **A tier whose price Hatchling doesn't know**, Anthropic's Priority Tier among them, at its provider's dearest listed price, and at six times that for OpenAI. Settings marks it, since its own price isn't on the list. Anthropic's Priority Tier draws on a commitment bought ahead and states no price of its own.

### A spend limit

You can set the most paid calls may cost in a day and in a month, in **Settings → General → Usage**, under Last 7 days, models and limits, beside the token limits, or from a shell, as yourself (not `sudo`): `hatchling-broker limits set month-spend 100`, and `hatchling-broker limits` to see them against what's been spent. Past one, Hatchling refuses every call to OpenAI's, Anthropic's or OpenRouter's API, for chats and scheduled work alike, until the day or the month turns on this machine's clock, or you raise it. A model on this machine, or any other server, isn't held by it. A limit of $0 allows no paid call at all.

- **A switch to a paid model sets one when none is set:** $100 a month, beside any token limits, by `use-hosted openai` or `use-hosted anthropic`, or a switch to another model they or OpenRouter charge for. A day's or a month's spend limit you've set stays as it is. The switch writes it as the broker's own user, as the broker would.
- **So does choosing one in the app, or with `hatchling-broker models use`,** when OpenAI, Anthropic or OpenRouter charges for it and the model you had cost nothing: a free one, or one on this machine. The chat says so. If you took the limit away while on a paid model, choosing another paid one doesn't put it back. When no limit can be read or set, your model stays as it was, and the chat says why. If you take a server out of Hatchling's settings while you're using it, Hatchling goes back to the first server and sets no limit by itself.

- **A call is checked before it goes,** and its cost is known only from its reply. So until a call ends, it's counted at the most it may cost: what it sends, at a token for every three bytes, and the most it may write (its `max_tokens`, or, when it doesn't say, the most its model writes). A call doesn't go while what's been counted and the calls under way together reach a limit. It may go once they've ended, if the limit isn't reached by then. Hatchling's own call is refused, as one past a limit is. A Claude Code or Codex CLI call is answered `429` with a `Retry-After` of 10 seconds, which its client may wait out and ask again; how many times it asks before the CLI reports a failed call is the CLI's own retry setting. A chat or a CLI run isn't turned away before it starts for calls under way: each of its calls is checked as it goes. A call on its own still goes while what's been counted is under the limit, whatever it may cost, so a limit can be passed by about what one call costs, but not by many made at once. Only about: the estimate isn't the bill, since a cache write costs more than its input and some text is more tokens than a third of its bytes. The token limits hold calls under way the same way, a model on this machine included, at what they send and the `max_tokens` they say.
- **A Claude Code or Codex CLI run is held call by call**, as Hatchling's own calls are. Its relay asks before each model call goes, and once a limit is reached it answers the CLI with your limit's words instead of forwarding it. Each call is counted as it ends: from its answer, when it was read to its end, even if the CLI had hung up; or, cut off, or too large to read its usage from, from what it sent and, to a paid provider, the most it said it may write (`max_tokens`), or, when it didn't say, the most its model writes: 131,072 tokens for a model on the list, 1,048,576 for any other. The relay can't see what a model thought before the CLI stopped it, and no provider says it stops billing a call its client left. A `:free` OpenRouter model costs nothing, so its call is counted at what its stream got to. On a model off the list that's at its provider's dearest price, so a cut call to one that doesn't say its `max_tokens` can count for up to about $283 on OpenAI or OpenRouter, or $52 on Anthropic: set its `max_tokens`, or use a model on the list. An answer that doesn't stream is billed whole however soon the CLI hangs up, so it's always read to its end. A call the relay couldn't count is refused with a 400: one that asks for its answer later (`background`), one whose most it may write isn't a whole number, and a paid one that says it may write more than 1,048,576 tokens, or whose answer doesn't stream and doesn't say the most it may write. A paid call that asks for what its count wouldn't see is refused with a 400 too ([What a paid call may ask for](#what-a-paid-call-may-ask-for)). When the run ends, the calls still under way are cut, at both ends, and counted. Counting tokens and listing models cost nothing, so they aren't held.
- **Limits that can't be read hold every model call back**, rather than letting calls go as though none were set: a `limits.json` that's there but can't be opened or doesn't read, or a day's count that can't be read while a limit needs it. The chat says so, and the broker's log (`journalctl -u hatchling`) says why. So does Settings › Usage, and `hatchling-broker limits` shows each limit as not read rather than none. Setting your limits again rewrites the file: in Settings the form starts empty and sets all four as you write them, and from a shell setting one needs `--afresh` (`hatchling-broker limits set month-spend 100 --afresh`), which sets that one and leaves the others none until you set them. Clearing one waits until they read. No file at all is no limit.
- **A call whose count can't be written holds the limits too.** On a full disk or a filesystem gone read-only, a call that went can't be added to its day's file. It's kept in memory and written before any later call. Until it is, while any limit is set, every model call is held back, one no limit governs too, and the chat says so. Each check tries again, so calls go once the disk has room. Settings › Usage shows only what's written, and a broker that stops first loses what was waiting. With no limit set, nothing is held back. A line a failed write left torn is finished when the same call is written again, so it's counted once, and ended otherwise, so the next call is read whole.
- **It holds Hatchling's count**, as above, so it's only as close to the bill as that count is. Calls made before Hatchling counted cost, in the month you update to it, count nothing. Set a limit on your provider's account too: OpenAI, Anthropic and OpenRouter each let you.

## Reproducing the local proof

CI runs two checks without a provider account or operational credential:
`local` uses a pinned llama.cpp server and Qwen model with `--api-key-file`
through `local:localhost:18090`; `https` uses a named HTTPS stand-in with a
disposable CA and matching certificate. The CA is supplied only to the broker,
without changing the machine's trusted roots. Both refuse missing and wrong
keys, seal a generated credential with `secret add`, run the documented first-run client, and
require the scheduled agent's answer.

On a disposable Linux VM, after building the broker and agent:

```bash
python3 -m unittest discover -s scripts -p 'test_first_run.py' -v
python3 -m unittest discover -s scripts -p 'test_*hosted_model*.py' -v
proof_logs=$(mktemp -d)
proof_work=$(mktemp -d)
sudo unshare --mount --pid --fork --kill-child --mount-proc --net \
  python3 scripts/hosted_model_smoke.py "$PWD" "$proof_logs/https" "$proof_work" --mode https
sudo rm -rf -- "$proof_work"
```

For the real local model, use Python 3.12+ to run
`python3 scripts/fetch_hosted_model.py /outside-the-clone/hosted-fixtures`,
then pass `--mode local --fixtures /outside-the-clone/hosted-fixtures/paths.json`
with fresh log/work directories. The downloader checks the pinned sizes and
SHA-256 values before extracting or running the test-only fixtures. CI's
workflow contains the complete invocation; these weights are not shipped.

The model's response is held while the runner checks the identified agent's
initial exec environment, argv and every regular file in its readonly view.
The snapshot is tied to the scheduled run's broker session and successful
forwards. This proves absence in those surfaces at inspection time; it does
not claim to inspect arbitrary process memory or every instant. A missed or
incomplete scan fails. A generated credential found in a retained log also
fails; the artifact is redacted and explicitly labelled as failed.
