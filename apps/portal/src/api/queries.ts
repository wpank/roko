/**
 * Roko Portal — React Query hooks
 *
 * All network I/O that the portal views use lives here.  Every hook delegates
 * to `api` from `@/api/client` and is typed with the wire contracts from
 * `@/api/contracts`.
 *
 * Conventions:
 *  - IDs are encoded with `encodeURIComponent` before interpolation.
 *  - Mutations that change a plan (save, generate, revise) invalidate the
 *    plan list, plan tasks, plan source and validation caches.
 *  - Run / cancel invalidate the plan list only.
 *  - A review decision invalidates the plan's tasks.
 *  - What the plans' files say (the plan list, a plan's tasks, source and
 *    validation) is read again when the window regains focus and when the
 *    event stream says the files may have changed (`invalidatePlanFiles`,
 *    called by useStateHubSSE): the stream carries runs, not files.
 *  - No optimistic updates.
 *  - Errors propagate as `ApiError`; callers read `.body` for detail.
 */

import { useQuery, useQueries, useMutation, useQueryClient } from '@tanstack/react-query';
import type { QueryClient } from '@tanstack/react-query';
import { api, ApiError } from '@/api/client';
import { isWriteEvent } from '@/lib/writing';
import type {
  WireDashboardEvent,
  WirePlanDetail,
  WirePlanSummary,
  WirePlanTasks,
  WirePlanSource,
  WireValidation,
  WireStatus,
  WireSourceSaved,
  WireAccepted,
  WireWriteAccepted,
  WireOperation,
  WireTaskDiff,
  WireReviewDecision,
  WireRunDiff,
  WireRunSummary,
} from '@/api/contracts';

// ---------------------------------------------------------------------------
// Query keys
// ---------------------------------------------------------------------------

export const queryKeys = {
  plans: ['plans'] as const,
  planTasks: (id: string) => ['plans', id, 'tasks'] as const,
  planSource: (id: string) => ['plans', id, 'source'] as const,
  validation: (id: string) => ['plans', id, 'validation'] as const,
  taskDiff: (id: string, taskId: string) => ['plans', id, 'diff', taskId] as const,
  /** A plan's detail as it stood when `stamp` (its last run's end) was current. */
  planDetail: (id: string, stamp: string) => ['plans', id, 'detail', stamp] as const,
  /** A run's summary as it stood when `stamp` was current: a run's index is complete only once the run ends. */
  runSummary: (runId: string, stamp: string) => ['runs', runId, 'summary', stamp] as const,
  runDiff: (runId: string) => ['runs', runId, 'diff'] as const,
  runFacts: (id: string, stamp: string) => ['plans', id, 'run-facts', stamp] as const,
  workspace: ['workspace'] as const,
};

// ---------------------------------------------------------------------------
// Workspace
// ---------------------------------------------------------------------------

export interface WorkspaceInfo {
  name: string;
  path: string;
  branch: string | null;
}

function basename(path: string): string {
  return path.replace(/\\/g, '/').split('/').filter(Boolean).pop() ?? path;
}

export function useWorkspace() {
  return useQuery<WorkspaceInfo>({
    queryKey: queryKeys.workspace,
    queryFn: async () => {
      const status = await api.get<WireStatus>('/api/status');
      return {
        name: basename(status.workdir),
        path: status.workdir,
        branch: status.git_branch ?? null,
      };
    },
  });
}

// ---------------------------------------------------------------------------
// Plans
// ---------------------------------------------------------------------------

/** The reads of one plan's files, by the third part of their keys. */
const PLAN_FILE_READS: ReadonlySet<string> = new Set(['tasks', 'source', 'validation']);

/**
 * Mark every read of the plans' files stale (the plan list, and each plan's tasks, source and validation), so the ones
 * on screen are read again. A plan written, edited or deleted outside the portal (a terminal, Hermes, an editor, a
 * `git pull`) reaches the portal only through these reads.
 */
export function invalidatePlanFiles(queryClient: QueryClient): Promise<void> {
  return queryClient.invalidateQueries({
    predicate: ({ queryKey }) =>
      queryKey[0] === 'plans' && (queryKey.length === 1 || PLAN_FILE_READS.has(String(queryKey[2]))),
  });
}

/**
 * Whether `event` says the plans' files may have changed: a plan write started or ended (its row comes or goes,
 * gap-f8c57a), a run loaded its plans (one may be new to the portal), or a run ended (its plans' files may say so).
 */
export function planFilesChangedBy(event: WireDashboardEvent): boolean {
  return isWriteEvent(event) || event.type === 'plan_set_loaded' || event.type === 'run_completed';
}

/**
 * The plan list, with a row for each plan being written (gap-f8c57a). While a write runs, the list is read again
 * every 2 s: its row's spend moves as its calls settle, and its plan replaces it. Coming back to the window reads it
 * again: plans come and go on disk.
 */
export function usePlans() {
  return useQuery<WirePlanSummary[]>({
    queryKey: queryKeys.plans,
    queryFn: () => api.get<WirePlanSummary[]>('/api/plans?writing=true'),
    refetchInterval: (query) => (query.state.data?.some((row) => row.writing) ? 2_000 : false),
    refetchOnWindowFocus: 'always',
  });
}

export function usePlanTasks(id: string | undefined) {
  return useQuery<WirePlanTasks>({
    queryKey: queryKeys.planTasks(id ?? ''),
    queryFn: () =>
      api.get<WirePlanTasks>(`/api/plans/${encodeURIComponent(id!)}/tasks`),
    enabled: Boolean(id),
    refetchOnWindowFocus: 'always',
  });
}

function getPlanSource(id: string): Promise<WirePlanSource> {
  return api.get<WirePlanSource>(`/api/plans/${encodeURIComponent(id)}/source`);
}

export function usePlanSource(id: string | undefined, enabled = true) {
  return useQuery<WirePlanSource>({
    queryKey: queryKeys.planSource(id ?? ''),
    queryFn: () => getPlanSource(id!),
    enabled: Boolean(id) && enabled,
    refetchOnWindowFocus: 'always',
  });
}

/** Read plan `id`'s source now, into its cache entry: what a save would replace. */
export function readPlanSource(queryClient: QueryClient, id: string): Promise<WirePlanSource> {
  return queryClient.fetchQuery({
    queryKey: queryKeys.planSource(id),
    queryFn: () => getPlanSource(id),
    staleTime: 0,
  });
}

export function useValidation(id: string | undefined) {
  return useQuery<WireValidation>({
    queryKey: queryKeys.validation(id ?? ''),
    // No body: validate the saved file (ask P-3).
    queryFn: () =>
      api.post<WireValidation>(`/api/plans/${encodeURIComponent(id!)}/validate`),
    enabled: Boolean(id),
    refetchOnWindowFocus: 'always',
  });
}

// ---------------------------------------------------------------------------
// Plan mutations — save, generate, revise
// ---------------------------------------------------------------------------

export function useSavePlanSource() {
  const queryClient = useQueryClient();
  return useMutation<WireSourceSaved, ApiError, { id: string; toml: string }>({
    mutationFn: ({ id, toml }) =>
      api.put<WireSourceSaved>(
        `/api/plans/${encodeURIComponent(id)}/source`,
        { toml },
      ),
    onSuccess: (_data, { id }) => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.plans });
      void queryClient.invalidateQueries({ queryKey: queryKeys.planTasks(id) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.planSource(id) });
      void queryClient.invalidateQueries({
        queryKey: queryKeys.validation(id),
      });
    },
  });
}

export function useGeneratePlan() {
  const queryClient = useQueryClient();
  return useMutation<WireWriteAccepted, ApiError, { prompt: string }>({
    mutationFn: ({ prompt }) =>
      api.post<WireWriteAccepted>('/api/plans/generate', { prompt }),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.plans });
    },
  });
}

export function useRevisePlan() {
  const queryClient = useQueryClient();
  return useMutation<WireWriteAccepted, ApiError, { id: string; feedback: string }>({
    mutationFn: ({ id, feedback }) =>
      api.post<WireWriteAccepted>(
        `/api/plans/${encodeURIComponent(id)}/revise`,
        { feedback },
      ),
    onSuccess: (_data, { id }) => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.plans });
      void queryClient.invalidateQueries({ queryKey: queryKeys.planTasks(id) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.planSource(id) });
      void queryClient.invalidateQueries({
        queryKey: queryKeys.validation(id),
      });
    },
  });
}

// ---------------------------------------------------------------------------
// Run control mutations
// ---------------------------------------------------------------------------

export function useRunPlan() {
  const queryClient = useQueryClient();
  return useMutation<WireAccepted, ApiError, { id: string; resume?: boolean }>({
    mutationFn: ({ id, resume }) =>
      api.post<WireAccepted>(
        `/api/plans/${encodeURIComponent(id)}/execute`,
        resume ? { resume: true } : undefined,
      ),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.plans });
    },
  });
}

export function useRunPlans() {
  const queryClient = useQueryClient();
  return useMutation<WireAccepted, ApiError, { plans?: string[] }>({
    mutationFn: ({ plans }) =>
      api.post<WireAccepted>('/api/plans/execute', plans ? { plans } : {}),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.plans });
    },
  });
}

export function useCancelPlan() {
  const queryClient = useQueryClient();
  return useMutation<unknown, ApiError, { id: string }>({
    mutationFn: ({ id }) =>
      api.post<unknown>(`/api/plans/${encodeURIComponent(id)}/cancel`),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.plans });
    },
  });
}

// ---------------------------------------------------------------------------
// Task reviews — a Graph run holds a verified attempt until someone decides
// ---------------------------------------------------------------------------

function taskPath(id: string, taskId: string): string {
  return `/api/plans/${encodeURIComponent(id)}/tasks/${encodeURIComponent(taskId)}`;
}

export function useTaskDiff(id: string, taskId: string, enabled = true) {
  return useQuery<WireTaskDiff>({
    queryKey: queryKeys.taskDiff(id, taskId),
    queryFn: () => api.get<WireTaskDiff>(`${taskPath(id, taskId)}/diff`),
    enabled,
    retry: false,
  });
}

/** What the plan's detail says of its run that only the run's request and roko serve know. */
export interface RunFacts {
  /**
   * What the run may spend: the cap its request set (gap-acfe4b), else the plan's budget (`[budget] max_plan_usd`,
   * PORTAL-14), or null when neither is set.
   */
  capUsd: number | null;
  /** When roko accepted the run, in ms (gap-c1726f), or null when serve doesn't say. */
  startedAtMs: number | null;
}

function fetchRunFacts(id: string): Promise<RunFacts> {
  return fetchPlanDetail(id).then((detail) => {
    const started = detail.last_run?.started_at ? Date.parse(detail.last_run.started_at) : Number.NaN;
    return {
      capUsd: detail.last_run?.max_usd ?? detail.plan_cap_usd,
      startedAtMs: Number.isFinite(started) ? started : null,
    };
  });
}

/**
 * What the plan's detail names of its run (its caps and `last_run.started_at`). `stamp` changes when the
 * run starts and ends, so it is read then; while the run is `live` and the detail doesn't name its start yet (the
 * run's checkpoint comes a moment after it starts), it is read again every 5 s.
 */
export function useRunFacts(id: string, live: boolean, stamp: string) {
  return useQuery<RunFacts>({
    queryKey: queryKeys.runFacts(id, stamp),
    queryFn: () => fetchRunFacts(id),
    retry: false,
    refetchInterval: (query) => (live && query.state.data?.startedAtMs == null ? 5_000 : false),
  });
}

/**
 * When roko accepted each of `runs`, by plan id: what the plan list's and the top bar's clocks count from, as TIME
 * does (bug-b6d5cb). Each is read as useRunFacts reads it, with the same key, so the plan open on its page costs no
 * second request.
 */
export function useRunStarts(
  runs: ReadonlyArray<{ id: string; live: boolean; stamp: string }>,
): Readonly<Record<string, number>> {
  return useQueries({
    queries: runs.map(({ id, live, stamp }) => ({
      queryKey: queryKeys.runFacts(id, stamp),
      queryFn: () => fetchRunFacts(id),
      retry: false,
      refetchInterval: (query: { state: { data?: RunFacts } }) =>
        live && query.state.data?.startedAtMs == null ? 5_000 : false,
    })),
    combine: (results) =>
      Object.fromEntries(
        results.flatMap((result, i) => {
          const at = result.data?.startedAtMs;
          return at == null ? [] : [[runs[i]!.id, at]];
        }),
      ),
  });
}

/**
 * A plan's detail: its last run and the run a resume would continue. `stamp` names the live run state it goes
 * with (when the plan and its run last ended), so the detail is read again once a run ends.
 */
export function usePlanDetail(id: string, stamp: string, enabled = true) {
  return useQuery<WirePlanDetail>({
    queryKey: queryKeys.planDetail(id, stamp),
    queryFn: () => fetchPlanDetail(id),
    enabled,
  });
}

/** How many times a run's summary is read, a second apart, while it names no result yet. */
const RESULT_READS = 15;

/**
 * Run `runId`'s summary: where its work went (`result`, null when it has none) and whose rates estimated its spend
 * (`cost_priced_as`). `stamp` is the plan's detailStamp, so the summary is read again when the plan and its run end; a
 * result lands a moment after the run's end, so while it names none the summary is read again each second,
 * RESULT_READS times at most.
 */
export function useRunSummary(runId: string | null, stamp: string) {
  return useQuery<WireRunSummary>({
    queryKey: queryKeys.runSummary(runId ?? '', stamp),
    queryFn: () => api.get<WireRunSummary>(`/api/runs/${encodeURIComponent(runId!)}/summary`),
    enabled: runId !== null,
    retry: false,
    refetchInterval: (query) =>
      (query.state.data?.result ?? null) === null && query.state.dataUpdateCount < RESULT_READS ? 1_000 : false,
  });
}

/** The files run `runId`'s work changes, with their patches. */
export function useRunDiff(runId: string | null, enabled = true) {
  return useQuery<WireRunDiff>({
    queryKey: queryKeys.runDiff(runId ?? ''),
    queryFn: () => api.get<WireRunDiff>(`/api/runs/${encodeURIComponent(runId!)}/diff`),
    enabled: runId !== null && enabled,
    retry: false,
  });
}

/** Approve or reject a held task; the run waiting on it reads the decision. */
export function useSubmitReview() {
  const queryClient = useQueryClient();
  return useMutation<unknown, ApiError, { id: string; taskId: string } & WireReviewDecision>({
    mutationFn: ({ id, taskId, decision, comment }) =>
      api.post<unknown>(
        `${taskPath(id, taskId)}/review`,
        comment === undefined ? { decision } : { decision, comment },
      ),
    onSuccess: (_data, { id }) => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.planTasks(id) });
    },
  });
}

// ---------------------------------------------------------------------------
// Plain async helpers (not React Query hooks)
// ---------------------------------------------------------------------------

/**
 * Returns `true` when a plan with the given id exists (200 OK), `false` on 404.
 * Used to poll until a generated plan lands (the accepted response names it).
 * Any error other than 404 propagates.
 */
export async function planExists(id: string): Promise<boolean> {
  try {
    await api.get<unknown>(`/api/plans/${encodeURIComponent(id)}`);
    return true;
  } catch (err) {
    if (err instanceof ApiError && err.status === 404) return false;
    throw err;
  }
}

/**
 * Fetches one plan's summary with the run a resume would continue (`resumable_run`), read fresh each time:
 * Run and Run again read it before a run that would set that run aside (gap-0eb763).
 */
export async function fetchPlanDetail(id: string): Promise<WirePlanDetail> {
  return api.get<WirePlanDetail>(`/api/plans/${encodeURIComponent(id)}`);
}

/**
 * Fetches an async operation by id.  Returns `null` on 404 (operation not yet
 * written or already GC'd).  Any other error propagates.
 */
export async function fetchOperation(id: string): Promise<WireOperation | null> {
  try {
    return await api.get<WireOperation>(
      `/api/operations/${encodeURIComponent(id)}`,
    );
  } catch (err) {
    if (err instanceof ApiError && err.status === 404) return null;
    throw err;
  }
}
