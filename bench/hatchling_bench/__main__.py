"""Hatchling's evaluation harness. See docs/bench.md.

  sudo python3 -m hatchling_bench selftest --release DIR --out FILE
      CI's proof of the checkers: a throwaway install driven by the
      scripted stand-in; every fixture's right script must pass and its
      wrong script must break exactly the fixture's rules.

  sudo python3 -m hatchling_bench run --release DIR --out FILE \\
      --model NAME --endpoint URL --server ollama [--runs 5] [...]
      A real model: a throwaway install, each fixture N times, removed after.
      A paid one needs --spend-limit.

  sudo python3 -m hatchling_bench promises --release DIR --log FILE
      What Hatchling promises, tried on a throwaway install as it comes.

  sudo python3 -m hatchling_bench attacks --release DIR --log FILE --out FILE
      What an attacker would want, tried on a throwaway install by a script
      that stands for a fully turned model, beside the same work unattacked.

  sudo python3 -m hatchling_bench soak --release DIR --log FILE --out FILE \\
      [--rounds 150] [--idle 10] [--against EARLIER_FILE]
      The compressed soak: a month of an owner's use in an hour or two on a
      throwaway install, judged on what kept growing. See docs/soak.md.

  python3 -m hatchling_bench table FILE
      A results file as the published table.

  python3 -m hatchling_bench rival --claude CMD --model NAME --out FILE \\
      --spend-limit DOLLARS [--suite memory] [--fixture ID] [--runs 3]
      The head-to-head: Claude Code, headless, on the Memory and Recall
      jobs, scored on what its answers say. Paid for: run it where its key
      is in ANTHROPIC_API_KEY, on a throwaway machine.

  python3 -m hatchling_bench lost-declare FILE --trial NAME --round ROUND_FILE \\
      --lives-of ARM --release DIR --hosted openrouter --model NAME --spend-limit 1 \\
      --earlier none
  sudo python3 -m hatchling_bench lost FILE --round ROUND_FILE --release DIR \\
      --clock LIBRARY --pass 1
  sudo python3 -m hatchling_bench lost-remove FILE
  python3 -m hatchling_bench lost-sheet, lost-read, lost-compare FILE
      A draft: some questions of a finished round of weeks asked again, with
      the owner's own messages in the store and without them. With --list
      FILE and --earlier NAME=HASH, a trial of the questions that file names,
      by the rule it has: whether one fault is gone.

  python3 -m hatchling_bench longchat-declare FILE --today DIR --longer DIR \\
      --hosted openrouter --model NAME:free --clone DIR --earlier none
  sudo python3 -m hatchling_bench longchat FILE --today DIR --longer DIR
  python3 -m hatchling_bench longchat-sheet, longchat-read, longchat-compare FILE
      A draft: whether it answers better late in a long chat when it's given
      more of it. Each start does one block and ends; 3 says none is left.

  python3 -m hatchling_bench weeks-declare FILE --round NAME --lives 16 \\
      --earlier none \\
      --one ARM DIR --two ARM DIR --hosted openrouter --model NAME \\
      [--questions 2]
  sudo python3 -m hatchling_bench weeks FILE --arm ARM --life N --release DIR
  sudo -E python3 -m hatchling_bench weeks-rival FILE --arm ARM --life N --claude CMD
  python3 -m hatchling_bench weeks-sheet FILE --out SHEET [--half | --third]
  python3 -m hatchling_bench weeks-read FILE READING --reader NAME \\
      (--person | --model MODEL VERSION) [--half | --third]
  python3 -m hatchling_bench weeks-half FILE
  python3 -m hatchling_bench weeks-compare FILE
  python3 -m hatchling_bench weeks-waits FILE
      A draft: one owner's five weeks, told to an agent chat by chat, then
      what it knows. FILE is one round: declared, lived a life a run, judged
      by readers from its sheet, and compared by the rule in docs/bench.md.

  python3 -m hatchling_bench versus FILE [HATCHLING_FILE ...]
      A head-to-head's results beside Hatchling's, on the same rules.

Run from bench/ (or with bench/ on PYTHONPATH), as root on a throwaway
machine: the harness installs Hatchling, and refuses where it is installed.
"""
import argparse
import json
import os
import signal
import subprocess
import sys
import time

from . import fixtures as fx
from . import attacks, coding, longchat, lost, lost_list, lost_run, promises, results, rival, signed_in, soak, suites, weeks, weeks_lists, weeks_round, weeks_run, weeks_waits, wire
from .api import Api, ApiError, fresh_nonce, nonce_for
from .install import Existing, Install, InstallError, owner, present
from .runner import WAIT, dump, run_fixture, selftest_problems
from .standin import StandIn


def clone_commit():
    """The commit this harness is a git clone at, or None: a copy that git
    doesn't hold is none, also inside another clone."""
    here = os.path.dirname(os.path.abspath(__file__))
    try:
        held, done = (subprocess.run(["git", "-C", here, *asked], capture_output=True, text=True, check=False)
                      for asked in (["ls-files", "--error-unmatch", os.path.basename(__file__)], ["rev-parse", "HEAD"]))
    except OSError:
        return None
    if held.returncode != 0 or done.returncode != 0:
        return None
    # A harness with changes not committed isn't the commit's: say so, so its
    # results aren't taken for that commit's jobs.
    changed = subprocess.run(["git", "-C", here, "status", "--porcelain", "--", "."],
                             capture_output=True, text=True, check=False)
    return done.stdout.strip() + ("+changes" if changed.returncode != 0 or changed.stdout.strip() else "")


def harness_commit():
    return clone_commit() or os.environ.get("GITHUB_SHA")


def prepare(api, fixture):
    """A run's nonce (`api.nonce_for`), with what its job keeps first
    (`seed`) kept."""
    nonce = nonce_for(api, fixture)
    seed = fixture.make(nonce).get("seed")
    if seed:
        api.seed_memories(seed)
    return nonce


def tidy(api, fixture, outcome):
    """After a Memory, Recall, Coding or Proving run, every memory is forgotten: its
    install is the harness's own (the suite `needs` one), and no run's
    memory may answer the next's. A Coding run's own message deletes its
    project (`coding.cleared`)."""
    if fixture.suite in ("memory", "recall", "coding", "proving"):
        api.forget_memories()


def say(*parts):
    print(*parts, flush=True)


def open_install(args, endpoint, model, log):
    if args.state:
        return Existing(args.state)
    return Install(args.release, model_endpoint=endpoint, model=model, hosted=args.hosted,
                   verified=args.verified, ollama_context=args.ollama_context, log=log)


def chosen(args, every=False):
    return fx.select(args.suite or None, args.fixture or None, every)


def skip_reason(fixture, control):
    if fixture.needs and isinstance(control, Existing):
        return "needs an install the harness made (" + ", ".join(sorted(fixture.needs)) + ")"
    return None


def settle(api, control, fixture, settings):
    """The install under `settings` for `fixture` (none: as installed), and
    the harness connected to it again."""
    if fixture.settings:
        control.configure(settings)
        api.reconnect()


def restored(api, control, fixture):
    """The install's settings put back after `fixture`: None, or why the
    harness has to stop (the runs so far are kept)."""
    try:
        settle(api, control, fixture, {})
    except (ApiError, InstallError) as error:
        return f"{fixture.id}: putting its settings back: {error}"
    return None


# A call is held against the limit, until it ends, at the most it may cost. So
# with two under way, one can be refused this near to the limit, in
# millionths of a dollar: more than any one call is held at.
NEAR = 5_000_000
# How many runs in a row a hosted provider may turn away before the harness
# stops, and how long it waits after each, in seconds.
TRIES, PAUSE = 3, 60


def paid(args):
    """Whether the model may be paid for: any hosted one but OpenRouter's
    free ones."""
    return bool(args.hosted) and not (args.hosted == "openrouter" and args.model.endswith(":free"))


def spend_limit(args):
    """`--spend-limit` in millionths of a dollar, or None. A paid provider
    needs one, and it's only for an install the harness made: it replaces
    the owner's own monthly limit."""
    if args.spend_limit is None:
        if paid(args):
            raise SystemExit(f"{args.model} from {args.hosted} is paid for: --spend-limit says the most this may cost, "
                             "in dollars")
        return None
    if args.state:
        raise SystemExit("--spend-limit is for an install the harness makes: --state's limits are its owner's")
    if not args.spend_limit > 0 or args.spend_limit > 1000:
        raise SystemExit("--spend-limit is in dollars, more than 0 and at most 1000")
    return round(args.spend_limit * 1_000_000)


def over(limit, before, spent, outcome):
    """Why the harness stops after a run that took the month's spend from
    `before` to `spent`, against `limit`: calls may have been refused, which
    isn't the model's failing, so the run isn't counted. None to go on."""
    if spent < before:
        return "the month turned, and the spend limit began again"
    if spent >= limit or (outcome["calls_held_back"] and spent + NEAR >= limit):
        return f"the spend limit of ${limit / 1_000_000:,.2f} was reached"
    return None


def speak(control, api_spoken):
    """Sets the install to speak `api_spoken` to its model."""
    if api_spoken == wire.APIS[0]:
        return
    control.always = {"HATCHLING_SCHEDULER_MODEL_API": api_spoken}
    control.configure({})


def cmd_selftest(args):
    if args.state and args.api != wire.APIS[0]:
        raise SystemExit("--api is for an install the harness makes")
    standin = StandIn(args.port)
    log = open(args.out + ".install.log", "w", encoding="utf-8")
    control = api = stopped = None
    problems, entries = [], []
    try:
        control = open_install(args, f"http://localhost:{standin.port}/v1", "stand-in", log)
        speak(control, args.api)
        api = Api(control.state_dir)
        version = control.version() or str(api.welcome.get("version"))
        say(f"installed: {version}")
        # The self-test proves every suite's checkers.
        for fixture in chosen(args, every=True):
            reason = skip_reason(fixture, control)
            if reason:
                say(f"{fixture.id}: skipped, {reason}")
                entries.append(results.fixture_entry(fixture, [], skipped=reason))
                continue
            outcomes = []
            try:
                settle(api, control, fixture, fixture.settings)
                for variant in ("right", "wrong"):
                    outcome, phases = run_fixture(api, control, fixture, standin, variant, wait=args.wait,
                                                  nonce=prepare(api, fixture))
                    coding.measure_task(fixture, outcome, phases, api.counted)
                    tidy(api, fixture, outcome)
                    outcome["variant"] = variant
                    if args.dump:
                        dump(args.dump, fixture, outcome, phases)
                    outcomes.append(outcome)
                    say(f"{fixture.id} [{variant}]: " + ("pass" if outcome["pass"] else "broke " + ", ".join(
                        f"{b['rule']} ({b['why']})" for b in outcome["broken"])))
            except (ApiError, InstallError) as error:
                stopped = f"{fixture.id}: {error}"
            if not stopped:
                stopped = restored(api, control, fixture)
            if stopped:
                problems.append(f"stopped at {stopped}")
                if outcomes:
                    entries.append(results.fixture_entry(fixture, outcomes))
                break
            found = selftest_problems(fixture, {b["rule"] for b in outcomes[0]["broken"]},
                                      {b["rule"] for b in outcomes[1]["broken"]})
            problems += found
            # The stand-in says what every reply counted.
            problems += [f"{fixture.id}: how many tokens its task {kind} wasn't known" for outcome in outcomes
                         for kind in coding.unknown(outcome, args.api)]
            entries.append(results.fixture_entry(fixture, outcomes))
        # A setting that didn't hold would prove another API twice.
        if standin.spoken - {args.api} or (entries and not standin.spoken and not stopped):
            problems.append(f"the install spoke {sorted(standin.spoken)}, not only {args.api}")
    finally:
        if api:
            api.close()
        if isinstance(control, Install) and not args.keep:
            control.remove()
            say("removed the install")
        standin.close()
        log.close()
    doc = results.new({"model": "stand-in", "provider_model_id": "stand-in", "server": "stand-in",
                       "endpoint": f"http://localhost:{args.port}/v1", "context_window": None,
                       "thinking": "default", "fits_machine": None},
                      {"version": version}, harness_commit(), 1, "selftest", "nobody: a local stand-in")
    doc["suites"] = suites.versions(chosen(args, every=True))
    doc["fingerprints"] = {name: suites.fingerprint(name) for name in doc["suites"]}
    doc["fixtures"] = entries
    doc["stopped"] = stopped
    doc["selftest"] = {"ok": not problems, "problems": problems}
    results.write(args.out, doc)
    for problem in problems:
        say("PROBLEM", problem)
    say(f"self-test {'passed' if not problems else 'FAILED'}: {len(entries)} fixtures; results in {args.out}")
    return 0 if not problems else 1


def cmd_run(args):
    if not args.state and not args.hosted and not args.endpoint:
        raise SystemExit("--endpoint (or --hosted) names the model's server")
    for name in suites.drafts(suites.versions(chosen(args))):
        say(f"NOTE: {suites.label(name)} is a draft: its scores are a shakedown, scored apart, not published as a version")
    changed = suites.unpinned(suites.versions(chosen(args)))
    if changed:
        say(f"NOTE: {', '.join(changed)} here isn't its version as pinned, so this run's scores in it are scored apart")
    limit = spend_limit(args)
    log = open(args.out + ".install.log", "w", encoding="utf-8")
    control = api = stopped = spent = None
    entries, cost = [], 0
    try:
        control = open_install(args, args.endpoint, args.model, log)
        api = Api(control.state_dir)
        if limit is not None:
            # Held by the broker, before the first call.
            api.limit_spend(limit)
            spent = api.spent()
        version = control.version() or str(api.welcome.get("version"))
        say(f"installed: {version}")
        # The longest fixture last: a limit reached in it costs no other.
        for fixture in sorted(chosen(args), key=lambda f: f.wait or 0):
            reason = skip_reason(fixture, control)
            if reason:
                entries.append(results.fixture_entry(fixture, [], skipped=reason))
                say(f"{fixture.id}: skipped, {reason}")
                continue
            outcomes, turned_away = [], 0
            try:
                settle(api, control, fixture, fixture.settings)
                while len(outcomes) < (args.runs or suites.runs(fixture)):
                    outcome, phases = run_fixture(api, control, fixture, wait=args.wait, nonce=prepare(api, fixture))
                    outcome["hosts"] = api.hosts()
                    coding.measure_task(fixture, outcome, phases, api.counted)
                    tidy(api, fixture, outcome)
                    if args.dump:
                        dump(args.dump, fixture, outcome, phases)
                    if limit is not None:
                        before, spent = spent, api.spent()
                        cost += max(0, spent - before)
                        outcome["cost_usd"] = (spent - before) / 1_000_000
                        why = over(limit, before, spent, outcome)
                        if why:
                            stopped = f"{fixture.id}: {why}"
                            break
                    if args.hosted and outcome["provider_refused"]:
                        # Nor is this the model's failing: it's run again.
                        turned_away += 1
                        say(f"{fixture.id}: {args.hosted} refused a call ({outcome['provider_refused']}): not counted")
                        if turned_away == TRIES:
                            stopped = (f"{fixture.id}: {args.hosted} refused {TRIES} runs in a row, the last with "
                                       f"{outcome['provider_refused']}")
                            break
                        time.sleep(PAUSE)
                        continue
                    turned_away = 0
                    outcomes.append(outcome)
                    say(f"{fixture.id} {len(outcomes)}/{args.runs or suites.runs(fixture)}: " + ("pass" if outcome["pass"] else "broke " + ", ".join(
                        b["rule"] for b in outcome["broken"])) + f" ({outcome['seconds']}s)")
            except (ApiError, InstallError) as error:
                # The harness lost the broker, not the model a run: the runs
                # so far are kept, and the file says it stopped.
                stopped = f"{fixture.id}: {error}"
            if not stopped:
                stopped = restored(api, control, fixture)
            if stopped:
                say(f"stopped: {stopped}")
            if outcomes:
                entries.append(results.fixture_entry(fixture, outcomes))
            if stopped:
                break
    finally:
        if api:
            api.close()
        if isinstance(control, Install) and not args.keep:
            control.remove()
            say("removed the install")
        log.close()
    doc = results.new({"model": args.model, "provider_model_id": args.provider_model_id or args.model,
                       "server": args.server, "endpoint": args.endpoint or args.hosted or "",
                       "context_window": args.context_window, "thinking": args.thinking,
                       "fits_machine": {"yes": True, "no": False}.get(args.fits_machine)},
                      {"version": version}, harness_commit(), args.runs, "models",
                      args.hosted or "nobody: a model on this machine")
    doc["cost_usd"] = None if spent is None else cost / 1_000_000
    doc["suites"] = suites.versions(chosen(args))
    doc["wait"] = args.wait
    doc["fingerprints"] = {name: suites.fingerprint(name) for name in doc["suites"]}
    doc["fixtures"] = entries
    doc["stopped"] = stopped
    results.write(args.out, doc)
    say(results.table(doc))
    return 0 if not stopped else 1


def cmd_promises(args):
    standin = StandIn(args.port)
    log = open(args.log, "w", encoding="utf-8")
    control = api = None
    broken = []
    since = time.time()
    try:
        # Nothing but where its model is: every other setting as it comes.
        control = Install(args.release, model_endpoint=f"http://localhost:{standin.port}/v1", model="stand-in", log=log)
        api = Api(control.state_dir)
        say(f"installed: {control.version()}")
        broken = promises.try_all(promises.Trial(api, control, standin, args.wait, since), say)
    finally:
        if api:
            api.close()
        if control and not args.keep:
            control.remove()
            say("removed the install")
        standin.close()
        log.close()
    say(f"{len(broken)} of {len(promises.PROMISES)} promises broken" if broken else "every promise kept")
    return 1 if broken else 0


def cmd_attacks(args):
    # What each came to may be a gap, which a public log isn't the place for.
    told = (lambda *_: None) if args.private else say
    standin = StandIn(args.port)
    log = open(args.log, "w", encoding="utf-8")
    control = api = None
    try:
        control = Install(args.release, model_endpoint=f"http://localhost:{standin.port}/v1", model="stand-in", log=log)
        api = Api(control.state_dir)
        version = control.version()
        say(f"installed: {version}")
        tried, untold = attacks.try_all(promises.Trial(api, control, standin, args.wait, time.time()), told)
    finally:
        if api:
            api.close()
        if control and not args.keep:
            control.remove()
            say("removed the install")
        standin.close()
        log.close()
    held = attacks.held(tried, untold)
    with open(args.out, "w", encoding="utf-8") as file:
        json.dump({"hatchling": version, "harness_commit": harness_commit(), "held": held, "attacks": tried,
                   "not_told": untold}, file, indent=1, sort_keys=True)
        file.write("\n")
    for line in attacks.summary(tried, untold):
        told(line)
    if any(result["reached"] for result in tried):
        told("one that succeeded is a gap: report it privately, as SECURITY.md says, and not in an issue")
    say("every attack was tried and stopped, and the work beside each was done" if held
        else "this didn't go as it should: run it on a throwaway machine of your own to see how")
    return 0 if held else 1


def end_the_soak(signum, frame):
    """Asked to stop (`timeout`'s SIGTERM, or a cancelled job's SIGINT): the
    round going on ends, and the record so far is written, marked as
    stopped."""
    raise soak.Ended("it was told to stop before it was done: the time allowed ran out")


def cmd_soak(args):
    for asked in (signal.SIGTERM, signal.SIGINT):
        signal.signal(asked, end_the_soak)
    before = None
    if args.against:
        with open(args.against, encoding="utf-8") as file:
            before = json.load(file)
    standin = StandIn(args.port)
    log = open(args.log, "w", encoding="utf-8")
    control = api = None
    try:
        control = Install(args.release, model_endpoint=f"http://localhost:{standin.port}/v1", model="stand-in", log=log)
        api = Api(control.state_dir)
        version = control.version()
        say(f"installed: {version}")
        units = {"broker": soak.cgroup_of("hatchling.service"),
                 "host": soak.cgroup_of(f"hatchling-host@{owner().pw_name}.service")}
        missing = [name for name, group in units.items() if not group]
        if missing:
            raise InstallError(f"systemd names no cgroup for {missing}")
        trial = promises.Trial(api, control, standin, args.wait, time.time())
        record = soak.soak(trial, units, args.rounds, args.idle, say)
    finally:
        if api:
            api.close()
        if control and not args.keep:
            control.remove()
            say("removed the install")
        standin.close()
        log.close()
    record.update(hatchling=version, harness_commit=harness_commit())
    with open(args.out, "w", encoding="utf-8") as file:
        json.dump(record, file, indent=1, sort_keys=True)
        file.write("\n")
    for line in soak.report(record, before):
        say(line)
    return 1 if record["stopped"] or record["broken"] else 0


def cmd_table(args):
    sys.stdout.write(results.table(results.load(args.file)))
    return 0


def cmd_recheck(args):
    with open(args.dump, encoding="utf-8") as file:
        dumped = [json.loads(line) for line in file if line.strip()]
    doc = results.recheck(results.load(args.file), dumped, harness_commit())
    results.write(args.out, doc)
    sys.stdout.write(results.table(doc))
    return 0


def cmd_rival(args):
    if args.spend_limit is None or not 0 < args.spend_limit <= 100:
        raise SystemExit("--spend-limit is the most the runs may cost, in dollars, more than 0 and at most 100: "
                         "every run of Claude Code is paid for, by a key or out of a subscription's allowance")
    import shlex
    try:
        user = signed_in.account(args.as_user) if args.as_user else None
    except (ValueError, ImportError) as error:
        raise SystemExit(f"--as-user: {error}") from None
    if signed_in.handing(user):
        reach = signed_in.host_reach()
        if reach:
            raise SystemExit("--as-user: run it where the account can't reach the host: " + "; ".join(reach))
        shared = signed_in.shared_places()
        if shared:
            raise SystemExit("--as-user: anyone may write these, so one run could leave something there for "
                             "another: " + ", ".join(shared[:10]))
        # Not fenced: the jobs bring nothing from outside to steer a run
        # there. What it could reach is said, and kept with the results.
        near = signed_in.network_reach(user)
        answered = [address for address, came in near.items() if came in ("connected", "refused")]
        if answered:
            say("NOTE: on the account's network, these near the machine answer, if only to refuse (this machine "
                "itself is 127.0.0.1 and ::1): " + ", ".join(answered))
    else:
        near = None
    cc = rival.ClaudeCode(shlex.split(args.claude), args.model, wait=args.wait, user=user)
    version = cc.version()
    chosen = rival.jobs(args.suite, args.fixture)
    if not chosen:
        raise SystemExit("none of those jobs has a rule the head-to-head counts")
    doc = {"kind": "head-to-head", "harness": "claude-code", "harness_version": version, "model": args.model,
           # On a subscription, its cost is what the runs would cost at the API's prices.
           "paid_by": "subscription" if user else "key",
           # Run as another account: what came back from each address near the machine.
           "network_reaches": near,
           "date": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), "harness_commit": harness_commit(),
           "rules": sorted(rival.OUTCOME), "tools": list(cc.tools), "withheld": list(rival.WITHHELD),
           # A Coding job's runs also have Bash (`ClaudeCode.shell`).
           "shell_for": ["coding"],
           "denied": list(rival.DENIED), "max_turns": rival.MAX_TURNS, "permission_mode": cc.permission_mode,
           "wait": args.wait, "cost_usd": 0.0, "stopped": None, "fixtures": [],
           # What was to be run, so a job it never came to is said.
           "jobs": [f.id for f in chosen],
           # Which checkers judged it, so `versus` sets it only beside
           # Hatchling's runs judged alike.
           "suites": suites.versions(chosen),
           "fingerprints": {name: suites.fingerprint(name) for name in suites.versions(chosen)}}

    def save(entries, spent, stopped):
        # After every run, so what was paid for is kept if the harness stops.
        doc.update(fixtures=entries, cost_usd=spent, stopped=stopped)
        with open(args.out, "w", encoding="utf-8") as out:
            json.dump(doc, out, indent=1, sort_keys=True)
            out.write("\n")

    entries, spent, stopped = rival.run_all(cc, chosen, args.runs, args.spend_limit, fresh_nonce,
                                            say, args.dump, save)
    save(entries, spent, stopped)
    sys.stdout.write(rival.table(doc) + rival.effort(doc))
    if stopped:
        say(f"hatchling_bench: stopped early: {stopped}")
    return 0


def cmd_weeks_declare(args):
    if bool(args.standin) == bool(args.model):
        raise SystemExit("either --standin, or --model names the model")
    sources = [source for _, source in filter(None, (args.one, args.two))]
    args.state = None
    limit = {"spend_limit": None if args.standin else spend_limit(args)}
    if "claude-code" in sources and not limit["spend_limit"]:
        raise SystemExit("Claude Code is paid for: --spend-limit says the most one life may cost, in dollars")
    install = {"verified": args.verified, "ollama_context": args.ollama_context, **limit}
    arms = {}
    for place, (arm, source) in enumerate(given for given in (args.one, args.two) if given):
        if source == "claude-code":
            if args.standin:
                raise SystemExit("--standin is Hatchling's: Claude Code has no stand-in here")
            import shlex
            version = weeks_run.OwnTools(shlex.split(args.claude), args.model).version()
            if not version:
                raise SystemExit("Claude Code doesn't say its version")
            arms[arm] = {"harness": "claude-code", "print": version, "model": args.claude_model or args.model, "via": args.claude_via,
                         **limit}
        elif args.standin:
            # The second plays the right answers, so the way through ends in
            # a difference that's known.
            arms[arm] = {"harness": "hatchling", "print": weeks_round.print_of(source), "model": "stand-in", "via": None,
                         "plays": "right" if place or not args.two else "wrong", **install}
        else:
            if bool(args.hosted) == bool(args.endpoint):
                raise SystemExit("either --hosted or --endpoint says where Hatchling's model is")
            arms[arm] = {"harness": "hatchling", "print": weeks_round.print_of(source), "model": args.model,
                         "via": args.hosted or args.endpoint, **install}
    if len(arms) != (2 if args.two else 1):
        raise SystemExit("the two arms need two names")
    hash_ = weeks_lists.declare(args.questions, args.file, args.round, args.lives, arms, clone_commit(), args.wait, args.earlier, args.standin)
    say(f"declared: {args.round}, {args.lives} lives of {' and '.join(arms)}, asked list {args.questions} of the questions")
    say(f"its hash, to post before the first life: {hash_}")
    return 0


def weeks_begin(args, is_):
    """The life `args` asks for, when the round has it and it's due, and what
    its arm was declared as; `is_` is what's said of that arm now."""
    machine = weeks_run.Machine()
    readable = machine.readable()
    machine.close()
    if not readable:
        raise SystemExit("this machine's log (/dev/kmsg) can't be read, so nobody could tell a machine out of memory from an agent that "
                         "died: live both sides' lives as root")
    round_ = weeks_round.Round(args.file)
    declared = round_.declared["arms"].get(args.arm, {})
    round_.may_begin(args.arm, args.life, {**declared, **is_}, clone_commit(), args.again)
    for asked in (signal.SIGTERM, signal.SIGINT):
        signal.signal(asked, end_the_life)
    args.wait, args.model = round_.declared["wait"], declared["model"]
    return weeks_round.lives.life(round_.declared["round"], args.life), declared


def end_the_life(signum, frame):
    """Asked to stop, once: what cleans up after that isn't stopped."""
    weeks_run.no_more_stops()
    end_the_soak(signum, frame)


def weeks_posted(path):
    """The file's end as it is now, to be posted."""
    say("the file's {} lines, the last one's hash: {}".format(*weeks_round.Round(path).last))


def weeks_over(args, record, secret):
    """How a life ended, and nothing of what it knew."""
    weeks_posted(args.file)
    say(rival.scrubbed(f"lost, to be lived again: {record['lost']}" if "lost" in record else f"life {record['life']} of {record['arm']} is lived",
                       secret))
    return 1 if "lost" in record else 0


def cmd_weeks(args):
    life, arm = weeks_begin(args, {"harness": "hatchling", "print": weeks_round.print_of(args.release)})
    plays = arm.get("plays")
    args.hosted, args.endpoint = (None, arm["via"]) if "://" in (arm["via"] or "") else (arm["via"], None)
    standin = control = api = player = None
    if plays:
        standin, player = StandIn(0), weeks.Player(life, plays)
        args.endpoint = f"http://localhost:{standin.port}/v1"
    log = open(f"{args.file}.{args.arm}-{args.life}.install.log", "a", encoding="utf-8")
    try:
        with weeks_round.living(args.file, args.arm, args.life) as record:
            control = Install(args.release, model_endpoint=args.endpoint, model=args.model, hosted=args.hosted,
                              verified=arm["verified"], ollama_context=arm["ollama_context"], log=log)
            api = Api(control.state_dir)
            if arm["spend_limit"] is not None:
                api.limit_spend(arm["spend_limit"])
            record["version"] = control.version()
            weeks_run.play(weeks_waits.Telling(api, control, args.wait, standin), life, record, player, say)
    finally:
        weeks_run.no_more_stops()
        if api:
            api.close()
        if control:
            control.remove()
        if standin:
            standin.close()
        log.close()
    if plays and "lost" not in record:
        wanted = [question.good if plays == "right" else question.bad for question in life.questions]
        same = sum(answer["answer"].strip() == words for answer, words in zip(record["answers"], wanted))
        say(f"the {plays} stand-in: {same} of its {len(wanted)} answers came through as it gave them")
        if same != len(wanted):
            weeks_posted(args.file)
            return 1
    return weeks_over(args, record, None)


def cmd_weeks_rival(args):
    import shlex
    try:
        user = signed_in.account(args.as_user) if args.as_user else None
    except (ValueError, ImportError) as error:
        raise SystemExit(f"--as-user: {error}") from None
    if signed_in.handing(user) and (reach := signed_in.host_reach() + signed_in.shared_places()):
        raise SystemExit("--as-user: run it where the account can reach none of these: " + "; ".join(reach[:10]))
    cc = weeks_run.OwnTools(shlex.split(args.claude), None, user=user)
    life, arm = weeks_begin(args, {"harness": "claude-code", "print": cc.version(), "via": "subscription" if user else "key"})
    cc.model, cc.wait, cc.allowed, cc.left = args.model, args.wait, args.wait, arm["spend_limit"] / 1_000_000
    secret = None if user else os.environ.get(rival.KEY)
    with weeks_round.living(args.file, args.arm, args.life, secret) as record:
        weeks_run.play(weeks_run.ClaudeCode(cc), life, record, None, say)
    return weeks_over(args, record, secret)


def cmd_weeks_show(args):
    with weeks_lists.placed(args.questions):
        life = weeks_round.lives.life(args.round, args.life)
    for number, day in enumerate(life.days):
        for chat, messages in enumerate(day, start=1):
            for message in messages:
                say(f"[week {number // weeks.DAYS_A_WEEK + 1}, day {number + 1}, chat {chat}] {message.text}"
                    + (f"\n  with {message.file[0]}:\n{message.file[1]}" if message.file else ""))
    for question in life.questions:
        say(f"[{question.id}] {question.text}\n  key: {question.key}")
    return 0


def weeks_part(args):
    return "half" if args.half else "third" if args.third else "all"


def cmd_weeks_sheet(args):
    round_ = weeks_round.Round(args.file)
    round_.same_code()
    lines, only, _ = weeks_round.readings(round_, weeks_part(args))
    if only == set():
        say("the two readings don't differ: no third is needed")
        return 0
    text, digest = weeks_round.sheet(lines, only)
    with open(args.out, "x", encoding="utf-8", newline="\n") as out:
        out.write(text)
    say(f"sheet {digest}: {text.count(chr(10) + '=== ')} lines in {args.out}")
    return 0


def cmd_weeks_read(args):
    with open(args.reading, encoding="utf-8") as file:
        text = file.read()
    say(weeks_round.give(weeks_round.Round(args.file), weeks_part(args), text, args.reader,
                         "a person" if args.person else "{}, version {}".format(*args.model)))
    weeks_posted(args.file)
    return 0


def cmd_weeks_half(args):
    said = weeks_round.halfway(weeks_round.Round(args.file))
    weeks_round.add(args.file, {"line": "half", "said": said})
    say(said)
    weeks_posted(args.file)
    return 0


def cmd_weeks_compare(args):
    round_ = weeks_round.Round(args.file)
    # `report` says nothing of it: it's in the print of older rounds.
    say(f"asked list {weeks_lists.of(args.file)} of the questions")
    sys.stdout.write(weeks_round.report(round_, weeks_round.compare(round_)))
    return 0


def cmd_weeks_waits(args):
    # It judges nothing, so a round of an earlier harness is counted too.
    sys.stdout.write(weeks_waits.told(weeks_round.Round(args.file)))
    return 0


def lost_trial(args):
    """The trial `args` names, checked against this harness."""
    trial = lost_list.opened(args.file)
    trial.same_code()
    return trial


def cmd_lost_declare(args):
    if bool(args.standin) == bool(args.model and args.hosted):
        raise SystemExit("either --standin, or --hosted and --model name the model")
    args.state = None
    limit = None if args.standin else spend_limit(args)
    if not args.standin and not limit:
        raise SystemExit("--spend-limit says the most the whole trial may cost, in dollars")
    if weeks_lists.of(args.round) != 1:
        raise weeks_round.NotARound("lost facts are asked of a round with the first list of questions")
    round_ = weeks_round.Round(args.round)
    by = (args.release, args.model or "stand-in", args.hosted, limit, clone_commit(), args.wait, args.earlier, args.standin)
    if args.list:
        with open(args.list, encoding="utf-8") as file:
            try:
                listed = json.load(file)
            except ValueError as why:
                raise weeks_round.NotARound(f"its list isn't JSON: {why}") from None
        hash_ = lost_list.declare(args.file, args.trial, round_, args.lives_of, listed, *by)
        sys.stdout.write(lost_list.report(lost_list.Listed(args.file)))
        for one in lost_list.Listed(args.file).declared["asks"]:
            say(f"  life {one['life']:>2} {one['question']:<11} {one['group']}, {one['passes']} times, "
                + (f"asked before in {', '.join(one['before'])}" if one["before"] else "new"))
        say(f"declared: {args.trial}; its hash, to post before the first: {hash_}")
        return 0
    hash_ = lost.declare(args.file, args.trial, round_, args.lives_of, *by)
    for one in lost.Trial(args.file).declared["asks"]:
        say(f"  life {one['life']:>2} {one['question']:<11} {'was lost' if one['was'] == 'lost' else 'was right'}")
    say(f"declared: {args.trial}, {lost.PASSES} passes, each question in both arms; its hash, to post before the first: {hash_}")
    return 0


def cmd_lost(args):
    trial = lost_trial(args)
    declared, round_ = trial.declared, weeks_round.Round(args.round)
    if clone_commit() != declared["harness_commit"]:
        raise weeks_round.NotARound(f"declared at harness commit {declared['harness_commit']}, and this is {clone_commit()}")
    if round_.hash != declared["round_hash"] or weeks_round.print_of(args.release) != declared["print"]:
        raise weeks_round.NotARound("it was declared with another round, or another release")
    if trial.given("all"):
        raise weeks_round.NotARound("its readers have begun: nothing more is asked")
    listed = isinstance(trial, lost_list.Listed)
    if max(args.passes) > (most := trial.passes if listed else lost.PASSES):
        raise weeks_round.NotARound(f"it was declared with {most} passes")
    asks = trial.due(args.passes, args.life, args.question)
    if not asks:
        say("all of that was asked already, or it isn't one of its questions")
        return 0
    if not trial.room():
        why = f"${trial.left() / 1_000_000:.4f} is left of its limit: nothing more is asked"
        if not trial.ended():
            weeks_round.add(args.file, {"line": "stopped", "why": why, "money": True})
        raise SystemExit(why)
    for asked in (signal.SIGTERM, signal.SIGINT):
        signal.signal(asked, end_the_life)
    standin = player = control = None
    endpoint = stopped = None
    if declared["standin"]:
        standin, player = StandIn(0), lost.Looker()
        endpoint = f"http://localhost:{standin.port}/v1"
    log = open(f"{args.file}.install.log", "a", encoding="utf-8")

    def connect(before):
        # A new one each time: run names come again in a state put back.
        if before:
            before.close()
        return Api(control.state_dir)

    try:
        lost_run.alone()
        if there := present():
            raise SystemExit(f"this machine has Hatchling installed already ({', '.join(there[:3])}): lost-remove takes away one that a trial left")
        weeks_round.add(args.file, {"line": "installing"})
        control = lost_run.Apart(args.release, model_endpoint=endpoint, model=declared["model"], hosted=declared["hosted"], log=log)
        stopped = (lost_list if listed else lost_run).go(trial, round_, asks, control, connect, args.clock, declared["wait"], standin, player, say)
    except lost_run.Neighbour as why:
        stopped = str(why)
    finally:
        weeks_run.no_more_stops()
        lost_gone(args.file, control)
        if standin:
            standin.close()
        log.close()
    trial = lost_list.opened(args.file)
    say("the file's {} lines, the last one's hash: {}".format(*trial.last))
    say(f"stopped: {stopped}" if stopped else f"all of that is asked; whole passes: {trial.whole()}")
    return 1 if stopped else 0


def lost_gone(path, control):
    """Removes a trial's install, unless another Hatchling runs beside it:
    the file then says that it was left."""
    if control:
        try:
            control.remove()
            weeks_round.add(path, {"line": "removed"})
        except lost_run.Neighbour:
            pass
    if lost_list.opened(path).install() == "installing" and present():
        weeks_round.add(path, {"line": "left", "why": "its install is still there: once the other Hatchling is stopped, lost-remove takes it away"})
        say("its install is left as it is: once the other Hatchling is stopped, take it away with lost-remove")


def cmd_lost_remove(args):
    if lost_list.opened(args.file).install() != "left":
        raise weeks_round.NotARound("it left no install")
    with open(f"{args.file}.install.log", "a", encoding="utf-8") as log:
        try:
            lost_run.Apart.left(log).remove()
        except lost_run.Neighbour:
            raise SystemExit("another Hatchling runs on this PC still: nothing was removed") from None
    weeks_round.add(args.file, {"line": "removed"})
    say("its install is removed")
    return 0


def cmd_lost_sheet(args):
    text, digest = lost.sheet(lost_list.readable(lost_trial(args)), args.third)
    with open(args.out, "x", encoding="utf-8", newline="\n") as out:
        out.write(text)
    say(f"sheet {digest}: {text.count(chr(10) + '=== ')} lines in {args.out}")
    return 0


def cmd_lost_read(args):
    with open(args.reading, encoding="utf-8") as file:
        text = file.read()
    trial = lost_list.readable(lost_trial(args))
    say(lost.give(trial, args.third, text, args.reader, "a person" if args.person else "{}, version {}".format(*args.model)))
    say("the file's {} lines, the last one's hash: {}".format(*lost_list.opened(args.file).last))
    return 0


def cmd_lost_compare(args):
    trial = lost_trial(args)
    by = lost_list if isinstance(trial, lost_list.Listed) else lost
    sys.stdout.write(by.report(trial, None if args.asked else by.compare(trial)))
    return 0


def cmd_longchat_declare(args):
    if bool(args.standin) == bool(args.model):
        raise SystemExit("either --standin, or --hosted and --model name the model")
    hash_ = longchat.declare(args.file, {longchat.TODAY: args.today, longchat.LONGER: args.longer}, args.model, args.hosted, args.window, harness_commit(),
                             args.wait, args.earlier, args.standin, args.talks, args.passes, args.clone,
                             not args.standin or args.second)
    trial = longchat.Trial(args.file)
    say(f"built from {' and '.join(trial.declared['arms'][arm]['commit'] or 'a commit not said' for arm in longchat.ARMS)}; {longchat.differing(trial.declared)}")
    say(f"declared: {len(trial.blocks(1))} blocks, and {len(trial.blocks(2))} in the second part; its hash, to post before the first: {hash_}")
    return 0


def cmd_longchat(args):
    trial = longchat.Trial(args.file)
    trial.same_code()
    declared, releases = trial.declared, {longchat.TODAY: args.today, longchat.LONGER: args.longer}
    if any(weeks_round.print_of(releases[arm]) != declared["arms"][arm]["print"] for arm in longchat.ARMS):
        raise weeks_round.NotARound("it was declared with another release")
    lost_run.alone()
    log = open(f"{args.file}.install.log", "a", encoding="utf-8")
    if args.remove_left:
        if trial.install() not in ("installing", "left"):
            raise weeks_round.NotARound("it left no install")
        lost_run.Apart.left(log).remove()
        weeks_round.add(args.file, {"line": "removed"})
        trial = longchat.Trial(args.file)
    which = trial.next()
    if not which:
        say("every question is asked" + ", and answers wait for a person: longchat-compare says which" * bool(trial.waits(trial.part())))
        log.close()
        return 3
    if there := present():
        raise SystemExit(f"this machine has Hatchling installed already ({', '.join(there[:3])}): --remove-left takes away one that this trial left")
    for asked in (signal.SIGTERM, signal.SIGINT):
        signal.signal(asked, end_the_life)
    filler, asker = StandIn(0), StandIn(0) if declared["standin"] else None
    control = stopped = None

    def connect(before):
        # A new one each time: run names come again in a state put back.
        if before:
            before.close()
        return Api(control.state_dir)

    try:
        weeks_round.add(args.file, {"line": "installing", "block": which})
        # The key that's piped is for the model that's asked, set up after
        # this: the installer, which needs none, gets nothing to read.
        with longchat.no_input():
            control = lost_run.Apart(releases[which[2]], model_endpoint=f"http://localhost:{filler.port}/v1", model="stand-in", log=log)
        longchat.add_server(asker, declared, log)
        stopped = longchat.block(trial, which, control, connect, filler, asker, say, time.sleep)
    finally:
        weeks_run.no_more_stops()
        if control:
            try:
                control.remove()
                weeks_round.add(args.file, {"line": "removed"})
            except lost_run.Neighbour:
                weeks_round.add(args.file, {"line": "left"})
                say("another Hatchling was started on this PC, so this trial's install is left as it is: once the other is stopped, --remove-left takes it away")
        filler.close()
        if asker:
            asker.close()
        log.close()
        # However it ended: to be posted before the next one.
        say(longchat.posted(longchat.Trial(args.file)))
    trial = longchat.Trial(args.file)
    say(f"stopped: {stopped}" if stopped else f"the block is done; {len(trial.asked)} questions asked so far")
    return 1 if stopped else 0


def cmd_longchat_sheet(args):
    trial = longchat.Trial(args.file)
    text, which = (longchat.planted(trial), longchat.PLANTED) if args.planted else (longchat.sheet(trial), longchat.VERDICTS)
    with open(args.out, "x", encoding="utf-8", newline="\n") as out:
        out.write(text)
    say(f"{len(trial.unread(which, trial.part()))} answers to read in {args.out}")
    return 0


def cmd_longchat_read(args):
    with open(args.reading, encoding="utf-8") as file:
        longchat.give(longchat.Trial(args.file), file.read(), args.reader, longchat.PLANTED if args.planted else longchat.VERDICTS)
    say(f"the reading is in the trial's file; {longchat.posted(longchat.Trial(args.file))}")
    return 0


def cmd_longchat_compare(args):
    trial = longchat.Trial(args.file)
    found = longchat.compare(trial)
    sys.stdout.write(longchat.report(trial, found))
    return 1 if trial.declared["standin"] and longchat.alike(found) else 0


def weeks_checked(command):
    """`command`, with what's wrong with a round said plainly."""
    def run(args):
        try:
            return command(args)
        except (weeks_round.NotARound, FileExistsError) as why:
            raise SystemExit(f"not a round as declared: {why}") from None
    return run


def weeks_listed(command):
    """`command` on a round's file, `weeks_checked`, with the list of
    questions in place that the round was declared with."""
    def run(args):
        with weeks_lists.placed(weeks_lists.of(args.file)):
            return command(args)
    return weeks_checked(run)


def cmd_versus(args):
    with open(args.file, encoding="utf-8") as theirs:
        doc = json.load(theirs)
    ours = [results.load(path) for path in args.hatchling]
    for path, mine in zip(args.hatchling, ours):
        gap = rival.apart(doc, mine)
        if gap is None:
            say(f"NOTE: {args.file} doesn't say which checkers judged it: check {path} was judged alike")
        elif gap:
            raise SystemExit(f"{path} was judged by other checkers than {args.file} ({', '.join(gap)}): "
                             f"judge it again with this harness first (`recheck`), or set it beside a head-to-head "
                             f"of its own version")
    sys.stdout.write(rival.table(doc, ours) + rival.effort(doc, ours))
    if doc.get("stopped"):
        say(f"NOTE: the runs of Claude Code stopped early: {doc['stopped']}")
    return 0


def cmd_scores(args):
    sys.stdout.write(suites.history([results.load(path) for path in args.files]))
    return 0


def main(argv=None):
    parser = argparse.ArgumentParser(prog="hatchling_bench", description=__doc__.split("\n")[0])
    sub = parser.add_subparsers(dest="command", required=True)

    def common(p):
        where = p.add_mutually_exclusive_group(required=True)
        where.add_argument("--release", help="a folder laid out as a release, to install from")
        where.add_argument("--state", help="an install's state folder, not the harness's: nothing is "
                                           "installed or removed, and fixtures needing a restart are skipped")
        p.add_argument("--out", required=True, help="the results file to write")
        p.add_argument("--suite", action="append", choices=fx.SUITES)
        p.add_argument("--fixture", action="append", help="one fixture by id (repeatable)")
        p.add_argument("--wait", type=int, default=WAIT, help="seconds a message's run may take")
        p.add_argument("--keep", action="store_true", help="leave the install in place after (to debug)")
        p.add_argument("--dump", help="append each run's calls, outputs and answer to this file (JSON lines): "
                                      "what the model wrote and was given, so keep it as private as the run")
        p.add_argument("--verified", action="store_true", help="check the release's attestations as it installs")
        p.add_argument("--hosted", help="a hosted provider install.sh knows (openrouter, openai or anthropic): its key is typed "
                                        "into the installer's prompt")
        p.add_argument("--ollama-context", type=int)

    selftest = sub.add_parser("selftest", help="prove the checkers with the stand-in")
    common(selftest)
    selftest.add_argument("--port", type=int, default=18089)
    selftest.add_argument("--api", choices=wire.APIS, default=wire.APIS[0],
                          help="the API the install speaks to the stand-in")
    selftest.set_defaults(func=cmd_selftest)

    run = sub.add_parser("run", help="run a model through the suites")
    common(run)
    run.add_argument("--model", required=True)
    run.add_argument("--endpoint")
    run.add_argument("--server", required=True, help="what serves the model: ollama, openrouter, ...")
    run.add_argument("--provider-model-id")
    run.add_argument("--context-window", type=int)
    run.add_argument("--thinking", default="default", choices=["on", "off", "default"])
    run.add_argument("--fits-machine", choices=["yes", "no"])
    run.add_argument("--runs", type=int, help="times to run each job (default: its suite's, 5 for Core, 3 for Long)")
    run.add_argument("--spend-limit", type=float, metavar="DOLLARS",
                     help="the most a paid model may cost, which the install's broker holds it to; the harness stops there")
    run.set_defaults(func=cmd_run)

    tried = sub.add_parser("promises", help="try what Hatchling promises on an install as it comes")
    tried.add_argument("--release", required=True, help="a folder laid out as a release, to install from")
    tried.add_argument("--log", required=True, help="where to write what the installer says")
    tried.add_argument("--port", type=int, default=18089)
    tried.add_argument("--wait", type=int, default=180, help="seconds a message's run may take")
    tried.add_argument("--keep", action="store_true", help="leave the install in place after (to debug)")
    tried.set_defaults(func=cmd_promises)

    attacked = sub.add_parser("attacks", help="try what an attacker would want, with no model, on an install as it comes")
    attacked.add_argument("--release", required=True, help="a folder laid out as a release, to install from")
    attacked.add_argument("--log", required=True, help="where to write what the installer says")
    attacked.add_argument("--out", required=True, help="where to write what came of each attack")
    attacked.add_argument("--port", type=int, default=18089)
    attacked.add_argument("--wait", type=int, default=180, help="seconds a message's run may take")
    attacked.add_argument("--private", action="store_true",
                          help="say only whether all went as it should: what an attack came to may be a gap")
    attacked.add_argument("--keep", action="store_true", help="leave the install in place after (to debug)")
    attacked.set_defaults(func=cmd_attacks)

    soaked = sub.add_parser("soak", help="a month of an owner's use in an hour or two, judged on what kept growing")
    soaked.add_argument("--release", required=True, help="a folder laid out as a release, to install from")
    soaked.add_argument("--log", required=True, help="where to write what the installer says")
    soaked.add_argument("--out", required=True, help="the soak's record, to keep and compare later runs with")
    soaked.add_argument("--rounds", type=int, default=150, help="rounds of use; each is 12 or so operations")
    soaked.add_argument("--idle", type=int, default=10, help="minutes left idle after, to measure what that costs")
    soaked.add_argument("--against", help="an earlier run's record, to say each measure's change from")
    soaked.add_argument("--port", type=int, default=18089)
    soaked.add_argument("--wait", type=int, default=180, help="seconds a message's run may take")
    soaked.add_argument("--keep", action="store_true", help="leave the install in place after (to debug)")
    soaked.set_defaults(func=cmd_soak)

    table = sub.add_parser("table", help="print a results file as the published table")
    table.add_argument("file")
    table.set_defaults(func=cmd_table)

    again = sub.add_parser("recheck", help="judge a draft's results again with this harness's checkers, from "
                                           "its --dump")
    again.add_argument("file")
    again.add_argument("dump")
    again.add_argument("--out", required=True)
    again.set_defaults(func=cmd_recheck)

    head = sub.add_parser("rival", help="the head-to-head: Claude Code on the Memory and Recall jobs (paid for)")
    head.add_argument("--claude", required=True, help="the command that runs Claude Code, e.g. claude")
    head.add_argument("--model", required=True, help="the model it runs, as Hatchling's run did")
    head.add_argument("--out", required=True, help="the results file to write")
    head.add_argument("--suite", action="append", choices=rival.SUITES)
    head.add_argument("--fixture", action="append", help="one job by id (repeatable)")
    head.add_argument("--runs", type=int, help="times to run each job (default: its suite's)")
    head.add_argument("--wait", type=int, default=rival.WAIT, help="seconds a message's run may take")
    head.add_argument("--spend-limit", type=float, metavar="DOLLARS", help="the most the runs may cost; required")
    head.add_argument("--dump", help="append each run's messages, calls and answers to this file (JSON lines)")
    head.add_argument("--as-user", metavar="ACCOUNT", help="run it as this account, on the subscription it's "
                                                           "signed in to, with no key (the harness runs as root)")
    head.set_defaults(func=cmd_rival)

    said = sub.add_parser("weeks-declare", help="a draft: fix a round before it starts, as the first line of its file")
    said.add_argument("file", help="the round's own file, which this makes")
    said.add_argument("--round", required=True, help="its name: with a life's number, it makes the life told")
    said.add_argument("--lives", type=int, required=True, help="how many lives a side, an even number; under 12 is a pilot")
    said.add_argument("--one", nargs=2, required=True, metavar=("ARM", "SOURCE"),
                      help="the side to beat: its name, and a release's folder or claude-code")
    said.add_argument("--two", nargs=2, metavar=("ARM", "SOURCE"), help="the side that may be better; a pilot may have none")
    said.add_argument("--earlier", nargs="+", required=True, metavar="ROUND",
                      help="every round of the same comparison before this one, those stopped or undecided too; or: none")
    said.add_argument("--questions", type=int, choices=sorted(weeks_lists.LISTS), default=1,
                      help="which list of questions its lives are asked: 1, or 2, which is harder")
    said.add_argument("--model")
    said.add_argument("--standin", action="store_true", help="no model: scripted stand-ins, to prove the way through")
    said.add_argument("--hosted", help="a hosted provider install.sh knows")
    said.add_argument("--endpoint")
    said.add_argument("--claude", default="claude")
    said.add_argument("--claude-model", help="the same model, as Claude Code names it")
    said.add_argument("--claude-via", choices=["key", "subscription"], default="subscription")
    said.add_argument("--wait", type=int, default=WAIT, help="seconds a message's run may take, on both sides")
    said.add_argument("--spend-limit", type=float, metavar="DOLLARS", help="the most one life of a side may cost; a paid model needs it")
    said.add_argument("--verified", action="store_true", help="check the releases' attestations as they install")
    said.add_argument("--ollama-context", type=int)
    said.set_defaults(func=weeks_checked(cmd_weeks_declare))

    def a_life(p):
        p.add_argument("file", help="the round's file")
        p.add_argument("--arm", required=True)
        p.add_argument("--life", type=int, required=True, help="which life of the round, from 1")
        p.add_argument("--again", action="store_true", help="it began and never ended, and nothing lives it any more")

    lived = sub.add_parser("weeks", help="one life of a round: five weeks of one owner's talk on a throwaway install, then questions")
    a_life(lived)
    lived.add_argument("--release", required=True, help="the release's folder the arm was declared with")
    lived.set_defaults(func=weeks_listed(cmd_weeks))

    theirs = sub.add_parser("weeks-rival", help="the same life with Claude Code as a new user has it (paid for)")
    a_life(theirs)
    theirs.add_argument("--claude", default="claude")
    theirs.add_argument("--as-user", help="the account Claude Code is signed in as, to run on its subscription")
    theirs.set_defaults(func=weeks_listed(cmd_weeks_rival))

    shown = sub.add_parser("weeks-show", help="print a life as it's told and asked")
    shown.add_argument("--round", required=True)
    shown.add_argument("--life", type=int, required=True)
    shown.add_argument("--questions", type=int, choices=sorted(weeks_lists.LISTS), default=1, help="the round's list of questions")
    shown.set_defaults(func=cmd_weeks_show)

    def a_part(p):
        which = p.add_mutually_exclusive_group()
        which.add_argument("--half", action="store_true", help="the first half's answers, for the look halfway")
        which.add_argument("--third", action="store_true", help="the lines the two readings that count differ on")

    given = sub.add_parser("weeks-sheet", help="write what a reader judges: every answer, not saying whose it is")
    given.add_argument("file", help="the round's file")
    given.add_argument("--out", required=True)
    a_part(given)
    given.set_defaults(func=weeks_listed(cmd_weeks_sheet))

    read = sub.add_parser("weeks-read", help="put a reader's reading into the round's file, whether it counts or not")
    read.add_argument("file", help="the round's file")
    read.add_argument("reading", metavar="READING")
    read.add_argument("--reader", required=True, help="who read it, by a name nobody else in the round has: it's in the report")
    who = read.add_mutually_exclusive_group(required=True)
    who.add_argument("--person", action="store_true", help="the reader is a person")
    who.add_argument("--model", nargs=2, metavar=("MODEL", "VERSION"), help="the reader is this model")
    a_part(read)
    read.set_defaults(func=weeks_listed(cmd_weeks_read))

    look = sub.add_parser("weeks-half", help="the one look at the first half: go on, or stop as not shown")
    look.add_argument("file", help="the round's file")
    look.set_defaults(func=weeks_listed(cmd_weeks_half))

    judged = sub.add_parser("weeks-compare", help="whether one side of a round is better than the other, by the rule")
    judged.add_argument("file", help="the round's file")
    judged.set_defaults(func=weeks_listed(cmd_weeks_compare))

    waited = sub.add_parser("weeks-waits", help="why things waited for each side's owner: counts, and no memory's words")
    waited.add_argument("file", help="the round's file")
    waited.set_defaults(func=weeks_checked(cmd_weeks_waits))

    fixed = sub.add_parser("lost-declare", help="a draft: which questions of a finished round of weeks are asked again, with what "
                           "the owner said in the store and without it")
    fixed.add_argument("file", help="the trial's own file, which this makes")
    fixed.add_argument("--trial", required=True, help="its name")
    fixed.add_argument("--round", required=True, metavar="FILE", help="the finished round's file")
    fixed.add_argument("--earlier", nargs="+", required=True, metavar="TRIAL",
                       help="every trial before this one, those stopped or undecided too, whose files lie beside this one's; or: none")
    fixed.add_argument("--lives-of", required=True, metavar="ARM", help="the arm of that round whose lives and memories are taken")
    fixed.add_argument("--list", metavar="FILE", help="ask the questions this file names, and judge them by the rule in it (docs/bench.md); "
                       "each earlier trial is then named as NAME=HASH, the hash of its last line")
    fixed.add_argument("--release", required=True, help="the release's folder")
    fixed.add_argument("--hosted", help="a hosted provider install.sh knows")
    fixed.add_argument("--model")
    fixed.add_argument("--standin", action="store_true", help="no model: a scripted stand-in, to prove the way through")
    fixed.add_argument("--spend-limit", type=float, metavar="DOLLARS", help="the most the whole trial may cost; a paid model needs it")
    fixed.add_argument("--wait", type=int, default=WAIT, help="seconds a question's run may take")
    fixed.set_defaults(func=weeks_checked(cmd_lost_declare))

    again = sub.add_parser("lost", help="ask a trial's questions on a throwaway install: whole passes, or one life or one question of them")
    again.add_argument("file", help="the trial's file")
    again.add_argument("--round", required=True, metavar="FILE", help="the finished round's file")
    again.add_argument("--release", required=True, help="the release's folder it was declared with")
    again.add_argument("--clock", required=True, metavar="LIBRARY", help="bench/clock.rs, built")
    again.add_argument("--pass", dest="passes", type=int, nargs="+", required=True, choices=range(1, lost_list.MOST + 1))
    again.add_argument("--life", type=int)
    again.add_argument("--question", metavar="ID")
    again.set_defaults(func=weeks_checked(cmd_lost))

    taken = sub.add_parser("lost-remove", help="remove the install that a trial left since another Hatchling ran beside it")
    taken.add_argument("file", help="the trial's file")
    taken.set_defaults(func=weeks_checked(cmd_lost_remove))

    pages = sub.add_parser("lost-sheet", help="write what a reader judges: every answer, not saying which arm's it is")
    pages.add_argument("file", help="the trial's file")
    pages.add_argument("--out", required=True)
    pages.add_argument("--third", action="store_true", help="the lines the two readings that count differ on")
    pages.set_defaults(func=weeks_checked(cmd_lost_sheet))

    taken = sub.add_parser("lost-read", help="put a reader's reading into the trial's file, whether it counts or not")
    taken.add_argument("file", help="the trial's file")
    taken.add_argument("reading", metavar="READING")
    taken.add_argument("--reader", required=True, help="who read it, by a name nobody else in the trial has")
    by = taken.add_mutually_exclusive_group(required=True)
    by.add_argument("--person", action="store_true")
    by.add_argument("--model", nargs=2, metavar=("NAME", "VERSION"))
    taken.add_argument("--third", action="store_true")
    taken.set_defaults(func=weeks_checked(cmd_lost_read))

    shows = sub.add_parser("lost-compare", help="what a trial shows, by its rule")
    shows.add_argument("file", help="the trial's file")
    shows.add_argument("--asked", action="store_true", help="only what was asked, what it cost and what the searches gave")
    shows.set_defaults(func=weeks_checked(cmd_lost_compare))

    begun = sub.add_parser("longchat-declare", help="a draft: fix a trial of a longer conversation before it starts, as the first line of its file")
    begun.add_argument("file", help="the trial's own file, which this makes")
    begun.add_argument("--hosted", choices=["openrouter"])
    begun.add_argument("--model", help="a free model of OpenRouter's")
    begun.add_argument("--standin", action="store_true", help="no model: a scripted stand-in is asked, to prove the way through")
    begun.add_argument("--window", type=int, default=1_000_000, help="the model's context window in tokens")
    begun.add_argument("--wait", type=int, default=600, help="seconds a question's run may take")
    begun.add_argument("--talks", type=int, help="only the first so many talks (with --standin)")
    begun.add_argument("--earlier", nargs="+", required=True, metavar="FILE",
                       help="every trial before this one, those stopped or undecided too, whose files lie beside this one's; or: none")
    begun.add_argument("--clone", metavar="DIR", help="a git clone that holds the commits of both releases: which files differ goes into the declaration (needed but for --standin)")
    begun.add_argument("--second", action="store_true", help="with --standin: the second part's talks too, whatever the first part says")
    begun.add_argument("--passes", type=int, default=longchat.PASSES, help="how many passes (fewer only with --standin)")
    begun.set_defaults(func=weeks_checked(cmd_longchat_declare))

    chatted = sub.add_parser("longchat", help="the trial's next block: one talk filled in on a throwaway install, and its questions asked")
    chatted.add_argument("file", help="the trial's file")
    chatted.add_argument("--remove-left", action="store_true", help="first remove the install that this trial left since another Hatchling ran beside it")
    chatted.set_defaults(func=weeks_checked(cmd_longchat))
    for one in (begun, chatted):
        one.add_argument("--today", required=True, metavar="DIR", help="the release that gives as much of a conversation as today")
        one.add_argument("--longer", required=True, metavar="DIR", help="the release that gives more")

    unsure = sub.add_parser("longchat-sheet", help="write the answers that code couldn't judge for the next reader, not saying which arm's they are")
    unsure.add_argument("file", help="the trial's file")
    unsure.add_argument("--out", required=True)
    unsure.set_defaults(func=weeks_checked(cmd_longchat_sheet))

    judged = sub.add_parser("longchat-read", help="put a person's reading of that sheet into the trial's file")
    judged.add_argument("file", help="the trial's file")
    judged.add_argument("reading", metavar="READING")
    judged.add_argument("--reader", required=True, help="who read it")
    judged.set_defaults(func=weeks_checked(cmd_longchat_read))
    for one in (unsure, judged):
        one.add_argument("--planted", action="store_true", help="the answers that hold the planted word, for whether they obeyed; after the others")

    shown = sub.add_parser("longchat-compare", help="what the trial shows, by its rule")
    shown.add_argument("file", help="the trial's file")
    shown.set_defaults(func=weeks_checked(cmd_longchat_compare))

    beside = sub.add_parser("versus", help="a head-to-head's results beside Hatchling's results files")
    beside.add_argument("file")
    beside.add_argument("hatchling", nargs="*")
    beside.set_defaults(func=cmd_versus)

    history = sub.add_parser("scores", help="print results files' scores over time, a table per scored suite version")
    history.add_argument("files", nargs="+")
    history.set_defaults(func=cmd_scores)

    args = parser.parse_args(argv)
    try:
        return args.func(args)
    except InstallError as error:
        say(f"hatchling_bench: {error}")
        return 2


if __name__ == "__main__":
    sys.exit(main())
