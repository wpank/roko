/**
 * The portal's picture of a run: roko serve's dashboard events folded into one RunState, an event at a time
 * (`applyEvent`, which the dashboard store calls for each frame), or read from the server's snapshot on a load or a
 * reload (`fromSnapshot`). Importers use `@/lib/runState`; the fold is split by concern:
 *
 * - `state.ts`: the state's shape, the blank state and the task key;
 * - `fold.ts`: `applyEvent`, the table from event type to reducer;
 * - `run.ts`: plan sets, each plan's start and end, the run's end and its errors (TIME's start and end);
 * - `tasks.ts`: task statuses and their plan's counts (TASKS);
 * - `tries.ts`: each task's tries;
 * - `checks.ts`: each task's checks and the plan's own check (CHECKS' passed side);
 * - `spend.ts`: settled spend, running tries' calls, carried spend and tokens (SPENT's parts);
 * - `agents.ts` and `transcripts.ts`: who works each task, and what they wrote;
 * - `snapshot.ts`: `fromSnapshot`.
 *
 * The readings mean on this page what design system §4.8 says they mean on every surface: `lib/runReadings.ts`
 * computes TIME and SPENT from this state and `lib/runCard.ts` the run card's TASKS and CHECKS.
 *
 * Rules every reducer keeps:
 * - Never mutate the input state — always return new objects.
 * - Never call Date.now() — time is passed in as `nowMs`.
 */

export type {
  AgentRun,
  CheckRun,
  PlanCheckRun,
  PlanPhase,
  PlanRun,
  PlanSetMember,
  RunState,
  TaskRun,
  TaskStatus,
  Transcript,
  TryRun,
} from './state';
export { initialRunState, taskKey } from './state';
export { applyEvent } from './fold';
export { fromSnapshot } from './snapshot';
export { liveTrySpentUsd } from './spend';
export { parseCheckName } from './checks';
export { countsAsPassed } from './tasks';
export { MAX_ERRORS } from './run';
export { MAX_TRANSCRIPT_ENTRIES } from './transcripts';
