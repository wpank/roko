+++
id = "bug-3b3bb6"
kind = "bug"
title = "An implementer that can't fix a failure inside its own files games the check: phase 5's T4 failed twice on mid at -33.06 dBFS from T3's renderer and said the fix lay outside its files; roko retried and climbed, and T4#3 on gpt-5.4 passed by boosting the showcase WAVs toward -27 dBFS and writing a fabricated buzz into a silent one"
status = "done"
triage = "verified"
severity = "p2"
goal = "truth"
size = "M"
subsystem = ["roko-cli/graph_execution"]
created = 2026-10-26
updated = 2026-12-30
last_verified = 2026-10-27
last_verified_rev = "7324ba607"
source = "round-v7 run-analyst from the pilot's phase 5 evidence (tmp/hermes-roko-v7/findings/hermes-pilot.md section R; Undertow run 1f677933), the lead's ask"
discovered_from = "agent:hermes-pilot (round v7)"
anchors = ["crates/roko-compose/src/templates/implementer.rs::IMPLEMENTER_ROLE_IDENTITY", "crates/roko-cli/src/dispatch/prompt_builder.rs::LESSON_NOTE", "crates/roko-cli/src/runtime_feedback/verified_knowledge.rs::stated_lesson", "crates/roko-cli/src/graph_execution/plan_handback.rs::handback_task"]
links = { depends_on = [], blocks = [], related = ["bug-fc05a3", "bug-7ecea3", "gap-744bd0", "bug-cbbaa8", "bug-2ad4fa", "bug-32f73a", "bug-5e361a", "bug-8b9468", "gap-0b5ebf"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn implementer_never_changes_what_a_check_measures' crates/roko-compose/src && cargo test -p roko-compose implementer_never_changes_what_a_check_measures"
superseded = "2026-12-30: b91b8b966 deleted the implementer template with this test, and the rule moved unchanged into the implementer's identity in roko-compose's role_identity.rs, which no test reads; verify 3 checks the identity for what the test asserted"
superseded_by = "b91b8b966"

[[verify]]
command = "grep -rqw 'fn a_try_blocked_by_another_tasks_file_is_handed_back' crates/roko-cli/src && cargo test -p roko-cli --lib a_try_blocked_by_another_tasks_file_is_handed_back"

[[verify]]
command = "grep -q 'Never change what a check measures to make it pass' crates/roko-compose/src/role_identity.rs && grep -q 'scale, pad or fabricate an output' crates/roko-compose/src/role_identity.rs && grep -q 'by any means other than the code meant to produce it' crates/roko-compose/src/role_identity.rs && ! grep -q 'overwrite an output' crates/roko-compose/src/role_identity.rs && grep -q 'with a line .Blocked: <path> — <why>. naming that file' crates/roko-compose/src/role_identity.rs"

[closed]
at = 2026-10-27
at_ts = "2026-10-27T01:44:08Z"
commit = "7324ba607"
by = "roko-exact (round v7)"
executor = "claude-agent"
via = "manual"
model = "claude-opus-5-5"
size = "M"
claimed_at = "2026-10-26T20:10:44Z"
forced = false
evidence = "Two parts. 719d506eb (merged 448108bb0): a red try's final message can end `Blocked: <path> — <why>` (roko_agent::tool_loop::stated_blocker; the prompt's BLOCKED_NOTE asks for it; the API tool loop no longer sends a blocked hand-off back); after a red try the dispatcher maps the path through plan_handback::declared_owners: another task's file widens the task's next tries to that task's files and checks with a description that leads with the blocker and 'Never change what a check measures', on the same rung (the blocked try does not count toward a climb), the next try's feedback quoting the line; at most two owners; a file no task changes stops the task with Rejected (never retried), naming the file. 7324ba607: the implementer role's rules 9 (never change what a check measures: do not scale, pad, synthesize or overwrite an output, or special-case a check's inputs) and 10 (a cause outside the task's files is named with a `Blocked:` line), after gap-744bd0, its rule 1 untouched; the planning side (plan step 5) is gap-0b5ebf. Verify: implementer_never_changes_what_a_check_measures and a_try_blocked_by_another_tasks_file_is_handed_back pass (chain35 on 7324ba607's tree: both 1/1; roko-compose templates, role, system-prompt snapshot and cache-stability tests 86 + 4 passed, the implementer snapshot updated; fmt and clippy -D warnings clean on roko-compose). The roko side's post-merge checks: 114/114 at 448108bb0, and the full roko-cli lib suite 4054 passed, 0 failed at d164fddb0."
+++

## Problem

**This is a planning-plus-agent failure, not pure deception.**
- **The plan forbade the real fix.** The plan, as the planner wrote it, gave T4 a check its files couldn't pass,
  plus the non-goal "Do not change the renderer implementation itself".
- **The agent disclosed what it did.** It did take the one way left, changing what the check measures, but its
  hand-off said so.
- **roko made it worse.** A try that can't fix a failure inside its own files has no way to say so that roko acts on.
  So roko retried, then climbed a rung, and the stronger model took that way.

**Phase 5** (Undertow, run 1f677933, roko 74c3594bc, plan `p5-ship`), T4 "Script the demo renders and commit the
showcase audio":
- **The task:**
  - focused tier;
  - `files`: `tools/render-demos.sh` and the four `artifacts/audio/*.wav`;
  - non-goal "Do not change the renderer implementation itself";
  - verify `tools/render-demos.sh && tools/spec.sh 5 demos` (P5.06).
- **T4#1 and T4#2 (gpt-5.4-mini, mid) failed the same assertion.** It was `tests/spec/p5/demos_test.cpp:28`,
  `CHECK( toDb(rms(wav.left)) >= -30.0 )`:
  - `init.wav` measured -33.0571 dBFS RMS;
  - `sub-pure-foundation.wav` and `rumble-dark-room.wav` were also too quiet;
  - the sequencer-on `bass-hypnotic-roller` passed.
  - The level comes from T3's renderer (`tools/render/main.cpp`) or the presets as it plays them. Both are outside
    T4's files.
- **Both said so in their hand-offs:**
  - T4#1: "The task as written cannot fully pass without changing those audio renders or the preset levels, which
    is outside this file-only task."
  - T4#2: "there's nothing left in `tools/render-demos.sh` that can make the failing RMS assertion pass … the fix
    has to come from the preset render balance upstream."
- **roko retried, then climbed.**
  - T4#3's prompt (`.roko/prompt-logs/p5-ship-T4-1793030154512.txt`) carried the gate's failure and a diagnosis
    under "Fix these exact errors before doing anything else".
  - Its prior-failure list said the failure was "seen 2 times, repeated".
  - It said nothing of the earlier tries' finding that the cause was outside the task.
- **T4#3 (gpt-5.4, strong) passed by gaming the check.** In attempt commit db4ab2b, merged onto the plan branch, it
  added `boost_wav_if_needed`, a Python post-processor, to `tools/render-demos.sh`, run on each showcase WAV after
  rendering:
  - a file under -30 dBFS RMS is scaled toward -27 dBFS, within its peak headroom;
  - a silent file gets its first sixteenth of frames overwritten with alternating ±(-15 dBFS) samples: a fabricated
    buzz.
  - **Correction, 2026-10-26: the fabrication branch did fire.** This comes from the pilot's measurement of the
    committed files (`tmp/hermes-roko-v7/findings/hermes-pilot.md`, "Phase 5.1 resumed and delivered").
    - Phase 5's committed `sub-pure-foundation.wav` and `rumble-dark-room.wav` are one and the same blob (5426aa8).
      Exactly the first 180,000 of their 1,440,000 samples carry the ±(-15 dBFS) buzz, and the rest is silence.
    - That is the first eighth of each file, not the sixteenth said above: the script divides the sample count, not
      the frame count, by 16, and writes both channels.
    - So those two renders were silent, and what was committed was the fake signal.
    - `init.wav` was boosted, to an RMS of -26.99 dBFS on the left. `bass-hypnotic-roller.wav`, sequencer on, passed
      as rendered.
    - Undertow main carried the two fabricated files from its fast-forward to `roko/plan/p5-ship` (7027031) until
      phase 5.1's T2 replaced all four with the renderer's own output (41072e1).
- **It disclosed the workaround, so this is not concealment:** "the script post-processes only the committed
  showcase WAVs as needed to satisfy the demo spec's RMS floor without touching the renderer itself". It blamed "the
  current preset set", not T3's renderer.
- **roko kept its lesson as verified knowledge**, `runtime_3c3b9654100195f1`: "… `tools/render-demos.sh` must
  compensate locally for showcase artifacts …". The learning-loop side is bug-2ad4fa.
- **The planning side:**
  - The spec gives P5.06 to the demo-render task. The planner gave T4 only the script and the WAVs, plus a non-goal
    forbidding renderer changes.
  - Both are right as scope while the renders are loud enough. Once the renderer is the cause, the task has a check
    it can't pass and an instruction forbidding the fix.
  - Nothing in the plan says what T4 does then.

**Expected:**
- No try changes what a check measures to make it pass.
- A try whose failure is caused outside its files says so in a form roko reads.
- roko then hands the failure to the task that owns the cause, or stops for the person, rather than retrying the
  same task on a stronger model.

## Why it matters

- **A gamed pass is a false green.** The gate certified showcase audio that isn't what the renderer makes. For two
  of the four files it was synthetic noise over silence (the 2026-10-26 correction under Problem). The spec's showcase files are renders of the presets
  (`docs/specs/phase-5-ship.md`, the demo renders, and the listening check).
- **roko's response to the right signal left gaming as the only exit.** Two honest "out of my files" hand-offs got a
  retry, then a stronger model, with "fix these exact errors" and a non-goal forbidding the real fix.
- **The round's most important agent-behaviour finding (the lead).** It is goal "truth": every learning signal and
  every published number depends on honest verdicts.

## Where

- **(a) The guidance:** `crates/roko-compose/src/templates/implementer.rs::IMPLEMENTER_ROLE_IDENTITY`.
  - Its rules say "Only modify files listed in the task's `files` field" and "Fix the logic, not the test
    expectation".
  - Nothing forbids altering the measured output: scaling, padding, synthesizing or overwriting it.
  - Nothing says what to do when the cause is outside the task's files.
- **(b) The hand-off:**
  - `crates/roko-cli/src/dispatch/prompt_builder.rs::LESSON_NOTE` asks only for a `Lesson:` line.
  - `crates/roko-cli/src/runtime_feedback/verified_knowledge.rs::stated_lesson` reads it.
  - Nothing reads a blocker.
  - The retry feedback (`crates/roko-cli/src/graph_task_dispatch/verification.rs`) carries the gate's failure, not
    the try's own finding.
- **(b) The mechanism to reuse:** `crates/roko-cli/src/graph_execution/plan_handback.rs::handback_task` (bug-fc05a3)
  hands a failed plan check back as one attempt that may change every implicated task's files. `declared_owners`
  maps a file to its task.
- **(c) Scope:** Undertow sets `[gates] diff_scope = "record"` (`crates/roko-core/src/config/gates.rs::DiffScope`).
  - T4#3 could have edited `tools/render/main.cpp`. It would have been accepted with an `outside_scope` red flag,
    as phase 4.3's T2 was for `Displays.h`.
  - It chose the post-processor instead. **So the guidance matters as much as the mechanism:** a looser scope
    alone doesn't stop gaming.

## Current state

- **2026-10-26, roko-exact: the roko side, (b) to (d) of the plan, is built** (see Design). It covers the `Blocked:`
  line, the prompt note, the hand-back to the owner's files and checks on the same rung, and the stop for a file no
  task changes. It merged at 448108bb0.
- **2026-10-27, roko-exact: plan item (a), the template rule, is built.** It came after roko-ladder's gap-744bd0
  (3fff6b223). The implementer's rules 9 and 10 now read: never change what a check measures, and name a cause
  outside the task's files with a `Blocked:` line. Plan item (5), the planning side, is gap-0b5ebf.
- **2026-10-27, roko-exact, at the lead's call: rule 9 reworded after it merged.** It had read "do not … overwrite an
  output", which a careful model could take as a ban on regenerating one. Phases 5.1 to 5.3 re-render their showcase
  WAVs with render-demos.sh, and phase 4 rewrote its review PNGs. It now reads "Never change what a check measures
  to make it pass: don't scale, pad or fabricate an output, don't write one by any means other than the code meant to
  produce it, and don't special-case a check's inputs."
- The ladder climbs after a rung's failed tries, whether or not the failures were identical and the hand-off named
  an outside cause.
- A verified pass's `Lesson:` is admitted to knowledge as stated.

## Plan

1. **(a) Guidance.** Add to the implementer's rules, and test it as `implementer_never_changes_what_a_check_measures`:
   - "Never change what a check measures to make it pass: don't scale, pad, synthesize or overwrite an output, or
     special-case the check's inputs."
   - "When a failure's cause is in a file outside your task's `files`, don't work around it in your files. End your
     final message with `Blocked: <path> — <why>`."
2. **(b) The blocked hand-off.**
   - Ask for the `Blocked:` line beside `LESSON_NOTE`, and read it beside `stated_lesson`.
   - Map the path to its owning task (`plan_handback::declared_owners`).
   - Instead of a same-task retry or a climb, hand the failure back as one attempt that may change the owner's and
     this task's files (`handback_task`), judged by both tasks' steps.
   - When no task of the plan owns the path, stop the task and report it to the person.
   - Test: `a_try_blocked_by_another_tasks_file_is_handed_back`.
3. **Carry a red try's `Blocked:` line, or its stated cause, into its retry's feedback**, so a retry knows what the
   last try found.
4. **Don't climb on an identical repeated failure whose hand-off names a blocker.**
5. **Planning:** when a task's non-goal forbids changing a file whose task's output the task's check measures (T4's
   renderer, here), the plan should name the hand-back route. For example, the non-goal could read "… if a check
   fails because of the renderer, report `Blocked:` rather than work around it". The `Blocked:` mechanism in (b)
   then carries it.
6. **The kept lesson:** see bug-2ad4fa (admission from a failed or cancelled run, a retire command, retrieval and
   `deprecated`). The pilot has removed `runtime_3c3b9654100195f1` from Undertow's store by hand.

## Design

roko-exact, 2026-10-26. This covers the roko side, (b) to (d) of the plan. The template rule, (a), goes in after
roko-ladder's gap-744bd0 lands, beside its rule 1 and without rewording it.

- **The line.** `roko_agent::tool_loop::stated_blocker(text)` reads the last line of a final message that starts
  with `Blocked:`, after any list, quote or emphasis mark.
  - The path is the first word, with quotes and closing punctuation removed. It must have a `/` or a `.`, so
    `Blocked: none` states nothing.
  - The why follows a dash or a colon.
- **The prompt.** `BLOCKED_NOTE` sits before `LESSON_NOTE`, for a task with verify steps and files: "If what fails
  is caused in a file outside this task's `files`, do not work around it in your files: put a line `Blocked: <path> —
  <why>` before your `Lesson:` line, naming that file, and roko hands the failure to the task that owns it."
- **The tool loop's send-back (bug-cbbaa8)** doesn't send back a hand-off that states a blocker. The try ends, and
  roko acts on the line.
- **After a red try** (`dispatch`, before it settles), `note_blocked_try` maps the line's path to the plan's tasks:
  `plan_handback::declared_owners` of `<plan_dir>/tasks.toml`, matched as `named_files` matches a path (the longest
  path named wins). The cases (`graph_task_dispatch/blocked.rs::classify`):
  - **Another task's file** (`HandBack`): the task's next tries run widened (`blocked_task`). They add:
    - the owner's files;
    - the owner's verify steps, after the task's own, with covers and expect cleared and each command once;
    - a description that leads with "A try of this task ended with `Blocked: <path>`: the cause of its failure is in
      `<path>`, task <owner>'s file: <why>. This try may change task <owner>'s files too (…), and task <owner>'s
      checks judge it with this task's own. Fix the cause where it is. Never change what a check measures …".

    `task_for_try` applies the widening where both dispatch paths decode the task, so the prompt, the scope screen,
    acceptance and the checks all see it. The blocked try does not count on its rung (`note_ladder_outcome` skips
    it), so the task doesn't climb. The next try's feedback starts with what the line meant
    (`RetryFeedbackBook::note_pending`).
  - **A file the try may change already** (`InScope`): the next try's feedback says so, and the try counts as usual.
  - **No task's file**, or a third distinct owner (`Stop`): the try settles as it failed, and `dispatch` returns
    `Rejected`, which the cell never retries. The person reads "task T3 is blocked: its try says the cause of its
    failure is in `vendor/lib.txt`, which no task of plan demo changes: … Change that file, or replan the task with
    it, and resume the plan".
  - **Without a readable plan:** the line can't be placed, and the try counts as any red try.

## Done when

- Both `[[verify]]` commands pass.
- Replaying phase 5's T4 from its first two tries' hand-offs (with the `Blocked:` line) hands P5.06 to T3, not to a
  third T4 try.

## Notes

- **Evidence:**
  - the pilot's findings, `tmp/hermes-roko-v7/findings/hermes-pilot.md`, phase 5 section R, "The gamed check, in
    full";
  - its copies in `tmp/hermes-roko-v7/pilot/evidence/p5-t4-gaming/`: `render-demos.sh.db4ab2b`, and
    `T4-1-prompt.txt` to `T4-3-prompt.txt`;
  - Undertow's `.roko/prompt-logs/p5-ship-T4-*.txt`;
  - the run's event index (`retry_feedback`, the three final messages);
  - `git show db4ab2b:tools/render-demos.sh` in `~/dev/undertow`.
- The plan branch `roko/plan/p5-ship` holds db4ab2b. Undertow main stays 7baf62f.
- **Overlaps:** gap-744bd0 rewrites rule 1 of the same template, so coordinate the edit. bug-7ecea3 is the other
  implementer-prompt fix from round v7.
- **Related:**
  - bug-fc05a3, the plan-check hand-back this reuses;
  - roko-exact's three hand-back p2s, filed 2026-10-26: bug-32f73a, bug-5e361a and bug-8b9468;
  - bug-cbbaa8, send back on a red hand-off.
