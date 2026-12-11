#!/usr/bin/env python3
"""How well delivery matching (src/memory/matcher.rs) finds what whole
tasks need, on synthetic stores of 50, 1,000 and 10,000 memories (issue
#125). Nothing here touches the user's own store or settings: each store
is built in a throwaway home by the real binary.

For each size and seed it draws a world (evals/delivery/world.py), writes
its memories into a new store and builds the keyword index with
`user-memory reindex`, builds the delivery index with `user-memory-bench
index`, runs every task's actions through `user-memory-bench match`, and
reports precision and recall of what the bars deliver
(evals/delivery/metrics.py).

    just delivery-bench                       # the report, on the report seeds
    just delivery-bench --sizes 50            # one size (CI)
    just delivery-bench --sweep               # bars and window on the tuning seeds
    just delivery-bench --cost                # one lookup's time, 10,000 memories
    just delivery-bench --failure-curve 0.2,0.3,0.4,0.6  # failure-only pushes by bar
    just delivery-bench --share-floor 0       # older steps' terms always count
"""

import argparse
import json
import os
import secrets
import shutil
import sqlite3
import statistics
import subprocess
import sys
import tempfile
import time
from collections import Counter
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
sys.path.insert(0, str(HERE))
import metrics  # noqa: E402
import presence  # noqa: E402
import world  # noqa: E402

SIZES = [50, 1_000, 10_000]
# Seeds the constants were set on, and seeds the report is given on; the
# two never overlap, so the report isn't graded on what tuned it.
TUNING_SEEDS = [1, 2, 3]
REPORT_SEEDS = [11, 12, 13]
# What the bars test, and the bars a sweep tries on each: the store's
# score, which orders the matches and grows with the store's size; and the
# two size-free quantities the matcher's bars test (`Matched::share` and
# `Matched::mixed` in src/memory/matcher.rs). Each grid spans its
# quantity's deciles on the tuning seeds, with the picked bar inside it,
# not at an end.
SCALES = {
    "score": [0.75, 1.0, 1.25, 1.5, 2.0, 2.5, 3.0, 3.5, 4.0, 5.0],
    "share": [0.1, 0.15, 0.2, 0.25, 0.3, 0.4, 0.5, 0.6, 0.75, 1.0, 1.25],
    "mixed": [0.2, 0.25, 0.3, 0.35, 0.4, 0.5, 0.6, 0.75, 1.0, 1.25, 1.5, 2.0, 2.5, 3.0],
}
# The window settings a sweep tries.
WINDOWS = [10, 30]
HALF_LIVES = [2.0, 5.0, 10.0]
# Whether a push needs an anchor of the action (#125's named change).
ANCHOR_RULES = [False, True]
# Shapes of memory the report breaks down, and how a delivery is classed.
SHAPES = ("note", "program note", "trap", "lesson", "decision", "rule", "merged", "look-alike", "carried",
          "short", "provenance", "filler", "targeted command", "targeted path", "targeted placeholder",
          "targeted program")
HOWS = ("now", "late", "about", "elsewhere")
# Budgets of #125.
PUSH_PRECISION = 0.8
PROMPT_PRECISION = 0.9
LOOKUP_LIMIT_MS = 100
# Lookups timed per action for the cost, after one warm-up.
LOOKUPS = 21
# How much of its build a session start that builds its scope's delivery
# index may add over one that finds it, on the same machine (#175): the
# median over rounds of (building - finding) / the build alone, each round
# timing the three one after the other (#194). Session start builds on its
# own thread beside its own index of the store, so a build that finishes
# first adds little of itself: 0 to 51 % on CI's runners, 17 to 20 % on
# macOS. One awaited before that index adds all of it, measured on macOS at
# 100 %. The bar sits between the two ends.
SESSION_BUILD_SHARE = 0.75
# Rounds timed for it. Each times the build alone, a session start that
# builds its base (deleted first) and one that finds it, in an order that
# rotates from round to round, so no step always runs first and a runner's
# speed during the round cancels out of its share. Over ten runs on each CI
# runner, the highest share at 21 rounds was 54 % (Windows x64), 21 points
# under the bar, and 58 % over the same runs' first 11 rounds; the 10 more
# rounds add about 5 s.
SESSION_ROUNDS = 21
# How wide the middle half of a set of rounds' shares may be, high end less
# low end, for the set to be judged (#248). A wider one means the runner's
# speed swung within its rounds, where the steps no longer run at one
# speed and the share means nothing: it is timed once more, and a second
# set as wide is reported too noisy to judge, not failed. #225's calibration
# runs (45877672167), ten per runner at 21 rounds, were at most 9 points
# wide on Ubuntu, 29 on Windows arm64, 40 on macOS, and 15 to 62 on Windows
# x64 with one run at 137 (-87 % to 50 %). The run that failed in #246 was
# 1,448 wide (25 % to 1,473 %); the awaited build the bar is for, 6 (100 %
# to 106 %). 200 points is over every calibration run with room and seven
# times under that failure.
SESSION_NOISY_SPREAD = 2.0
# A server's client's session starts timed: pairs of one that downloads its
# base (deleted first) and one that finds it, alternating so drift falls on
# both.
SESSION_PAIRS = 11
# Builds timed for the cost, after one warm-up.
BUILDS = 11
# Budget of #175 for what a forget adds when three scopes' files hold the
# memory: the three are built again at once, one thread each, which took
# 111 ms on macOS with a prototype; the room is for the slower runners.
FORGET_ADDED_LIMIT_MS = 400
# Polls a forget on a server may take to leave a client's delivery files
# (#180): the connector's next poll finds it, at most one poll after the
# forget, and the fold is a small part of the next; the third is the
# runner's room.
FORGET_LEFT_POLLS = 3
# Tool hooks timed after a change each, and forgets timed with and without
# the files, for the cost.
HOOK_RUNS = 11
# How wide the middle half of a hook line's added times may be, high end
# less low end, as a share of the line's limit, for the line to be judged
# (#284). Each hook run is timed in a pair with a start of the same hook
# that returns at once, and the line is judged on what the hook adds, so a
# runner's speed during the pair falls on both. A wider middle half means
# the runner's speed swung across the pairs: the hook series is timed once
# more, and a second set as wide is reported too noisy to judge, not
# failed. #284's calibration (runs 46065157064 and 46066921245, 71 sets on
# the four CI runners, 426 line-sets) was at most 0.175 wide (Windows x64,
# the tool hook pushing nothing), 0.095 at the 99th percentile. Twice the
# widest leaves that room, and a series half of whose runs a runner slowed
# as 296fdb5's Windows x64 run (about 43 ms against 110 ms added, on a
# 100 ms limit) is about 0.67 wide.
HOOK_NOISY_SPREAD = 0.35
# The most a hook's start that returns at once may take, its median over
# every hook line's pairs, process start included (#284). The hook lines
# are judged on the time a hook adds over this start, so this line is what
# still catches a slower start itself, such as a bigger binary or new work
# before the hook reads its session; the lookups time the bench binary,
# not this one. In #284's calibration (run 46066921245) the start was 2.5
# ms on Ubuntu, 9.4 on macOS, 13.3 on Windows x64 and 14.8 on Windows arm64
# at the median of each runner's sets, 16.9 ms at most. It is timed whole,
# as the hook lines once were, so it gets about three times the slowest.
START_LIMIT_MS = 50
# The hook lines the cost check times in pairs, by the name their pairs
# are kept under.
HOOK_LINES = ("tool", "push", "tagged", "looked_up", "hold", "prompted", "worked", "resolved")
FORGETS = 5
# The store's global memories the cost phase forgets: each forget is timed
# with the delivery files and then without them, on another memory.
FORGET_GLOBALS = 2 * FORGETS
# Sessions a server's client tries the title push in while its connector
# catches up with a record, a few each poll (`TITLE_WARM_TRIES_PER_POLL`):
# four polls' worth, where it takes one and a tick.
TITLE_WARM_TRIES_PER_POLL = 5
TITLE_WARM_TRIES = 4 * TITLE_WARM_TRIES_PER_POLL
# The tag the upkeep's tag-waiting session waits for (#121): one no checkout
# has, so the check looks and ends nothing.
PENDING_TAG = "v99.0.0"
# The tool hook's budget with a tag waited for, in `TOOL_HOOK_LIMIT`s: the
# push's own limit, then the tag check's, which starts after the push.
TAG_CHECK_LIMITS = 2
# Words for the memories the tool and prompt hooks find, four each, none
# shared: three series of HOOK_RUNS.
UPKEEP_WORDS = """quartz bramble lantern meadow cobalt fennel harbor violet saffron tundra walnut ember
juniper canyon pewter thistle orchid basalt glacier mango falcon cedar indigo marble
nutmeg pylon quiver raven sorrel tamarind umber velvet willow yarrow zephyr anchor bison
cinder dahlia egret fjord gravel hazel iris acorn beacon carbon dagger elbow fossil
goblet hammock jasper kettle locust mantle nectar oyster pepper quilt rhubarb satchel
teapot ukulele vortex wombat xylem yodel zinnia almond bugle cactus dingo easel ferret
garnet igloo jigsaw kayak lilac magpie nickel olive parsnip quokka radish salmon trowel
urchin vellum walrus yeoman zircon apricot badger candle dolphin emerald flannel gopher
hornet inkwell jackal kelp lemur mosaic nimbus otter pelican quince rosin sparrow tulip
upland vulture wasabi yucca zest artichoke biscuit cricket drizzle eggplant fiddle
gondola hyacinth icicle jubilee kumquat lagoon mammoth narwhal oriole papaya quarry
riverbed sequoia tapir upbeat vanilla wigwam xenon yearling zucchini alpaca bluebell
cormorant dewdrop eucalyptus flamingo gecko hibiscus ibex jackfruit kingfisher lobster
marigold nightjar ocelot puffin quahog raccoon sandpiper toucan umbrella verbena
warbler yam zebu aster bobcat chickpea damselfly elderberry foxglove grackle""".split()


def sandbox(home):
    env = {"PATH": os.environ.get("PATH", "/usr/bin:/bin"), "HOME": str(home),
           "XDG_DATA_HOME": str(home / ".local/share"), "XDG_STATE_HOME": str(home / ".local/state"),
           "XDG_CONFIG_HOME": str(home / ".config"), "USER_MEMORY_NO_UPDATE_CHECK": "1",
           "USER_MEMORY_DB": str(home / "memories.sqlite3")}
    env.update({name: "" for name in world.scale.EMBED_SETTINGS})
    for name in ("SYSTEMROOT", "TEMP", "TMP", "USERPROFILE", "APPDATA", "LOCALAPPDATA"):
        if name in os.environ:
            env[name] = os.environ[name]
    return env


def build(folder, binary, drawn):
    """A store of `drawn`'s memories in `folder`, indexed by the binary.
    Returns its path and the seconds building took."""
    home = folder / "home"
    home.mkdir(parents=True)
    env = sandbox(home)
    db = Path(env["USER_MEMORY_DB"])
    started = time.perf_counter()
    subprocess.run([str(binary), "search"], env=env, check=True, capture_output=True)
    conn = sqlite3.connect(db)
    conn.executemany(
        "INSERT INTO memories(id,memory_type,category,title,content,context,evidence,scope,project,applies_to) "
        "VALUES (:id,:type,:category,:title,:content,:context,:evidence,:scope,:project,:applies_to)",
        [{**m, "applies_to": json.dumps(m["applies_to"] or [], separators=(",", ":"))}
         for m in drawn["memories"]])
    conn.commit()
    conn.close()
    subprocess.run([str(binary), "reindex"], env=env, check=True, capture_output=True)
    return db, time.perf_counter() - started


def bench(bench_binary, *args):
    out = subprocess.run([str(bench_binary), *map(str, args)], check=True, capture_output=True, text=True)
    return out.stdout


def match(bench_binary, index, drawn, folder, tuning):
    tasks = folder / "tasks.json"
    tasks.write_text(json.dumps([{"id": t["id"], "actions": t["actions"]} for t in drawn["tasks"]]))
    args = ["match", "--index", index, "--tasks", tasks, "--root", world.ROOT_FOLDER]
    for flag, value in tuning.items():
        if value is True:
            args.append(f"--{flag}")
        elif value is not None and value is not False:
            args += [f"--{flag}", value]
    matched = {}
    for line in bench(bench_binary, *args).splitlines():
        row = json.loads(line)
        matched.setdefault(row["task"], []).append(row["matched"])
    return matched


def run_world(binaries, seed, size, tuning, keep=None, then=None):
    """One world's tasks, matched: the drawn world, what each action matched,
    the store's size and the seconds building it took. `then(env, folder,
    drawn, matched)` runs while the store still exists; its result comes
    last."""
    drawn = world.generate(seed, size)
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(keep or tmp) / f"seed{seed}-size{size}"
        folder.mkdir(parents=True, exist_ok=True)
        db, seconds = build(folder, binaries["user-memory"], drawn)
        index = folder / "delivery.index"
        bench(binaries["bench"], "index", "--db", db, "--project", world.PROJECT, "--out", index)
        matched = match(binaries["bench"], index, drawn, folder, tuning)
        extra = then(sandbox(folder / "home"), folder, drawn, matched) if then else None
    return drawn, matched, seconds, extra


def counts(drawn, matched, bars):
    memories = {m["id"]: m for m in drawn["memories"]}
    total = Counter({"sessions": len({t["session"] for t in drawn["tasks"] if not t.get("probe")})})
    by_kind = {}
    # What each session has shown so far, its tasks in order.
    sessions = {}
    for task in drawn["tasks"]:
        if task.get("probe"):
            # A split-words probe: found when its long memory ranks first.
            found = matched[task["id"]][0]
            wanted = [c for c in found if c["id"] == task["needs"][0]["memory"]]
            total["split probes"] += 1
            total["split found"] += bool(wanted) and all(
                c["score"] < wanted[0]["score"] for c in found if c is not wanted[0])
            continue
        c = metrics.evaluate(task, matched[task["id"]], memories, bars,
                             sessions.setdefault(task["session"], set()))
        total.update(c)
        by_kind.setdefault(task["kind"], Counter()).update(c)
    return total, by_kind


def check_constants(drawn, matched, bars):
    """The script's decisions at the matcher's own bars equal the matcher's."""
    kinds = {t["id"]: [a["kind"] for a in t["actions"]] for t in drawn["tasks"]}
    for task, actions in matched.items():
        for i, candidates in enumerate(actions):
            for c in candidates:
                mine = metrics.decisions(c, bars, kinds[task][i])
                theirs = {way for way in ("push", "failure", "hold") if c[way]}
                if mine != theirs:
                    raise SystemExit(f"bars disagree on {task} action {i}: {c} ({mine} vs {theirs})")


def fmt(value):
    return "  -  " if value is None else f"{value:5.2f}"


def report(title, total, by_kind):
    r = metrics.ratio
    print(f"\n{title}")
    print(f"  pushes: precision {fmt(r(total['right|all'], total['delivered|all']))} of "
          f"{total['delivered|all']}, at the prompt {fmt(r(total['right|signal:prompt'], total['delivered|signal:prompt']))} "
          f"of {total['delivered|signal:prompt']}; recall {fmt(r(total['found|all'], total['needed|all']))} "
          f"of {total['needed|all']} needs, {fmt(r(total['found|anchored'], total['needed|anchored']))} "
          f"of the {total['needed|anchored']} whose point holds an anchor")
    print("  by way      " + "  ".join(
        f"{w} {fmt(r(total[f'right|way:{w}'], total[f'delivered|way:{w}']))}/{total[f'delivered|way:{w}']}"
        for w in ("push", "failure", "hold")))
    print("  by signal   " + "  ".join(
        f"{s} {fmt(r(total[f'right|signal:{s}'], total[f'delivered|signal:{s}']))}/{total[f'delivered|signal:{s}']}"
        for s in ("prompt", "command", "file", "message", "search", "plan", "task")
        if total[f"delivered|signal:{s}"]))
    print("  shape       precision      recall")
    for shape in SHAPES:
        p = r(total[f"right|shape:{shape}"], total[f"delivered|shape:{shape}"])
        n = total[f"needed|shape:{shape}"]
        if total[f"delivered|shape:{shape}"] or n:
            print(f"    {shape:<10} {fmt(p)} /{total[f'delivered|shape:{shape}']:<5} "
                  f"{fmt(r(total[f'found|shape:{shape}'], n))} /{n}")
    print(f"  needs whose memory holds only the program name of their action: found "
          f"{total['found|program only']} of {total['needed|program only']}, in time "
          f"{total['in time|program only']}; by shape " + ", ".join(
              f"{shape} {total[f'found|program only {shape}']} of {total[f'needed|program only {shape}']}"
              for shape in SHAPES if total[f"needed|program only {shape}"]))
    for key in sorted(k for k in total if k.startswith("missed program only|")):
        print(f"    missed {total[key]}x  {key.split('|', 1)[1]}")
    print("  subject     recall   " + "  ".join(metrics.__dict__[w].ljust(7) for w in ("EARLY", "ON_TIME", "LATE", "NEVER")))
    for subject in ("command", "trap", "failure", "file", "component", "rule"):
        n = total[f"needed|subject:{subject}"]
        if n:
            timing = "  ".join(f"{total[f'timing {w}|subject:{subject}']:<7}"
                               for w in (metrics.EARLY, metrics.ON_TIME, metrics.LATE, metrics.NEVER))
            print(f"    {subject:<10}{fmt(r(total[f'found|subject:{subject}'], n))} /{n:<4} {timing}")
    print("  wrong deliveries: about this action but not needed in the task / about something else")
    for group in ["all"] + [f"shape:{s}" for s in SHAPES]:
        wrong = total[f"delivered|{group}"] - total[f"right|{group}"]
        if wrong:
            print(f"    {group.removeprefix('shape:'):<10} {total[f'wrong about|{group}']:>4} / "
                  f"{total[f'wrong elsewhere|{group}']:<4}")
    print("  precision three ways (needed now / about this action / about something else) and "
          "deliveries: needed now, late, about this action, about something else")
    for group in ["all"] + [f"shape:{s}" for s in SHAPES]:
        n = total[f"delivered|{group}"]
        if n:
            now, late, about = (total[f"{h}|{group}"] for h in ("now", "late", "about"))
            print(f"    {group.removeprefix('shape:'):<10} {fmt(r(now, n))} {fmt(r(now + late + about, n))} "
                  f"{fmt(r(total[f'elsewhere|{group}'], n))}   {now:>4} {late:>4} {about:>4} "
                  f"{total[f'elsewhere|{group}']:>4} of {n}")
    moments = (metrics.BEFORE_SUCCESS, metrics.BEFORE_FAILURE, metrics.AT_FAILURE, metrics.AFTER_FAILURE,
               metrics.AFTER_SUCCESS, metrics.NOT_RUN)
    print("  by timing against the command's run: needed now / late / about this action / about something else")
    for shape in SHAPES:
        rows = [(m, [total[f"moment {m}|shape:{shape}|{h}"] for h in HOWS]) for m in moments]
        rows = [(m, v) for m, v in rows if any(v)]
        if rows:
            print(f"    {shape}")
            for m, v in rows:
                print(f"      {m:<44} " + " / ".join(f"{x:>3}" for x in v))
    print(f"  prompts naming a literal {total['prompts literal']} of {total['prompts']}; prompt "
          f"deliveries right: with a literal {fmt(r(total['right|prompt literal'], total['delivered|prompt literal']))}"
          f"/{total['delivered|prompt literal']}, without {fmt(r(total['right|prompt plain'], total['delivered|prompt plain']))}"
          f"/{total['delivered|prompt plain']}")
    reasons = (metrics.NO_ANCHOR, metrics.NOT_MATCHED, metrics.SPELLED, metrics.BELOW)
    print("  misses by reason: " + " / ".join(reasons))
    for subject in ("command", "trap", "failure", "file", "component", "rule", "start rule"):
        n = total[f"needed|subject:{subject}"]
        if n:
            print(f"    {subject:<10} " + " / ".join(
                f"{total[f'missed {why}|subject:{subject}']}" for why in reasons)
                  + f"   of {n - total[f'found|subject:{subject}']} missed")
    print(f"  rules that name no action (outside the budget): pushed {total['delivered|shape:start rule']}, "
          f"right {total['right|shape:start rule']}; needed {total['needed|subject:start rule']}, "
          f"found {total['found|subject:start rule']}")
    print(f"  essentials (outside the budget): pushed {total['delivered|shape:essential']}, "
          f"right {total['right|shape:essential']}; needed {total['needed|subject:essential']}, "
          f"found {total['found|subject:essential']}")
    print(f"  failures: found at the failed action {total['failure found at its action']} of "
          f"{total['failure needs']}; failure-only pushes right "
          f"{total['right|way:failure']} of {total['delivered|way:failure']}")
    print(f"  holds: needed command passages held before their command {total['held before its action']} "
          f"of {total['command needs']}; commands no memory names held {total['unnamed held']} of "
          f"{total['unnamed commands']}")
    if total["colliding commands"]:
        print(f"  commands whose argument is another command's subcommand: held {total['colliding held']} of "
              f"{total['colliding commands']}, passages pushed after them {total['colliding pushes']}")
    sessions = total["sessions"]
    print(f"  holds as a user feels them: {total['delivered|way:hold']} passages held at "
          f"{total['denials']} denied commands; per task {fmt(r(total['denials'], total['tasks']))} denials, "
          f"{fmt(r(total['delivered|way:hold'], total['tasks']))} passages; per session "
          f"{fmt(r(total['denials'], sessions))} denials ({total['tasks']} tasks in {sessions} sessions)")
    print("  by holders of the rarest anchor of the action a passage holds: deliveries needed now, "
          "needs found / in time")
    for b in metrics.BANDS + ["not a candidate"]:
        delivered, needed = total[f"band {b}|delivered"], total[f"needed|band {b}"]
        if delivered or needed:
            print(f"    {b:<16} {fmt(r(total[f'band {b}|now'], delivered))} of {delivered:<5} "
                  f"{fmt(r(total[f'found|band {b}'], needed))} / {fmt(r(total[f'in time|band {b}'], needed))} "
                  f"of {needed}")
    spellings = sorted(k.split("|", 1)[1] for k in total if k.startswith("needed|spelling "))
    if spellings:
        print("  anchored needs by how their action spells the subject: found of needed")
        for group in spellings:
            print(f"    {group.removeprefix('spelling '):<16} {fmt(r(total[f'found|{group}'], total[f'needed|{group}']))}"
                  f" of {total[f'needed|{group}']}")
    scripts = [f"script {how}" for how in ("bare", "./", "bash or sh", "python3", "with flags")]
    if any(total[f"needed|{group}"] or total[f"delivered|{group}"] for group in scripts):
        print("  script runs by how they are invoked: deliveries right of delivered; needs found of needed")
        for group in scripts:
            print(f"    {group.removeprefix('script '):<16} {fmt(r(total[f'right|{group}'], total[f'delivered|{group}']))}"
                  f" of {total[f'delivered|{group}']:<5} {fmt(r(total[f'found|{group}'], total[f'needed|{group}']))}"
                  f" of {total[f'needed|{group}']}")
    if total["needed|subject:trap"]:
        print(f"  traps: needed {total['needed|subject:trap']}, found {total['found|subject:trap']}, "
              f"in time (held, or pushed before the run) {total['in time|subject:trap']}")
    if total["split probes"]:
        print(f"  split words: the long memory ranks first for {total['split found']} of "
              f"{total['split probes']} searches naming a word of each half of its point")
    print(f"  long against short: a needed short memory outranked by a long memory's passage not "
          f"needed then {total['long over short']} of {total['short needed']}")
    if total["merged delivered"]:
        print(f"  long memories: delivered passages holding the needed point whole "
              f"{total['merged whole']} of {total['merged delivered']}")
    print("  by kind of work: precision / recall")
    for kind in world.KINDS:
        c = by_kind.get(kind, Counter())
        print(f"    {kind:<9} {fmt(r(c['right|all'], c['delivered|all']))} /{c['delivered|all']:<5}"
              f" {fmt(r(c['found|all'], c['needed|all']))} /{c['needed|all']}")


def binaries(release):
    profile = "release" if release else "debug"
    exe = ".exe" if os.name == "nt" else ""
    found = {"user-memory": ROOT / "target" / profile / f"user-memory{exe}",
             "bench": ROOT / "target" / profile / f"user-memory-bench{exe}"}
    for path in found.values():
        if not path.exists():
            raise SystemExit(f"{path} is missing; `just delivery-bench` builds it")
    return found


def bars_of_matcher():
    """The matcher's own bars, read from its source so the report states
    them: a command's passages on share, every other action's on mixed, and
    every push needing an anchor of the action that fired."""
    source = (ROOT / "src/memory/matcher.rs").read_text()

    def const(name):
        line = next(l for l in source.splitlines() if l.startswith(f"pub(crate) const {name}: f64 = "))
        return float(line.split("=")[1].strip(" ;"))

    hold = const("HOLD_BAR")
    return {"scale": "kind", "anchor": True, "failure anchor": True,
            "command": {"scale": "share", "push": const("COMMAND_PUSH_BAR"),
                        "failure": const("COMMAND_FAILURE_BAR"), "hold": hold},
            # Other actions never hold; the bar is a command's, for the report.
            "other": {"scale": "mixed", "push": const("PUSH_BAR"), "failure": const("FAILURE_BAR"),
                      "hold": hold}}


def describe(bars):
    """The bars as the report's title states them."""
    if bars.get("scale") == "kind":
        c, o = bars["command"], bars["other"]
        return (f"commands on share: push {c['push']}, failure {c['failure']}, hold {c['hold']}; "
                f"other actions on mixed: push {o['push']}, failure {o['failure']}; "
                "a push needs an anchor, after a failure too")
    return (f"bars on {bars.get('scale', 'score')}: push {bars['push']}, failure {bars['failure']}, "
            f"hold {bars['hold']}" + ("; a push needs an anchor" if bars.get("anchor") else ""))


def sweep(found, sizes, seeds, tuning, keep):
    """Precision and recall over bars and window settings, on the tuning
    seeds: the rows the constants are set from."""
    print("\nsweep on seeds", seeds)
    print("size  window half-life scale   anchor push  failure hold   precision prompt  recall  anchored "
          "hold-precision held  unnamed-held")
    r = metrics.ratio
    for size in sizes:
        for window in WINDOWS:
            for half_life in HALF_LIVES:
                runs = [run_world(found, seed, size, {**tuning, "window": window, "half-life": half_life}, keep)
                        for seed in seeds]
                for scale, grid in SCALES.items():
                    for anchor in ANCHOR_RULES:
                        for push in grid:
                            for failure in [b for b in grid if b <= push]:
                                for hold in [b for b in grid if b >= push]:
                                    bars = {"push": push, "failure": failure, "hold": hold, "anchor": anchor,
                                            "scale": scale}
                                    total = Counter()
                                    for drawn, matched, _, _ in runs:
                                        total.update(counts(drawn, matched, bars)[0])
                                    print(f"{size:<6}{window:<7}{half_life:<10}{scale:<8}{anchor!s:<7}{push:<6}"
                                          f"{failure:<8}{hold:<7}"
                                          f"{fmt(r(total['right|all'], total['delivered|all']))}     "
                                          f"{fmt(r(total['right|signal:prompt'], total['delivered|signal:prompt']))}  "
                                          f"{fmt(r(total['found|all'], total['needed|all']))}   "
                                          f"{fmt(r(total['found|anchored'], total['needed|anchored']))}    "
                                          f"{fmt(r(total['right|way:hold'], total['delivered|way:hold']))}          "
                                          f"{total['held before its action']:>4}  {total['unnamed held']:>4}")


def rust_ms(path, name):
    """The milliseconds of the `Duration` constant `name` in `path`."""
    line = next(l for l in (ROOT / path).read_text().splitlines()
                if f"const {name}: Duration = " in l)
    unit, value = line.split("Duration::from_")[1].split(")")[0].split("(")
    value = int(value.replace("_", ""))
    return value * 1000 if unit == "secs" else value


def pair(hook_said, n, event, session, cwd, **extra):
    """Run `n` of a hook line through `hook_said`: the hook's time and
    output, and the time of the same hook started with no session, which
    returns at once, back to back. The start comes first on even runs and
    the hook first on odd ones, so a runner's speed in either place falls
    on both."""
    if n % 2:
        took, out = hook_said(event, session, cwd, **extra)
        base = hook_said(event, None, cwd, **extra)[0]
    else:
        base = hook_said(event, None, cwd, **extra)[0]
        took, out = hook_said(event, session, cwd, **extra)
    return took, out, base


def hook_env(home):
    """`sandbox(home)` with the per-user folders Windows reads in it too, so
    the hooks' state stays in the throwaway home."""
    env = sandbox(home)
    env.update({"USERPROFILE": str(home), "APPDATA": str(home / "AppData/Roaming"),
                "LOCALAPPDATA": str(home / "AppData/Local")})
    return env


def upkeep(binary, bench_binary, db, folder, drawn, limits, hooks_only=False):
    """#175's, #117's and #118's costs through the real binary on the store
    at `db` in `folder`: a tool hook that finds a change, pushing nothing
    and pushing the memory its command names; the pre-tool hook holding
    back the command a memory recorded just before names, with the rounds
    that held nothing counted; the prompt hook pushing the memory its words
    name; what a forget adds when three scopes' files hold the memory; and
    the prompt hook building a missing base. Each hook run is timed from
    process start in a pair with a start of the same hook that returns at
    once (`paired`). Returns each hook line's set under `sets` (see
    `HOOK_LINES` and `hook_set`), judged against its limit in `limits`, the
    forgets' median, whether the prompt hook built its base, and the sets
    of session start's rounds timed (see `session_judged`). With
    `hooks_only`, only the hook lines, as a set timed again needs them."""
    home = folder / "home"
    env = hook_env(home)
    delivery = home / ".local/state/user-memory/delivery"
    if os.name == "nt":
        delivery = home / "AppData/Local/user-memory/state/delivery"

    def said(*args, payload=None):
        """The time `args` took, process start included, and what it printed."""
        started = time.perf_counter()
        out = subprocess.run([str(binary), *args], env=env, check=True, capture_output=True,
                             input=json.dumps(payload) if payload else None, text=True)
        return (time.perf_counter() - started) * 1000, out.stdout

    def run(*args, payload=None):
        return said(*args, payload=payload)[0]

    def hook_said(event, session, cwd, **extra):
        """A hook's time and output; with no `session`, its payload names
        none, so the hook returns before it reads its session or the store."""
        name = {"SessionStart": "session-start", "UserPromptSubmit": "prompt-submit",
                "PreToolUse": "pre-tool-use", "PostToolUse": "post-tool-use"}[event]
        payload = {"cwd": str(cwd), "hook_event_name": event, **extra}
        if session is not None:
            payload["session_id"] = session
        return said(name, "--client", "claude", payload=payload)

    def hook(event, session, cwd, **extra):
        return hook_said(event, session, cwd, **extra)[0]

    def paired(n, event, session, cwd, **extra):
        return pair(hook_said, n, event, session, cwd, **extra)

    # Three scopes: no project, and each of two projects' repositories.
    folders = [folder / "plain"]
    for project in (world.PROJECT, world.OTHER_PROJECT):
        repo = folder / project.replace("/", "_")
        repo.mkdir()
        for args in (["init", "-q"], ["remote", "add", "origin", f"https://{project}.git"]):
            subprocess.run(["git", *args], cwd=repo, env=env, check=True, capture_output=True)
        folders.append(repo)
    folders[0].mkdir()
    env["GIT_CEILING_DIRECTORIES"] = str(folder)
    # Session start in the first scope, building its base and finding it,
    # before any other scope has files.
    rounds = None if hooks_only else session_judged(lambda: session_rounds(
        bench_binary, db, folder / "alone.index", delivery,
        lambda session: hook("SessionStart", session, folders[0], source="startup")))
    for n, cwd in enumerate(folders):
        hook("SessionStart", f"s{n}", cwd, source="startup")
    waited = tag_session(binary, env, folders[1])

    def record(n):
        """Records upkeep memory `n`, naming a command of its own in a code
        span; returns the command and the memory's short id."""
        # Words of its own, so no record is refused as like another.
        words = UPKEEP_WORDS[4 * n:4 * n + 4]
        command = f"{words[2]}-{words[3]}"
        out = subprocess.run([str(binary), "record", "--type", "procedure", "--category", "build",
                              "--title", f"{words[0]} {words[1]}",
                              "--content", f"Run `{command}` when {words[0]} {words[1]} drift.",
                              "--scope", "global"],
                             env=env, check=True, capture_output=True, text=True)
        stored = json.loads(out.stdout)
        if stored.get("stored") is not True:
            raise SystemExit(f"recording an upkeep memory was refused: {out.stdout}")
        return command, stored["id"][:8]

    missed_runs = {line: [] for line in HOOK_LINES}

    def pushed(text, short, what, line, took, base):
        """Whether `text`, a hook's output, pushes memory `short`, which a
        run of `line` must for its time to count; False for a run that ran
        out of its time (`push_checked`). Fails on one that pushed nothing
        within it: a timing of the path that pushes must not time one that
        doesn't."""
        done = push_checked(text, short, took, base, limits[line], missed_runs[line])
        if done is None:
            raise SystemExit(f"{what} did not push the memory it names in {took:.1f} ms, "
                             f"{took - base:.1f} ms over its start, within its {limits[line]} ms "
                             f"limit: {text!r}")
        return done

    # After each change, a call that matches nothing, a call naming the new
    # memory's command, in another session a prompt naming it, and a call
    # about to run the new memory's command, which holds it back.
    tool, push, prompted, holding, named = [], [], [], [], []
    missed = 0
    for n in range(4 * HOOK_RUNS):
        command, short = record(n)
        if n < HOOK_RUNS:
            took, _, base = paired(n, "PostToolUse", "s0", folders[0], tool_name="Bash",
                                   tool_input={"command": "ls"}, tool_response={"stdout": ""})
            if n:
                tool.append((took, base))
        elif n < 2 * HOOK_RUNS:
            took, out, base = paired(n, "PostToolUse", "s0", folders[0], tool_name="Bash",
                                     tool_input={"command": command}, tool_response={"stdout": ""})
            done = pushed(out, short, "a tool hook", "push", took, base)
            named.append((command, short))
            if done and n > HOOK_RUNS:
                push.append((took, base))
        elif n < 3 * HOOK_RUNS:
            took, out, base = paired(n, "UserPromptSubmit", "s0", folders[0],
                                     prompt=f"Run `{command}` next.")
            done = pushed(out, short, "the prompt hook", "prompted", took, base)
            if done and n > 2 * HOOK_RUNS:
                prompted.append((took, base))
        else:
            took, out, base = paired(n, "PreToolUse", "s0", folders[0], tool_name="Bash",
                                     tool_input={"command": command})
            # A hold that never comes lets the command run: each one within
            # the hook's limit is counted, and any fails the bench (#241);
            # one past it ran out of time (`push_checked`).
            if out and '"permissionDecision":"deny"' not in out:
                raise SystemExit(f"the pre-tool hook printed something other than a hold: {out!r}")
            done = push_checked(out, short, took, base, limits["hold"], missed_runs["hold"])
            if done is None:
                if out:
                    raise SystemExit(f"a hold did not name the memory it holds for: {out!r}")
                missed += 1
                done = True
            if done and n > 3 * HOOK_RUNS:
                holding.append((took, base))

    tagged = tag_waited(paired, pushed, folders[1], delivery.parent / "sessions", named)
    looked_up = tag_looked_up(binary, env, paired, pushed, folders[1], named, waited)
    worked, resolved = worked_in(env, hook, paired, folder, folders[0], delivery.parent / "sessions",
                                 limits, missed_runs)
    pairs = {"tool": tool, "push": push, "tagged": tagged, "looked_up": looked_up,
             "hold": holding, "prompted": prompted, "worked": worked, "resolved": resolved}
    sets = {line: hook_set(pairs[line], missed_runs[line]) for line in HOOK_LINES}
    if hooks_only:
        return {"sets": sets, "hold_missed": missed}
    held = [m["id"] for m in drawn["memories"] if m["scope"] == "global"]
    added = []
    for n in range(FORGETS):
        with_files = run("forget", held[2 * n])
        for path in delivery.iterdir():
            path.unlink()
        without = run("forget", held[2 * n + 1])
        added.append(with_files - without)
        for k, cwd in enumerate(folders):
            hook("UserPromptSubmit", f"s{k}", cwd, prompt="go on")

    for path in delivery.glob("*.index"):
        path.unlink()
    prompt = hook("UserPromptSubmit", "s0", folders[0], prompt="go on")
    built = len(list(delivery.glob("*.index"))) == 1
    return {"sets": sets, "hold_missed": missed, "added": statistics.median(added),
            "built_at_prompt": built, "prompt": prompt, "rounds": rounds}


def tag_session(binary, env, checkout):
    """Starts #121's tag-waiting sessions `t0` and `t1` in `checkout`, of
    `world.PROJECT`, whose memory waits for `PENDING_TAG`: in the
    checkout as a client runs the hook, since session start scopes the
    session by its own folder, and before any upkeep memory is recorded,
    so their starts print none of them whole and their tool hooks push
    them. Gives the checkout a commit, for tags. Returns the memory's id."""
    subprocess.run(["git", "-c", "user.name=Bench", "-c", "user.email=bench@example.invalid",
                    "commit", "-q", "--allow-empty", "-m", "start"],
                   cwd=checkout, env=env, check=True, capture_output=True)
    out = subprocess.run([str(binary), "record", "--type", "procedure", "--category", "build",
                          "--title", "Release branch kept",
                          "--content", "Keep the release branch open until the next tag ships.",
                          "--scope", "project", "--project", world.PROJECT,
                          "--until-tag", PENDING_TAG],
                         env=env, check=True, capture_output=True, text=True)
    stored = json.loads(out.stdout)
    if stored.get("stored") is not True:
        raise SystemExit(f"recording the tag-waiting memory was refused: {out.stdout}")
    for session in ("t0", "t1"):
        subprocess.run([str(binary), "session-start", "--client", "claude"], cwd=checkout, env=env,
                       input=json.dumps({"session_id": session, "cwd": str(checkout),
                                         "hook_event_name": "SessionStart", "source": "startup"}),
                       check=True, capture_output=True, text=True)
    return stored["id"]


def tag_waited(paired, pushed, checkout, sessions, named):
    """#121's tool hook with a tag waited for, in `tag_session`'s session:
    each of `named`'s commands (command, short id) runs in a folder of
    `checkout` the session never saw, so after the push the tag check asks
    git for that folder's project and git folder. Returns the pairs
    (`paired`) of the runs after the first that pushed (`pushed`)."""
    took = []
    for n, (command, short) in enumerate(named):
        folder = checkout / f"new{n}"
        folder.mkdir()
        ms, said, base = paired(n, "PostToolUse", "t0", folder, tool_name="Bash",
                                tool_input={"command": command}, tool_response={"stdout": ""})
        if pushed(said, short, "a tool hook with a tag waited for", "tagged", ms, base) and n:
            took.append((ms, base))
    # The check must have looked in every new folder, or this timed a hook
    # that skipped it.
    # Each connection is closed here: `with` on one only ends its
    # transaction, and on Windows an open file can't be deleted with the
    # throwaway home.
    looked = 0
    for state in sessions.glob("*.recall"):
        conn = sqlite3.connect(state)
        try:
            looked += conn.execute("SELECT count(*) FROM tag_folders WHERE folder LIKE ?",
                                   (f"%{os.sep}new%",)).fetchone()[0]
        finally:
            conn.close()
    if looked < len(named):
        raise SystemExit(f"the tag check looked in {looked} of {len(named)} new folders")
    return took


def tag_looked_up(binary, env, paired, pushed, checkout, named, waited):
    """#121's tool hook after a ref change, with a tag waited for, in
    `tag_session`'s session `t1`: before each of `named`'s commands
    (command, short id) runs in `checkout`, a new tag changes its refs, so
    after the push the check looks the waited-for tag up with git. The last
    tag is the one waited for, which ends memory `waited`. Returns the pairs
    (`paired`) of the runs after the first that pushed (`pushed`)."""
    took = []
    for n, (command, short) in enumerate(named):
        tag = PENDING_TAG if n == len(named) - 1 else f"bench-{n}"
        subprocess.run(["git", "tag", tag], cwd=checkout, env=env, check=True, capture_output=True)
        ms, said, base = paired(n, "PostToolUse", "t1", checkout, tool_name="Bash",
                                tool_input={"command": command}, tool_response={"stdout": ""})
        if pushed(said, short, "a tool hook after a ref change", "looked_up", ms, base) and n:
            took.append((ms, base))
    # The last lookup must have found the tag, or this timed hooks that
    # looked nothing up.
    out = subprocess.run([str(binary), "read", waited], env=env,
                         check=True, capture_output=True, text=True)
    if not all(m.get("ended") for m in json.loads(out.stdout)["memories"]):
        raise SystemExit(f"the tag check never ended the memory waiting for {PENDING_TAG}")
    return took


def worked_in(env, hook, paired, folder, plain, sessions, limits, missed_runs):
    """#326's tool step in a repository the session never worked in, and
    the prompt after it, which resolves the step's checkout with git so
    later steps' paths are placed in it, and loads nothing (#361): each run
    in a session of its own started in `plain`, a folder in no repository,
    on a repository of its own made in `folder`. The prompt must have kept
    the checkout's project in the session's state in `sessions`, unless it
    ran out of its time, and must name no project. Returns the pairs
    (`paired`) of each, after the first run."""
    worked, resolved = [], []
    for n in range(HOOK_RUNS):
        repo = folder / f"worked{n}"
        repo.mkdir()
        key = f"github.com/bench/worked{n}"
        for args in (["init", "-q"], ["remote", "add", "origin", f"https://{key}.git"]):
            subprocess.run(["git", *args], cwd=repo, env=env, check=True, capture_output=True)
        session = f"w{n}"
        hook("SessionStart", session, plain, source="startup")
        took, _, base = paired(n, "PostToolUse", session, plain, tool_name="Bash",
                               tool_input={"command": f"git -C {repo} status"},
                               tool_response={"stdout": ""})
        if n:
            worked.append((took, base))
        took, out, base = paired(n, "UserPromptSubmit", session, plain, prompt="go on")
        if key in out:
            raise SystemExit(f"the prompt hook loaded {key}, a repository a step only worked in: "
                             f"{out!r}")
        found = []
        # Each connection is closed here, as in `tag_waited`.
        for state in sessions.glob(f"claude-{session}-*.recall"):
            conn = sqlite3.connect(state)
            try:
                found += conn.execute("SELECT project FROM worked_roots WHERE root LIKE ?",
                                      (f"%worked{n}",)).fetchall()
            finally:
                conn.close()
        if (key,) in found:
            done = True
        elif took - base >= limits["resolved"]:
            missed_runs["resolved"].append((took, base))
            done = False
        else:
            raise SystemExit(f"the prompt hook did not resolve {key}, a repository a step worked "
                             f"in, in {took:.1f} ms, within its {limits['resolved']} ms limit: "
                             f"{found!r}")
        if done and n:
            resolved.append((took, base))
    return worked, resolved


def session_rounds(bench_binary, db, alone, delivery, start):
    """#194's rounds for session start's build share: each times the build
    alone of the scope session start builds (the store's global memories,
    into `alone`), `start(session)` building its base, its files in
    `delivery` deleted first, and `start` finding it, one after the other.
    The order rotates by one step a round; a round that finds first finds
    the base the round before left. Returns each round's times in ms, by
    step."""
    steps = ("alone", "building", "finding")
    rounds = []
    for n in range(SESSION_ROUNDS):
        took = {}
        for k in range(len(steps)):
            step = steps[(n + k) % len(steps)]
            if step == "alone":
                took[step] = json.loads(bench(bench_binary, "index", "--db", db, "--out", alone))["build_ms"]
                continue
            if step == "building":
                for path in delivery.glob("*") if delivery.exists() else []:
                    if path.suffix != ".lock":
                        path.unlink()
            took[step] = start(f"{step}{n}")
        rounds.append(took)
    return rounds


def session_judged(take):
    """The sets of rounds `take()` times for session start's build share:
    one, or two when the first one's middle half is wider than
    `SESSION_NOISY_SPREAD`. The last is the one judged
    (`session_verdict`)."""
    timed = [take()]
    _, low, high, _ = session_share(timed[0])
    if high - low > SESSION_NOISY_SPREAD:
        timed.append(take())
    return timed


def session_verdict(timed):
    """The last of `timed`'s share, middle half and steps' medians
    (`session_share`), and whether it is too noisy to judge: as wide as the
    set that made it be timed again."""
    share, low, high, steps = session_share(timed[-1])
    return share, low, high, steps, len(timed) > 1 and high - low > SESSION_NOISY_SPREAD


def session_share(rounds):
    """Session start's build share over `rounds`: its median, the middle
    half's ends, and the steps' medians."""
    shares = sorted((r["building"] - r["finding"]) / r["alone"] for r in rounds)
    low, _, high = statistics.quantiles(shares, n=4, method="inclusive")
    medians = {step: statistics.median(r[step] for r in rounds) for step in rounds[0]}
    return statistics.median(shares), low, high, medians


def push_checked(text, short, took, base, limit, missed):
    """Whether a hook run's output `text` names memory `short`: True when it
    does. One that names nothing ran out of its time when what it added
    over its start, `took` less `base`, is at or past the hook's `limit`,
    where the hook stops and prints nothing by design (#284): it is kept in
    `missed` and False, so its line is timed again like a set too spread to
    judge. One within the limit is None: a push that should have come."""
    if short in text:
        return True
    if took - base >= limit:
        missed.append((took, base))
        return False
    return None


def hook_set(pairs, missed=()):
    """A hook line's set: the `pairs` of its runs that pushed, and the runs
    `missed` past the hook's limit (`push_checked`)."""
    return {"pairs": pairs, "missed": list(missed)}


def hook_added(pairs):
    """What a hook line's `pairs` (hook, start) say: the median time the
    hook adds over its start, the middle half's ends, and the medians of
    the hook and of the start alone."""
    added = sorted(took - base for took, base in pairs)
    if len(added) < 2:
        # A set whose runs nearly all ran out of time: nothing to judge.
        nothing = float("nan")
        return {"added": nothing, "low": nothing, "high": nothing, "hook": nothing,
                "start": nothing}
    low, _, high = statistics.quantiles(added, n=4, method="inclusive")
    return {"added": statistics.median(added), "low": low, "high": high,
            "hook": statistics.median(took for took, _ in pairs),
            "start": statistics.median(base for _, base in pairs)}


def hook_too_wide(pairs, limit):
    """Whether `pairs`' middle half is too wide to judge against `limit`
    (`HOOK_NOISY_SPREAD`)."""
    added = hook_added(pairs)
    return added["high"] - added["low"] > HOOK_NOISY_SPREAD * limit


def hook_unjudged(timed, limit):
    """Whether a hook line's set `timed` (`hook_set`) can't be judged: a run
    of it ran out of the hook's time, or its middle half is too wide."""
    return bool(timed["missed"]) or hook_too_wide(timed["pairs"], limit)


def hooks_judged(take, limits):
    """The sets `take(again)` times for each hook line (`hook_set`): one, or
    two for a line whose first set can't be judged (`hook_unjudged`). `take`
    times every line at once, so a second set is taken only when a line
    needs it. The last of a line's sets is the one judged (`hook_verdict`)."""
    first = take(False)
    sets = {line: [timed] for line, timed in first.items()}
    wide = [line for line, timed in first.items() if hook_unjudged(timed, limits[line])]
    if wide:
        again = take(True)
        for line in wide:
            sets[line].append(again[line])
    return sets


def hook_verdict(sets, limit):
    """A hook line's verdict on the last of its `sets` (`hook_added`), with
    whether it is too noisy to judge, as unjudged as the set that made it be
    timed again (`hooks_judged` takes a second set for every line unjudged
    at first), and whether it is over `limit`."""
    verdict = hook_added(sets[-1]["pairs"])
    verdict["noisy"] = hook_unjudged(sets[-1], limit)
    verdict["over"] = not verdict["noisy"] and verdict["added"] > limit
    return verdict


def start_median(sets):
    """The median start that returns at once over every hook line's judged
    pairs, against `START_LIMIT_MS`."""
    return statistics.median(base for line in sets.values() for _, base in line[-1]["pairs"])


# Windows' share modes (winnt.h). A reader that shares all three never stops
# a writer from replacing or deleting the file, as the hooks' reads don't.
FILE_SHARE_READ = 0x1
FILE_SHARE_WRITE = 0x2
FILE_SHARE_DELETE = 0x4
# What Windows answers an open of a file being replaced or deleted
# (winerror.h): access denied for a name pending delete, a sharing
# violation for a file opened without sharing. Both pass in a moment.
REFUSED_OPENS = {5, 32}
# Not found (winerror.h): the file, or the path to it, is gone.
NOT_FOUND = {2, 3}
# What `read_shared` returns for a file Windows refused to open.
REFUSED = object()


def read_shared(path):
    """The bytes of the delivery file at `path`, opened as the hooks open it,
    so this read neither fails on nor holds up a writer replacing it: on
    Windows through `CreateFile` sharing read, write and delete, as Rust's
    `fs::read` does, where `Path.read_bytes` (the C runtime's `_wopen`)
    shares no delete. None when the file is gone; REFUSED when Windows
    refused to open it."""
    if os.name != "nt":
        try:
            return path.read_bytes()
        except FileNotFoundError:
            return None
    import _winapi
    import msvcrt
    try:
        handle = _winapi.CreateFile(str(path), _winapi.GENERIC_READ,
                                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                                    0, _winapi.OPEN_EXISTING, 0, 0)
    except OSError as err:
        if err.winerror in NOT_FOUND:
            return None
        if err.winerror in REFUSED_OPENS:
            return REFUSED
        raise
    with open(msvcrt.open_osfhandle(handle, os.O_RDONLY), "rb") as file:
        return file.read()


def served(binary, folder, tool_limit, hold_limit):
    """#180's, #292's and #328's costs through the real binary, with the
    store in `folder` served by `host` on loopback to a client in a
    throwaway home: session start downloading its scope's base against
    finding it, the base's size, the tool hook pushing a memory's title from
    the connector (`pair`ed, against `tool_limit`), the pre-tool hook
    holding back the command it names by that title (against `hold_limit`),
    and how long a forget on the server takes to leave the client's files
    with a connector running. Returns session start's medians downloading
    and finding, the base's bytes, the title push's and the hold's sets
    (`hook_set`), and the forget's time (None when the words never left)."""
    server = folder / "server"
    server.mkdir()
    shutil.copy(folder / "home" / "memories.sqlite3", server / "memories.sqlite3")
    token = server / "token"
    # A token made here for the run, never shown.
    token.write_text(secrets.token_urlsafe(48) + "\n")
    if os.name != "nt":
        token.chmod(0o600)
    host = subprocess.Popen([str(binary), "host", "--listen", "127.0.0.1:0", "--db",
                             str(server / "memories.sqlite3"), "--token-file", str(token)],
                            env=hook_env(server), stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
    connector = None
    try:
        line = host.stdout.readline()
        if not line.startswith("Listening: "):
            raise SystemExit(f"the host did not start: {line!r}")
        url = line.split(" ", 1)[1].strip()
        home = folder / "client"
        home.mkdir()
        env = hook_env(home)
        env.update({"USER_MEMORY_URL": url, "USER_MEMORY_TOKEN_FILE": str(token)})
        env.pop("USER_MEMORY_DB")
        cwd = folder / "plain"
        delivery = home / ".local/state/user-memory/delivery"
        if os.name == "nt":
            delivery = home / "AppData/Local/user-memory/state/delivery"

        def start(session):
            payload = {"session_id": session, "cwd": str(cwd), "hook_event_name": "SessionStart",
                       "source": "startup"}
            began = time.perf_counter()
            subprocess.run([str(binary), "session-start", "--client", "claude"], env=env, check=True,
                           capture_output=True, input=json.dumps(payload), text=True)
            return (time.perf_counter() - began) * 1000

        def tool_said(event, session, cwd, **extra):
            """The client's tool hook's time and what it said: the text a
            post-tool hook added to the context, or a pre-tool hook's hold;
            with no `session`, it returns before it reads its session."""
            payload = {"cwd": str(cwd), "hook_event_name": event, **extra}
            if session is not None:
                payload["session_id"] = session
            hook = {"PreToolUse": "pre-tool-use", "PostToolUse": "post-tool-use"}[event]
            began = time.perf_counter()
            out = subprocess.run([str(binary), hook, "--client", "claude"], env=env,
                                 check=True, capture_output=True, input=json.dumps(payload), text=True)
            took = (time.perf_counter() - began) * 1000
            # The text itself, not its JSON, whose quotes are escaped.
            said = json.loads(out.stdout) if out.stdout.strip() else {}
            output = said.get("hookSpecificOutput", {})
            return took, output.get("additionalContext") or output.get("permissionDecisionReason", "")

        starts = {"downloading": [], "finding": []}
        for n in range(SESSION_PAIRS):
            for path in delivery.glob("*") if delivery.exists() else []:
                if path.suffix != ".lock":
                    path.unlink()
            starts["downloading"].append(start(f"download{n}"))
            starts["finding"].append(start(f"find{n}"))
        bases = list(delivery.glob("*.index"))
        size = bases[0].stat().st_size if bases else 0

        connector = subprocess.Popen([str(binary), "connect", "--url", url, "--token-file", str(token)],
                                     env=env, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL,
                                     stderr=subprocess.DEVNULL)
        word = "zircon-tally"
        hexed = word.encode().hex().encode()
        # The sessions the title push is timed in start before the memory
        # is recorded: a session start after it shows it, which counts as
        # pushed, so no tool hook there would push it.
        for n in range(TITLE_WARM_TRIES):
            start(f"warm{n}")
        for n in range(HOOK_RUNS):
            start(f"titled{n}")
            start(f"held{n}")
        out = subprocess.run([str(binary), "record", "--type", "procedure", "--category", "build",
                              "--title", "Zircon tally", "--content", f"Run `{word}` before counting.",
                              "--scope", "global"], env=env, check=True, capture_output=True, text=True)
        memory = json.loads(out.stdout)["id"]

        def held():
            """Whether a delivery file holds the word; None when a file could
            not be opened, which says neither (see `read_shared`)."""
            unknown = False
            for path in delivery.glob("*.*"):
                if path.suffix not in (".index", ".overlay"):
                    continue
                data = read_shared(path)
                if data is REFUSED:
                    unknown = True
                elif data is not None and hexed in data:
                    return True
            return None if unknown else False

        poll = rust_ms("src/remote/marker.rs", "REMOTE_MARKER_POLL")
        deadline = time.perf_counter() + 10 * poll / 1000
        while held() is not True and time.perf_counter() < deadline:
            time.sleep(0.05)

        # The tool hook naming the memory's command, each run in a session
        # of its own, so each pushes it: its title, once the connector's
        # titles caught up with the record.
        title = '"Zircon tally"'
        call = {"tool_name": "Bash", "tool_input": {"command": word}, "tool_response": {"stdout": ""}}
        said = ""
        for n in range(TITLE_WARM_TRIES):
            said = tool_said("PostToolUse", f"warm{n}", cwd, **call)[1]
            if title in said:
                break
            time.sleep(poll / 1000 / TITLE_WARM_TRIES_PER_POLL)
        else:
            raise SystemExit(f"the connector never gave the hooks the recorded memory's title; "
                             f"the last push: {said!r}")
        titled, missed = [], []
        for n in range(HOOK_RUNS):
            took, out, base = pair(tool_said, n, "PostToolUse", f"titled{n}", cwd, **call)
            done = push_checked(out, title, took, base, tool_limit, missed)
            if done is None:
                raise SystemExit(f"a tool hook did not push the memory's title in {took:.1f} ms, "
                                 f"within its {tool_limit} ms limit: {out!r}")
            if done and n:
                titled.append((took, base))

        # The pre-tool hook about to run the memory's command, each run in a
        # session of its own, so each holds it back by its title.
        holding, held_missed = [], []
        hold_call = {"tool_name": "Bash", "tool_input": {"command": word}}
        for n in range(HOOK_RUNS):
            took, out, base = pair(tool_said, n, "PreToolUse", f"held{n}", cwd, **hold_call)
            done = push_checked(out, title, took, base, hold_limit, held_missed)
            if done is None:
                raise SystemExit(f"a pre-tool hook did not hold the command back by the memory's "
                                 f"title in {took:.1f} ms, within its {hold_limit} ms limit: {out!r}")
            if done and n:
                holding.append((took, base))

        subprocess.run([str(binary), "forget", memory], env=env, check=True, capture_output=True)
        forgot = time.perf_counter()
        left = None
        while time.perf_counter() < forgot + 10 * poll / 1000:
            if held() is False:
                left = (time.perf_counter() - forgot) * 1000
                break
            time.sleep(0.05)
        return (statistics.median(starts["downloading"]), statistics.median(starts["finding"]),
                size, hook_set(titled, missed), hook_set(holding, held_missed), left)
    finally:
        for process in (connector, host):
            if process:
                process.kill()
                process.wait()


def cost_world(seed, size):
    """The world the cost phase builds its store from, drawn once; refuses
    one with fewer global memories than the forget rounds take, before any
    store is built or timed."""
    drawn = world.generate(seed, size)
    held = sum(1 for m in drawn["memories"] if m["scope"] == "global")
    if held < FORGET_GLOBALS:
        raise SystemExit(f"the cost phase forgets {FORGET_GLOBALS} of the store's global memories, "
                         f"and a store of {size} at seed {seed} holds {held}: "
                         f"give --sizes a larger store, such as {max(SIZES)}")
    return drawn


# What each hook line times, as its failure says it.
HOOK_WHAT = {"tool": "the tool hook pushing nothing", "push": "the tool hook pushing a memory",
             "tagged": "the tool hook with a tag waited for",
             "looked_up": "the tool hook looking a tag up",
             "hold": "the pre-tool hook holding a command back",
             "prompted": "the prompt hook pushing a memory",
             "worked": "the tool hook in a repository the session never worked in",
             "resolved": "the prompt hook resolving a repository a step worked in",
             "titled": "the tool hook pushing a server memory's title",
             "served_hold": "the pre-tool hook holding a command back by a server memory's title"}
# How each hook line is reported: the hook, and what its runs do.
HOOK_SAYS = {"tool": ("tool hook  ", "after a change, nothing pushed"),
             "push": ("tool hook  ", "after a change, pushing the memory its command names"),
             "tagged": ("tool hook  ", "with a tag waited for, in a folder the session never saw, "
                                       "pushing the memory its command names"),
             "looked_up": ("tool hook  ", "with a tag waited for, after a ref change, pushing the "
                                          "memory its command names"),
             "hold": ("pre-tool hook", "after a change, holding back the command a memory names"),
             "prompted": ("prompt hook", "after a change, pushing the memory its words name"),
             "worked": ("tool hook  ", "in a repository the session never worked in, keeping its "
                                       "checkout"),
             "resolved": ("prompt hook", "after that step, resolving the checkout with git, "
                                         "loading nothing"),
             "titled": ("tool hook  ", "on a server's client, pushing the title of the memory its "
                                       "command names"),
             "served_hold": ("pre-tool hook", "on a server's client, holding back the command a "
                                              "memory names by its title")}


def hook_limits(tool_limit, hold_limit, prompt_limit):
    """Each hook line's limit, from the hooks' own (`rust_ms`)."""
    return {"tool": tool_limit, "push": tool_limit, "tagged": TAG_CHECK_LIMITS * tool_limit,
            "looked_up": TAG_CHECK_LIMITS * tool_limit, "hold": hold_limit,
            "prompted": prompt_limit, "worked": tool_limit, "resolved": prompt_limit}


def print_hook_line(line, sets, limit):
    """A hook line's report: each set timed, the last judged, and its pairs."""
    hook, does = HOOK_SAYS[line]
    for n, timed in enumerate(sets):
        pairs = timed["pairs"]
        added = hook_added(pairs)
        again = ""
        if n < len(sets) - 1:
            again = (" timed again: a run ran out of its time" if timed["missed"]
                     else " timed again: the middle half is too wide to judge")
        print(f"  {hook} median {added['added']:6.1f} ms added {does}, over a start that returns at "
              f"once (middle half {added['low']:.1f} to {added['high']:.1f} ms), "
              f"{added['hook']:.1f} ms in all, process start included "
              f"({len(pairs)} pairs, limit {limit} ms){again}")
        print(f"    pairs (hook/start ms) {' '.join(f'{took:.1f}/{base:.1f}' for took, base in pairs)}")
        for took, base in timed["missed"]:
            print(f"    ran out of its time: printed nothing in {took:.1f} ms, "
                  f"{took - base:.1f} ms over its start {base:.1f} ms (limit {limit} ms)")
    verdict = hook_verdict(sets, limit)
    if verdict["noisy"]:
        why = ("a run ran out of its time twice" if sets[-1]["missed"]
               else f"wider than {HOOK_NOISY_SPREAD * limit:.0f} ms twice")
        print(f"  {hook} too noisy to judge: middle half {verdict['low']:.1f} to "
              f"{verdict['high']:.1f} ms, {why}")


def copy_store(db, to):
    """A copy of the store at `db` at `to`, through SQLite, so a write-ahead
    log's pages come too."""
    source = sqlite3.connect(db)
    target = sqlite3.connect(to)
    try:
        source.backup(target)
    finally:
        target.close()
        source.close()


def cost(found, seed, size, keep, drawn):
    """One lookup's time from a new process: start, load the delivery
    index, match one action; and with the passing passages' text cut from
    the store `drawn`, the world of `seed` at `size`."""
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(keep or tmp) / f"cost-seed{seed}-size{size}"
        folder.mkdir(parents=True, exist_ok=True)
        db, seconds = build(folder, found["user-memory"], drawn)
        index = folder / "delivery.index"
        builds = [json.loads(bench(found["bench"], "index", "--db", db, "--project", world.PROJECT, "--out", index))
                  for _ in range(BUILDS)]
        built = builds[-1]
        build_ms = sorted(b["build_ms"] for b in builds[1:])
        actions = [a for t in drawn["tasks"] for a in t["actions"] if a["kind"] in ("command", "file")][:10]
        times = {"index only": [], "with text": []}
        for action in actions:
            for mode, extra in (("index only", []), ("with text", ["--db", db])):
                args = [found["bench"], "lookup", "--index", index, "--action", json.dumps(action), *extra]
                for run in range(LOOKUPS):
                    started = time.perf_counter()
                    subprocess.run(list(map(str, args)), check=True, capture_output=True)
                    if run:
                        times[mode].append((time.perf_counter() - started) * 1000)
        print(f"\nlookup cost: {size} memories (store built in {seconds:.1f} s; delivery index "
              f"{built['bytes'] / 1e6:.1f} MB), {len(actions)} actions x {LOOKUPS - 1} runs, {sys.platform}")
        build_median = statistics.median(build_ms)
        print(f"  build       median {build_median:6.1f} ms, largest {build_ms[-1]:6.1f} ms "
              f"({BUILDS - 1} builds)")
        tool_limit = rust_ms("src/session/tools.rs", "TOOL_HOOK_LIMIT")
        hold_limit = rust_ms("src/session/tools.rs", "HOLD_LIMIT")
        prompt_limit = rust_ms("src/session.rs", "PROMPT_LIMIT")
        limits = hook_limits(tool_limit, hold_limit, prompt_limit)
        # A set timed again starts from the store as built, in a home of its
        # own, so it times the same hooks on the same changes.
        built = folder / "built.sqlite3"
        copy_store(db, built)
        timed = []

        def take(again):
            if not again:
                timed.append(upkeep(found["user-memory"], found["bench"], db, folder, drawn, limits))
            else:
                home = folder / "again" / "home"
                home.mkdir(parents=True)
                copy_store(built, home / Path(db).name)
                timed.append(upkeep(found["user-memory"], found["bench"], home / Path(db).name,
                                    folder / "again", drawn, limits, hooks_only=True))
            return timed[-1]["sets"]

        sets = hooks_judged(take, limits)
        kept = timed[0]
        kept["hold_missed"] = sum(t["hold_missed"] for t in timed)
        kept["hold_runs"] = HOOK_RUNS * len(timed)
        kept["sets"] = sets
        # Every set timed, so a rerun's reason stays in the report.
        for n, rounds in enumerate(kept["rounds"]):
            share, low, high, steps = session_share(rounds)
            again = " timed again: the middle half is too wide to judge" if n < len(kept["rounds"]) - 1 else ""
            print(f"  session start median {steps['building']:6.1f} ms building its base, "
                  f"{steps['finding']:6.1f} ms finding it, build {steps['alone']:.1f} ms "
                  f"({SESSION_ROUNDS} rounds): {share:.0%} of the build added "
                  f"(middle half {low:.0%} to {high:.0%}; limit {SESSION_BUILD_SHARE:.0%}){again}")
        share, low, high, steps, noisy = session_verdict(kept["rounds"])
        if noisy:
            print(f"  session start too noisy to judge: middle half {low:.0%} to {high:.0%}, "
                  f"wider than {SESSION_NOISY_SPREAD:.0%} twice")
            share = None
        for line in HOOK_LINES:
            print_hook_line(line, sets[line], limits[line])
        start = start_median(sets)
        print(f"  hook start  median {start:6.1f} ms returning at once with no session, process "
              f"start included (over every hook line's pairs, limit {START_LIMIT_MS} ms)")
        print(f"  forget      median {kept['added']:6.1f} ms added by three scopes' files "
              f"({FORGETS} pairs, limit {FORGET_ADDED_LIMIT_MS} ms)")
        print(f"  prompt hook {kept['prompt']:6.1f} ms building a missing base: "
              f"{'built' if kept['built_at_prompt'] else 'NOT built'} "
              f"(limit {prompt_limit} ms)")
        downloading, finding, base_bytes, titled, served_hold, left = served(
            found["user-memory"], folder, tool_limit, hold_limit)
        poll = rust_ms("src/remote/marker.rs", "REMOTE_MARKER_POLL")
        print(f"  a server's client: session start median {downloading:6.1f} ms downloading its base "
              f"({base_bytes / 1e6:.1f} MB), {finding:6.1f} ms finding it ({SESSION_PAIRS} pairs, "
              f"limit {rust_ms('src/session.rs', 'LIMIT')} ms)")
        print_hook_line("titled", [titled], tool_limit)
        titled_verdict = hook_verdict([titled], tool_limit)
        print_hook_line("served_hold", [served_hold], hold_limit)
        hold_verdict = hook_verdict([served_hold], hold_limit)
        print(f"  a server's client: a forget left its files in "
              f"{'never' if left is None else f'{left:.0f} ms'} "
              f"(limit {FORGET_LEFT_POLLS} polls of {poll} ms)")
        worst = 0.0
        for mode, samples in times.items():
            samples.sort()
            median = statistics.median(samples)
            p95 = samples[int(len(samples) * 0.95) - 1]
            worst = max(worst, median)
            print(f"  {mode:<11} median {median:6.1f} ms, 95th percentile {p95:6.1f} ms, "
                  f"largest {samples[-1]:6.1f} ms")
        served_ok = (downloading <= rust_ms("src/session.rs", "LIMIT")
                     and left is not None and left <= FORGET_LEFT_POLLS * poll
                     and not titled_verdict["over"] and not hold_verdict["over"])
        return (worst, share, kept, limits, start, served_ok)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--sizes", default=",".join(map(str, SIZES)))
    parser.add_argument("--seeds", help="seeds to report on (default: the report seeds)")
    parser.add_argument("--sweep", action="store_true", help="sweep bars and window on the tuning seeds")
    parser.add_argument("--cost", action="store_true", help="time one lookup on the largest size")
    parser.add_argument("--check-cost", action="store_true",
                        help="fail when a lookup, session start's build or an upkeep cost is over its limit")
    parser.add_argument("--bars", action="append",
                        help="PUSH,FAILURE,HOLD[,anchor][,scale=NAME] to report at instead of the matcher's; "
                             "NAME is what the bars test (score, share, mixed); repeatable")
    parser.add_argument("--presence", action="store_true",
                        help="how often session start lists what tasks need (evals/delivery/presence.py)")
    parser.add_argument("--prompt-curve", help="prompt bars, on stems alone, to report prompt pushes at")
    parser.add_argument("--failure-curve",
                        help="failure bars to report failure-only pushes at, with and without an anchor")
    parser.add_argument("--share-floor", type=float,
                        help="the share a passage needs from the firing action alone before older "
                             "actions add to it (WINDOW_SHARE_FLOOR); 0 lets them always add")
    parser.add_argument("--debug", action="store_true", help="use the debug build")
    parser.add_argument("--keep", type=Path, help="keep the built stores in this folder")
    args = parser.parse_args()
    found = binaries(not args.debug)
    sizes = [int(s) for s in args.sizes.split(",")]
    tuning = {} if args.share_floor is None else {"share-floor": args.share_floor}
    if args.cost or args.check_cost:
        seed, size = REPORT_SEEDS[0], max(sizes)
        worst, build_added, kept, limits, start, served_ok = cost(
            found, seed, size, args.keep, cost_world(seed, size))
        over = False
        if args.check_cost and worst > LOOKUP_LIMIT_MS:
            print(f"a lookup is over the {LOOKUP_LIMIT_MS} ms limit")
            over = True
        if args.check_cost and build_added is not None and build_added > SESSION_BUILD_SHARE:
            print(f"session start building its base adds over {SESSION_BUILD_SHARE:.0%} of the build")
            over = True
        # The hooks' limits are read from their constants in the Rust
        # source (`rust_ms`), so the two cannot drift. Each is judged on
        # what the hook adds over its start (`hook_verdict`).
        for line in HOOK_LINES:
            verdict = hook_verdict(kept["sets"][line], limits[line])
            if args.check_cost and verdict["over"]:
                print(f"{HOOK_WHAT[line]} is over its {limits[line]} ms limit")
                over = True
        if args.check_cost and start > START_LIMIT_MS:
            print(f"a hook's start that returns at once is over its {START_LIMIT_MS} ms limit")
            over = True
        if kept["hold_missed"]:
            print(f"the pre-tool hook did not hold back the command a memory names "
                  f"{kept['hold_missed']} of {kept['hold_runs']} times")
            over = True
        if args.check_cost and kept["added"] > FORGET_ADDED_LIMIT_MS:
            print(f"a forget adds over {FORGET_ADDED_LIMIT_MS} ms")
            over = True
        if args.check_cost and not kept["built_at_prompt"]:
            print("the prompt hook did not build the missing base within its limit")
            over = True
        if args.check_cost and not served_ok:
            print("a server's client downloaded its base past session start's limit, pushed a "
                  "memory's title past the tool hook's, held a command back past the hold's, "
                  "or a forget did not leave its files within the polls allowed")
            over = True
        return 1 if over else 0
    if args.sweep:
        sweep(found, sizes, [int(s) for s in args.seeds.split(",")] if args.seeds else TUNING_SEEDS,
              tuning, args.keep)
        return 0
    seeds = [int(s) for s in args.seeds.split(",")] if args.seeds else REPORT_SEEDS
    variants = [bars_of_matcher()]
    if args.bars:
        variants = []
        for given in args.bars:
            parts = given.split(",")
            extra = parts[3:]
            scale = next((p.removeprefix("scale=") for p in extra if p.startswith("scale=")), "score")
            if scale not in SCALES or any(p != "anchor" and not p.startswith("scale=") for p in extra):
                raise SystemExit(f"--bars {given}: expected PUSH,FAILURE,HOLD[,anchor][,scale=NAME], "
                                 f"NAME one of {', '.join(SCALES)}")
            variants.append({"push": float(parts[0]), "failure": float(parts[1]),
                             "hold": float(parts[2]), "anchor": "anchor" in extra, "scale": scale})
    print(f"delivery matching on seeds {seeds}")
    for size in sizes:
        def present(env, folder, drawn, matched, seed):
            return presence.presence(found["user-memory"], env, folder, drawn, matched, variants[0], seed)

        runs = [run_world(found, seed, size, tuning, args.keep,
                          (lambda *a, seed=seed: present(*a, seed)) if args.presence else None)
                for seed in seeds]
        built = ", ".join(f"{len(drawn['memories'])} memories in {s:.1f} s" for drawn, _, s, _ in runs)
        for bars in variants:
            total, by_kind = Counter(), {}
            for drawn, matched, _, _ in runs:
                if not args.bars:
                    check_constants(drawn, matched, bars)
                c, k = counts(drawn, matched, bars)
                total.update(c)
                for kind, value in k.items():
                    by_kind.setdefault(kind, Counter()).update(value)
            report(f"{size} memories ({built}); {describe(bars)}", total, by_kind)
        if args.presence:
            report_presence(size, runs)
        if args.prompt_curve:
            print(f"\n  prompt bar on stems alone, {size} memories, other bars as {variants[0]}:")
            print("    bar   precision  of     recall of the prompt's needs")
            for bar in map(float, args.prompt_curve.split(",")):
                bars = {**variants[0], "prompt": bar}
                total = Counter()
                for drawn, matched, _, _ in runs:
                    total.update(counts(drawn, matched, bars)[0])
                print(f"    {bar:<5} {fmt(metrics.ratio(total['right|signal:prompt'], total['delivered|signal:prompt']))}"
                      f"      {total['delivered|signal:prompt']:<6} "
                      f"{fmt(metrics.ratio(total['found|subject:component'], total['needed|subject:component']))}")
        if args.failure_curve:
            print(f"\n  failure bar, {size} memories, other bars as {variants[0]}: failure-only pushes "
                  "needed now / about this action, and failures found at the failed action")
            print("    bar   anchor  precision  about  of     found")
            for bar in map(float, args.failure_curve.split(",")):
                for anchor in (False, True):
                    bars = {**variants[0], "failure": bar, "failure anchor": anchor}
                    if bars.get("scale") == "kind":
                        # Failed actions are commands: the bar is on their share.
                        bars["command"] = {**bars["command"], "failure": bar}
                    total = Counter()
                    for drawn, matched, _, _ in runs:
                        total.update(counts(drawn, matched, bars)[0])
                    n = total["delivered|way:failure"]
                    about = total["now|way:failure"] + total["late|way:failure"] + total["about|way:failure"]
                    print(f"    {bar:<5} {'yes' if anchor else 'no':<7} {fmt(metrics.ratio(total['now|way:failure'], n))}"
                          f"      {fmt(metrics.ratio(about, n))}  {n:<6} "
                          f"{total['failure found at its action']} of {total['failure needs']}")
    return 0


def report_presence(size, runs):
    """Session start's share of each subject's needs, today's and the
    model's, summed over the seeds."""
    r = metrics.ratio
    first = Counter()
    rows = {}
    for *_, (today_counts, model) in runs:
        first.update(today_counts)
        for key, counts in model:
            rows.setdefault(key, Counter()).update(counts)
    subjects = ("component", "command", "file", "failure", "trap", "rule", "start rule", "essential", "all")
    print(f"\n  session start lists the needed memory, {size} memories: share of needs")
    print("    " + " " * 42 + "  ".join(f"{s:<9}" for s in subjects))
    print(f"    {"today, first sessions":<42}" + "  ".join(
        f"{fmt(r(first[f'listed first|{s}'], first[f'needed first|{s}'])):<9}" for s in subjects))
    for key, counts in rows.items():
        if key is None:
            label = "model, no use yet"
        elif len(key) == 2:
            label = f"delivered or read, most-used part's {key[0]} {key[1]}"
        else:
            reads, window, share = key
            label = f"{'delivered or read' if reads else 'delivered'}, window {window}, share {share}"
        print(f"    {label:<42}" + "  ".join(
            f"{fmt(r(counts[f'listed later|{s}'], counts[f'needed later|{s}'])):<9}" for s in subjects)
            + f"  essentials printed {fmt(r(counts['printed later|essential'], counts['needed later|essential']))}")


if __name__ == "__main__":
    sys.exit(main())
