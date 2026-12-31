//! The spend ceilings a paid model call is held to beside a plan run's own
//! budget: `[budget] max_daily_usd`, what all the runs and commands of a
//! workspace may spend in one UTC day, and `[budget] max_session_usd`, what
//! one ACP or chat session may spend. `max_plan_usd` caps a plan run and
//! nothing else. Plan runs, chat, ACP, research, plan writing, the vision
//! loop, roko serve's dispatch and runs, the per-agent sidecar, dream cycles
//! and distillation ask them before each model call. Serve's provider probe
//! records its cost but is not refused on a spent day.
//!
//! # The day
//!
//! [`DailyCeiling`] reads the day's spend from `.roko/learn/costs.jsonl`,
//! where every paid call's cost lands ([`crate::costs_log`]), again before
//! each admission, so what another process recorded meanwhile counts at
//! once. The read is incremental ([`DayLog`]): the rows appended since the
//! last read, and the day's rotated archives again only after the log
//! rotates. A caller adds what it spent that the log does not hold yet
//! ([`Unlogged`]): the calls of a prompt, a turn or an attempt whose row is
//! written when it ends. Another unit's calls count once its row lands, so
//! the day can overshoot its ceiling by the calls running when it is
//! reached.
//!
//! The ceiling fails closed. A call whose cost was never priced makes the
//! day's spend unknown, and so does a costs log that cannot be read: either
//! refuses the next call while the ceiling is set. `0`, the default, turns
//! it off, and then nothing is read.
//!
//! # The session
//!
//! [`SessionCeiling`] keeps what one session spent, in memory, across its
//! prompts or turns. An unpriced call leaves it unknown, which refuses the
//! next call, as the day does.
//!
//! # One unit of work
//!
//! [`SpendGuard`] holds one unit of work (a chat turn, an ACP prompt, a
//! planner or research call) to both. It is asked before each model call
//! ([`SpendGuard::admit`], or as the [`TurnBudget`] roko's own tool loop
//! asks), and records each call's cost into the session and into the day's
//! unlogged spend. Make one per unit: its unlogged spend is the unit's until
//! the unit's row reaches the log. [`SpendLeft`] says what the turn, the
//! session and the day have left, for an agent that keeps a limit of its own
//! (the Claude CLI's `--max-budget-usd`).
//!
//! A config that set `max_plan_usd` and relied on it to cap a session or a
//! day is told once that it does not ([`warn_plan_cap_scope_once`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Once, OnceLock};

use roko_agent::Usage;
use roko_agent::tool_loop::TurnBudget;
use roko_core::config::BudgetConfig;

use crate::costs_log::{DayLog, DaySpend};

const MICRO_USD_PER_USD: f64 = 1_000_000.0;

/// The daily ceiling's key.
pub const DAILY_KEY: &str = "budget.max_daily_usd";
/// The session cap's key.
pub const SESSION_KEY: &str = "budget.max_session_usd";

/// A `[budget]` spend ceiling, read from its key's value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ceiling {
    /// `0`, the default: no ceiling.
    Off,
    /// The ceiling, in millionths of one USD.
    MicroUsd(u64),
    /// A negative, NaN or infinite value: no call can be shown to fit under
    /// it, so every call is refused.
    Malformed(f32),
}

impl Ceiling {
    /// The ceiling a `[budget]` key's value sets.
    #[must_use]
    pub fn from_usd(value: f32) -> Self {
        if value == 0.0 {
            Self::Off
        } else if value.is_finite() && value > 0.0 {
            Self::MicroUsd(usd_to_micro_usd(f64::from(value)).max(1))
        } else {
            Self::Malformed(value)
        }
    }

    /// Whether it is off.
    #[must_use]
    pub const fn is_off(self) -> bool {
        matches!(self, Self::Off)
    }

    /// The ceiling in USD; `None` when it is off or malformed.
    #[must_use]
    pub fn usd(self) -> Option<f64> {
        match self {
            Self::MicroUsd(ceiling) => Some(micro_usd_to_usd(ceiling)),
            Self::Off | Self::Malformed(_) => None,
        }
    }
}

/// Spend a caller made that the costs log does not hold yet: the calls of a
/// unit of work whose row is written when it ends.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Unlogged {
    /// What its priced calls cost, in millionths of one USD.
    pub micro_usd: u64,
    /// Its calls whose cost was never priced.
    pub unpriced_calls: usize,
}

impl Unlogged {
    /// One call that cost `cost_usd`; unless `priced`, what it cost is
    /// unknown.
    #[must_use]
    pub fn call(cost_usd: f64, priced: bool) -> Self {
        if priced {
            Self {
                micro_usd: usd_to_micro_usd(cost_usd),
                unpriced_calls: 0,
            }
        } else {
            Self {
                micro_usd: 0,
                unpriced_calls: 1,
            }
        }
    }

    /// This spend and `other`'s.
    #[must_use]
    pub const fn plus(self, other: Self) -> Self {
        Self {
            micro_usd: self.micro_usd.saturating_add(other.micro_usd),
            unpriced_calls: self.unpriced_calls.saturating_add(other.unpriced_calls),
        }
    }

    /// What is left of this spend once `logged` of it reached the log.
    #[must_use]
    pub const fn less(self, logged: Self) -> Self {
        Self {
            micro_usd: self.micro_usd.saturating_sub(logged.micro_usd),
            unpriced_calls: self.unpriced_calls.saturating_sub(logged.unpriced_calls),
        }
    }

    /// The priced spend in USD.
    #[must_use]
    pub fn usd(self) -> f64 {
        micro_usd_to_usd(self.micro_usd)
    }
}

/// Why no further model call may start under a spend ceiling.
#[derive(Debug, Clone, PartialEq)]
pub enum SpendStop {
    /// Today's spend reached `budget.max_daily_usd`.
    DaySpent {
        /// Today's spend, in millionths of one USD.
        spent_micro_usd: u64,
        /// The ceiling, in millionths of one USD.
        ceiling_micro_usd: u64,
    },
    /// Today's spend includes calls whose cost was never priced.
    DayUnpriced {
        /// How many.
        calls: usize,
        /// The ceiling, in millionths of one USD.
        ceiling_micro_usd: u64,
    },
    /// The costs log could not be read, so today's spend is unknown.
    DayUnreadable {
        /// The log.
        path: PathBuf,
        /// Why it could not be read.
        error: String,
        /// The ceiling, in millionths of one USD.
        ceiling_micro_usd: u64,
    },
    /// The session's spend reached `budget.max_session_usd`.
    SessionSpent {
        /// The session's spend, in millionths of one USD.
        spent_micro_usd: u64,
        /// The cap, in millionths of one USD.
        ceiling_micro_usd: u64,
    },
    /// The session made calls whose cost was never priced.
    SessionUnpriced {
        /// How many.
        calls: usize,
        /// The cap, in millionths of one USD.
        ceiling_micro_usd: u64,
    },
    /// `key`'s value is negative, NaN or infinite.
    Malformed {
        /// The key.
        key: &'static str,
        /// Its value.
        value: f32,
    },
}

impl SpendStop {
    /// The `[budget]` key behind the stop.
    #[must_use]
    pub const fn key(&self) -> &'static str {
        match self {
            Self::DaySpent { .. } | Self::DayUnpriced { .. } | Self::DayUnreadable { .. } => {
                DAILY_KEY
            }
            Self::SessionSpent { .. } | Self::SessionUnpriced { .. } => SESSION_KEY,
            Self::Malformed { key, .. } => key,
        }
    }

    /// Whether the spend the ceiling counts reached it, rather than being
    /// unknown or the ceiling malformed.
    #[must_use]
    pub const fn is_spent(&self) -> bool {
        matches!(self, Self::DaySpent { .. } | Self::SessionSpent { .. })
    }
}

impl std::fmt::Display for SpendStop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DaySpent {
                spent_micro_usd,
                ceiling_micro_usd,
            } => write!(
                f,
                "daily budget exhausted: ${:.4} spent today (UTC) of {DAILY_KEY} = ${:.4}",
                micro_usd_to_usd(*spent_micro_usd),
                micro_usd_to_usd(*ceiling_micro_usd)
            ),
            Self::DayUnpriced {
                calls,
                ceiling_micro_usd,
            } => write!(
                f,
                "{DAILY_KEY} = ${:.4} cannot be enforced: today's spend (UTC) includes {calls} \
                 provider call(s) whose cost was never priced; give their models a price in \
                 [models]",
                micro_usd_to_usd(*ceiling_micro_usd)
            ),
            Self::DayUnreadable {
                path,
                error,
                ceiling_micro_usd,
            } => write!(
                f,
                "{DAILY_KEY} = ${:.4} cannot be enforced: today's spend cannot be read from {}: \
                 {error}",
                micro_usd_to_usd(*ceiling_micro_usd),
                path.display()
            ),
            Self::SessionSpent {
                spent_micro_usd,
                ceiling_micro_usd,
            } => write!(
                f,
                "session budget exhausted: ${:.4} spent this session of {SESSION_KEY} = ${:.4}",
                micro_usd_to_usd(*spent_micro_usd),
                micro_usd_to_usd(*ceiling_micro_usd)
            ),
            Self::SessionUnpriced {
                calls,
                ceiling_micro_usd,
            } => write!(
                f,
                "{SESSION_KEY} = ${:.4} cannot be enforced: this session made {calls} model \
                 call(s) whose cost was never priced; give their models a price in [models]",
                micro_usd_to_usd(*ceiling_micro_usd)
            ),
            Self::Malformed { key, value } => write!(
                f,
                "{key} = {value} is not a ceiling: set a positive amount, or 0 for unlimited"
            ),
        }
    }
}

impl std::error::Error for SpendStop {}

/// The process's shared daily ceilings, by costs log and ceiling bits
/// ([`DailyCeiling::shared`]).
type SharedDailyCeilings = parking_lot::Mutex<HashMap<(PathBuf, u32), Arc<DailyCeiling>>>;

static SHARED_DAILY_CEILINGS: OnceLock<SharedDailyCeilings> = OnceLock::new();

/// `[budget] max_daily_usd` over one workspace's costs log, read again
/// before every admission (see the module docs). Its reader keeps its place
/// in the log, so one is shared per process and log ([`Self::shared`]).
pub struct DailyCeiling {
    ceiling: Ceiling,
    /// The costs log and its incremental reader; `None` reads nothing and
    /// counts only the spend callers pass.
    log: Option<(PathBuf, parking_lot::Mutex<DayLog>)>,
    /// Which UTC calendar day it is: the clock's. A test fixes it, so the
    /// day it stamps its rows with is the day the ceiling reads.
    today: fn() -> chrono::NaiveDate,
}

impl std::fmt::Debug for DailyCeiling {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DailyCeiling")
            .field("ceiling", &self.ceiling)
            .field("log", &self.log.as_ref().map(|(path, _)| path))
            .finish_non_exhaustive()
    }
}

impl DailyCeiling {
    /// `budget.max_daily_usd` over `workdir`'s costs log ([`Self::shared`]).
    #[must_use]
    pub fn for_workspace(workdir: &Path, budget: &BudgetConfig) -> Arc<Self> {
        Self::shared(
            roko_fs::RokoLayout::for_project(workdir).costs_path(),
            budget.max_daily_usd,
        )
    }

    /// The process's ceiling of `max_daily_usd` over the costs log at
    /// `costs_path`, made on first use and shared by every caller that reads
    /// that log under that ceiling, so each reads only what was appended
    /// since any of them last read it. A ceiling of `0` reads nothing and is
    /// not kept.
    #[must_use]
    pub fn shared(costs_path: PathBuf, max_daily_usd: f32) -> Arc<Self> {
        if Ceiling::from_usd(max_daily_usd).is_off() {
            return Arc::new(Self::off());
        }
        let key = (costs_path.clone(), max_daily_usd.to_bits());
        let mut shared = SHARED_DAILY_CEILINGS
            .get_or_init(SharedDailyCeilings::default)
            .lock();
        Arc::clone(
            shared
                .entry(key)
                .or_insert_with(|| Arc::new(Self::at(costs_path, max_daily_usd))),
        )
    }

    /// A ceiling of `max_daily_usd` over the costs log at `costs_path`.
    #[must_use]
    pub fn at(costs_path: impl Into<PathBuf>, max_daily_usd: f32) -> Self {
        let path = costs_path.into();
        Self {
            ceiling: Ceiling::from_usd(max_daily_usd),
            log: Some((path.clone(), parking_lot::Mutex::new(DayLog::new(path)))),
            today: utc_today,
        }
    }

    /// A ceiling of `max_daily_usd` that reads no log: it counts only the
    /// spend its callers pass.
    #[must_use]
    pub fn without_log(max_daily_usd: f32) -> Self {
        Self {
            ceiling: Ceiling::from_usd(max_daily_usd),
            log: None,
            today: utc_today,
        }
    }

    /// No ceiling.
    #[must_use]
    pub fn off() -> Self {
        Self::without_log(0.0)
    }

    /// Read the day `today` says it is, instead of the clock's.
    #[must_use]
    pub const fn with_today(mut self, today: fn() -> chrono::NaiveDate) -> Self {
        self.today = today;
        self
    }

    /// The ceiling.
    #[must_use]
    pub const fn ceiling(&self) -> Ceiling {
        self.ceiling
    }

    /// Whether it is off.
    #[must_use]
    pub const fn is_off(&self) -> bool {
        self.ceiling.is_off()
    }

    /// The costs log it reads, if any.
    #[must_use]
    pub fn costs_path(&self) -> Option<&Path> {
        self.log.as_ref().map(|(path, _)| path.as_path())
    }

    /// Whether today's spend, as the log holds it now plus `unlogged`,
    /// admits one more model call: what is left of the ceiling, in USD, or
    /// `None` without one. Re-reads the log's new rows.
    ///
    /// # Errors
    ///
    /// [`SpendStop`] when the day is spent, its spend is unknown (an
    /// unpriced call, an unreadable log), or the ceiling is malformed.
    pub fn admit(&self, unlogged: Unlogged) -> Result<Option<f64>, SpendStop> {
        let ceiling_micro_usd = match self.ceiling {
            Ceiling::Off => return Ok(None),
            Ceiling::Malformed(value) => {
                return Err(SpendStop::Malformed {
                    key: DAILY_KEY,
                    value,
                });
            }
            Ceiling::MicroUsd(ceiling) => ceiling,
        };
        let logged =
            match &self.log {
                None => DaySpend::default(),
                Some((path, log)) => log.lock().spend_on((self.today)()).map_err(|error| {
                    SpendStop::DayUnreadable {
                        path: path.clone(),
                        error: error.to_string(),
                        ceiling_micro_usd,
                    }
                })?,
            };
        let unpriced = logged
            .unpriced_calls
            .saturating_add(unlogged.unpriced_calls);
        if unpriced > 0 {
            return Err(SpendStop::DayUnpriced {
                calls: unpriced,
                ceiling_micro_usd,
            });
        }
        let spent_micro_usd = usd_to_micro_usd(logged.cost_usd).saturating_add(unlogged.micro_usd);
        if spent_micro_usd >= ceiling_micro_usd {
            return Err(SpendStop::DaySpent {
                spent_micro_usd,
                ceiling_micro_usd,
            });
        }
        Ok(Some(micro_usd_to_usd(ceiling_micro_usd - spent_micro_usd)))
    }

    /// [`Self::admit`] off the async runtime's threads: the first read of a
    /// day reads every row of the live log.
    ///
    /// # Errors
    ///
    /// As [`Self::admit`].
    pub async fn admit_async(
        self: &Arc<Self>,
        unlogged: Unlogged,
    ) -> Result<Option<f64>, SpendStop> {
        if self.is_off() {
            return Ok(None);
        }
        let ceiling = Arc::clone(self);
        match tokio::task::spawn_blocking(move || ceiling.admit(unlogged)).await {
            Ok(admitted) => admitted,
            Err(error) => Err(SpendStop::DayUnreadable {
                path: self.costs_path().map(Path::to_path_buf).unwrap_or_default(),
                error: format!("the read did not finish: {error}"),
                ceiling_micro_usd: match self.ceiling {
                    Ceiling::MicroUsd(ceiling) => ceiling,
                    Ceiling::Off | Ceiling::Malformed(_) => 0,
                },
            }),
        }
    }
}

/// `[budget] max_session_usd` over one session's spend, kept in memory
/// across its prompts or turns.
#[derive(Debug)]
pub struct SessionCeiling {
    ceiling: Ceiling,
    spent: parking_lot::Mutex<Unlogged>,
}

impl SessionCeiling {
    /// A session that has spent nothing, capped at `max_session_usd`.
    #[must_use]
    pub fn new(max_session_usd: f32) -> Self {
        Self::resumed(max_session_usd, 0.0, 0)
    }

    /// A session capped at `max_session_usd` that spent `spent_usd` before,
    /// and made `unpriced_calls` calls whose cost was never priced: one a
    /// client resumes.
    #[must_use]
    pub fn resumed(max_session_usd: f32, spent_usd: f64, unpriced_calls: usize) -> Self {
        Self {
            ceiling: Ceiling::from_usd(max_session_usd),
            spent: parking_lot::Mutex::new(Unlogged {
                micro_usd: usd_to_micro_usd(spent_usd),
                unpriced_calls,
            }),
        }
    }

    /// The cap.
    #[must_use]
    pub const fn ceiling(&self) -> Ceiling {
        self.ceiling
    }

    /// Whether the session's spend admits one more model call: what is left
    /// of the cap, in USD, or `None` without one.
    ///
    /// # Errors
    ///
    /// [`SpendStop`] when the session spent its cap, its spend is unknown,
    /// or the cap is malformed.
    pub fn admit(&self) -> Result<Option<f64>, SpendStop> {
        let ceiling_micro_usd = match self.ceiling {
            Ceiling::Off => return Ok(None),
            Ceiling::Malformed(value) => {
                return Err(SpendStop::Malformed {
                    key: SESSION_KEY,
                    value,
                });
            }
            Ceiling::MicroUsd(ceiling) => ceiling,
        };
        let spent = *self.spent.lock();
        if spent.unpriced_calls > 0 {
            return Err(SpendStop::SessionUnpriced {
                calls: spent.unpriced_calls,
                ceiling_micro_usd,
            });
        }
        if spent.micro_usd >= ceiling_micro_usd {
            return Err(SpendStop::SessionSpent {
                spent_micro_usd: spent.micro_usd,
                ceiling_micro_usd,
            });
        }
        Ok(Some(micro_usd_to_usd(ceiling_micro_usd - spent.micro_usd)))
    }

    /// A model call of the session that cost `cost_usd` finished; unless
    /// `priced`, what it cost is unknown.
    pub fn record(&self, cost_usd: f64, priced: bool) {
        let mut spent = self.spent.lock();
        *spent = spent.plus(Unlogged::call(cost_usd, priced));
    }

    /// What the session spent so far.
    #[must_use]
    pub fn spent(&self) -> Unlogged {
        *self.spent.lock()
    }
}

/// What the turn, the session and the day have left, in USD; `None` where
/// no ceiling applies.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SpendLeft {
    /// `budget.max_turn_usd`: a turn starts with all of it.
    pub turn_usd: Option<f64>,
    /// What is left of `budget.max_session_usd`.
    pub session_usd: Option<f64>,
    /// What is left of `budget.max_daily_usd` today.
    pub day_usd: Option<f64>,
}

impl SpendLeft {
    /// The least of the three: what one more call may spend at most, for an
    /// agent that keeps a limit of its own. `None` when no ceiling applies.
    #[must_use]
    pub fn tightest_usd(&self) -> Option<f64> {
        [self.turn_usd, self.session_usd, self.day_usd]
            .into_iter()
            .flatten()
            .reduce(f64::min)
    }
}

/// One unit of work's model calls held to the day's ceiling and, for a
/// session's unit, the session's cap (see the module docs).
#[derive(Debug)]
pub struct SpendGuard {
    day: Arc<DailyCeiling>,
    session: Option<Arc<SessionCeiling>>,
    turn: Ceiling,
    /// What the unit's calls spent: the day's unlogged spend.
    unit: parking_lot::Mutex<Unlogged>,
    /// Why it refused a call, once it did.
    refusal: parking_lot::Mutex<Option<SpendStop>>,
}

impl SpendGuard {
    /// A unit of work held to `day`.
    #[must_use]
    pub fn new(day: Arc<DailyCeiling>) -> Self {
        Self {
            day,
            session: None,
            turn: Ceiling::Off,
            unit: parking_lot::Mutex::default(),
            refusal: parking_lot::Mutex::default(),
        }
    }

    /// A unit of `session`'s work, held to its cap too.
    #[must_use]
    pub fn with_session(mut self, session: Arc<SessionCeiling>) -> Self {
        self.session = Some(session);
        self
    }

    /// Say `max_turn_usd` among what is left ([`SpendLeft::turn_usd`]). It
    /// refuses nothing here: a turn's own cap is its agent's to keep.
    #[must_use]
    pub fn with_turn_cap(mut self, max_turn_usd: f32) -> Self {
        self.turn = Ceiling::from_usd(max_turn_usd);
        self
    }

    /// Whether no ceiling holds it: then it refuses nothing and reads
    /// nothing.
    #[must_use]
    pub fn is_off(&self) -> bool {
        self.day.is_off()
            && self
                .session
                .as_ref()
                .is_none_or(|session| session.ceiling().is_off())
    }

    /// Whether one more model call may start: the session's cap first, then
    /// the day's ceiling, read again with the unit's calls added. A refusal
    /// is kept ([`Self::refusal`]).
    ///
    /// # Errors
    ///
    /// [`SpendStop`] when the session or the day admits no further call.
    pub fn admit(&self) -> Result<SpendLeft, SpendStop> {
        let admitted = self.check();
        if let Err(stop) = &admitted {
            *self.refusal.lock() = Some(stop.clone());
        }
        admitted
    }

    /// [`Self::admit`] off the async runtime's threads, as
    /// [`DailyCeiling::admit_async`] reads the log.
    ///
    /// # Errors
    ///
    /// As [`Self::admit`].
    pub async fn admit_async(self: &Arc<Self>) -> Result<SpendLeft, SpendStop> {
        if self.is_off() {
            return self.admit();
        }
        let guard = Arc::clone(self);
        tokio::task::spawn_blocking(move || guard.admit())
            .await
            .unwrap_or_else(|error| {
                let stop = SpendStop::DayUnreadable {
                    path: self
                        .day
                        .costs_path()
                        .map(Path::to_path_buf)
                        .unwrap_or_default(),
                    error: format!("the read did not finish: {error}"),
                    ceiling_micro_usd: 0,
                };
                *self.refusal.lock() = Some(stop.clone());
                Err(stop)
            })
    }

    fn check(&self) -> Result<SpendLeft, SpendStop> {
        let session_usd = match &self.session {
            Some(session) => session.admit()?,
            None => None,
        };
        let unit = *self.unit.lock();
        let day_usd = self.day.admit(unit)?;
        Ok(SpendLeft {
            turn_usd: self.turn.usd(),
            session_usd,
            day_usd,
        })
    }

    /// A model call of the unit that cost `cost_usd` finished; unless
    /// `priced`, what it cost is unknown.
    pub fn record_call(&self, cost_usd: f64, priced: bool) {
        {
            let mut unit = self.unit.lock();
            *unit = unit.plus(Unlogged::call(cost_usd, priced));
        }
        if let Some(session) = &self.session {
            session.record(cost_usd, priced);
        }
    }

    /// Why it refused a model call, once it did.
    #[must_use]
    pub fn refusal(&self) -> Option<SpendStop> {
        self.refusal.lock().clone()
    }

    /// What the unit's calls spent so far.
    #[must_use]
    pub fn unit_spent(&self) -> Unlogged {
        *self.unit.lock()
    }
}

/// roko's tool loop asks before each model call and tells each call's usage
/// after it. A call whose usage has no known cost is unknown spend: a free
/// model's call under a ceiling is refused after its first call, as an
/// unpriced one is.
impl TurnBudget for SpendGuard {
    fn refuse_turn(&self) -> Option<String> {
        self.admit().err().map(|stop| stop.to_string())
    }

    fn record_turn(&self, usage: &Usage) {
        self.record_call(f64::from(usage.cost_usd), usage.has_known_cost());
    }
}

/// Where `budget.max_plan_usd` used to cap more than a plan run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanCapScope {
    /// An ACP session, and roko serve's subscription dispatch.
    Session,
    /// `roko run "<prompt>"`'s day.
    Day,
}

/// The note for a config that sets `budget.max_plan_usd` and relied on it to
/// cap `scope` too, which it does not: `None` when the config does not, or
/// when it sets the key that caps `scope`.
#[must_use]
pub fn plan_cap_scope_note(budget: &BudgetConfig, scope: PlanCapScope) -> Option<String> {
    if !(budget.max_plan_usd.is_finite() && budget.max_plan_usd > 0.0) {
        return None;
    }
    let scope_key_unset = match scope {
        PlanCapScope::Session => budget.max_session_usd == 0.0,
        PlanCapScope::Day => budget.max_daily_usd == 0.0,
    };
    scope_key_unset.then(|| {
        format!(
            "budget.max_plan_usd = ${:.2} caps each plan run only: set {SESSION_KEY} to cap an \
             ACP or chat session, and {DAILY_KEY} to cap a day's spend",
            budget.max_plan_usd
        )
    })
}

/// [`plan_cap_scope_note`], logged as a warning at most once per process.
pub fn warn_plan_cap_scope_once(budget: &BudgetConfig, scope: PlanCapScope) {
    static WARNED: Once = Once::new();
    if let Some(note) = plan_cap_scope_note(budget, scope) {
        WARNED.call_once(|| tracing::warn!("{note}"));
    }
}

fn utc_today() -> chrono::NaiveDate {
    chrono::Utc::now().date_naive()
}

fn usd_to_micro_usd(value: f64) -> u64 {
    if !value.is_finite() || value <= 0.0 {
        return 0;
    }
    (value * MICRO_USD_PER_USD).round() as u64
}

fn micro_usd_to_usd(value: u64) -> f64 {
    value as f64 / MICRO_USD_PER_USD
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::costs_db::CostRecord;
    use crate::costs_log::CostsLog;
    use crate::telemetry::CostSource;

    fn day() -> chrono::NaiveDate {
        chrono::NaiveDate::from_ymd_opt(2026, 6, 15).expect("a date")
    }

    fn row(cost_usd: f64, priced: bool) -> CostRecord {
        CostRecord {
            timestamp: day()
                .and_hms_opt(12, 0, 0)
                .expect("noon")
                .and_utc()
                .to_rfc3339(),
            model: "claude-sonnet-4-6".to_string(),
            provider: "claude_cli".to_string(),
            role: "chat".to_string(),
            plan_id: String::new(),
            task_id: String::new(),
            complexity_band: "standard".to_string(),
            input_tokens: 100,
            output_tokens: 20,
            cached_tokens: 0,
            cost_usd,
            duration_ms: 10,
            success: true,
            session_id: String::new(),
            cost_source: CostSource::Unknown,
            priced: Some(priced),
            api_equiv_usd: None,
            price_snapshot_id: None,
            priced_as: None,
        }
    }

    fn ceiling_over(path: &Path, max_daily_usd: f32) -> Arc<DailyCeiling> {
        Arc::new(DailyCeiling::at(path, max_daily_usd).with_today(day))
    }

    /// The day's ceiling counts what the log holds today, read again each
    /// time, plus the caller's unlogged spend; it refuses once they reach
    /// it.
    #[tokio::test]
    async fn the_day_counts_the_log_read_again_and_the_unlogged_spend() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("costs.jsonl");
        let log = CostsLog::at(&path);
        log.append(&row(0.40, true)).await.expect("append");
        let ceiling = ceiling_over(&path, 1.0);

        let left = ceiling.admit(Unlogged::default()).expect("$0.40 of $1");
        assert!((left.expect("a ceiling") - 0.60).abs() < 1e-9, "{left:?}");
        assert!(ceiling.admit(Unlogged::call(0.59, true)).is_ok());
        let stop = ceiling
            .admit(Unlogged::call(0.60, true))
            .expect_err("$1.00 of $1");
        assert!(stop.is_spent(), "{stop}");

        // Another process's row counts at the next admission.
        log.append(&row(0.60, true)).await.expect("append");
        let stop = ceiling.admit(Unlogged::default()).expect_err("spent");
        assert_eq!(
            stop.to_string(),
            "daily budget exhausted: $1.0000 spent today (UTC) of budget.max_daily_usd = $1.0000"
        );
    }

    /// The costs log the child process of
    /// [`two_processes_rows_count_once_toward_the_day`] appends to.
    const SECOND_WRITER_LOG: &str = "SPEND_CEILINGS_SECOND_WRITER_LOG";

    /// Rows each process of
    /// [`two_processes_rows_count_once_toward_the_day`] appends, at $0.001
    /// each: one process's rows alone stay under its $0.50 ceiling.
    const ROWS_PER_WRITER: u64 = 300;
    const _: () = assert!(ROWS_PER_WRITER * 1_000 < 500_000);

    /// TQ-10: two processes append to one costs log, each through its own
    /// [`CostsLog`], while this one's [`DailyCeiling`] admits a call after
    /// each of its rows. Every row of both counts toward the day exactly
    /// once, whenever the ceiling read the log, a line still being written
    /// included, so the other process's spend refuses this one's next call
    /// once it lands: this process alone spends $0.30 of $0.50, and the
    /// day ends at $0.60.
    #[test]
    fn two_processes_rows_count_once_toward_the_day() {
        let line = || serde_json::to_string(&row(0.001, true)).expect("a row");
        if let Some(path) = std::env::var_os(SECOND_WRITER_LOG) {
            // The second process.
            let log = CostsLog::at(PathBuf::from(path));
            for _ in 0..ROWS_PER_WRITER {
                log.append_line_sync(&line()).expect("append");
            }
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("costs.jsonl");
        let ceiling = ceiling_over(&path, 0.50);
        let second = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "--exact",
                "spend_ceilings::tests::two_processes_rows_count_once_toward_the_day",
                "--test-threads=1",
            ])
            .env(SECOND_WRITER_LOG, &path)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("start the second process");

        // What each admission saw spent, in millionths of one USD: the
        // remainder of the ceiling, or the spend that refused it.
        let spent = |admitted: Result<Option<f64>, SpendStop>| match admitted {
            Ok(left) => 500_000 - usd_to_micro_usd(left.expect("a ceiling")),
            Err(SpendStop::DaySpent {
                spent_micro_usd, ..
            }) => spent_micro_usd,
            Err(stop) => panic!("{stop}"),
        };
        let log = CostsLog::at(&path);
        let mut seen = Vec::new();
        for _ in 0..ROWS_PER_WRITER {
            log.append_line_sync(&line()).expect("append");
            seen.push(spent(ceiling.admit(Unlogged::default())));
        }
        let output = second.wait_with_output().expect("the second process ends");
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "the second process did not write its rows: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );

        assert!(
            seen.windows(2).all(|pair| pair[0] <= pair[1]),
            "a later read saw less spent: {seen:?}"
        );
        for (read, spent) in (1..).zip(&seen) {
            assert!(
                *spent >= read * 1_000,
                "read {read} missed this process's own rows: {seen:?}"
            );
        }
        let mine = ROWS_PER_WRITER * 1_000;
        let stop = ceiling
            .admit(Unlogged::default())
            .expect_err("both processes' rows spent the day");
        assert!(
            matches!(stop, SpendStop::DaySpent { spent_micro_usd, .. } if spent_micro_usd == 2 * mine),
            "{stop}"
        );
        let lines = std::fs::read_to_string(&path).expect("the log");
        assert_eq!(lines.lines().count() as u64, 2 * ROWS_PER_WRITER);
        assert!(
            lines
                .lines()
                .all(|line| serde_json::from_str::<CostRecord>(line).is_ok()),
            "every line is one whole row"
        );
    }

    /// Unknown spend refuses under a ceiling: an unpriced row of the day,
    /// an unpriced unlogged call, a log that cannot be read. A ceiling of
    /// `0` reads nothing and refuses nothing; a malformed one refuses all.
    #[tokio::test]
    async fn unknown_spend_and_a_malformed_ceiling_refuse_and_zero_is_off() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("costs.jsonl");
        let ceiling = ceiling_over(&path, 5.0);
        assert!(ceiling.admit(Unlogged::default()).is_ok(), "no log: $0");
        assert!(matches!(
            ceiling.admit(Unlogged::call(0.0, false)),
            Err(SpendStop::DayUnpriced { calls: 1, .. })
        ));
        CostsLog::at(&path)
            .append(&row(0.0, false))
            .await
            .expect("append");
        assert!(matches!(
            ceiling.admit(Unlogged::default()),
            Err(SpendStop::DayUnpriced { calls: 1, .. })
        ));

        let unreadable = dir.path().join("unreadable.jsonl");
        std::fs::create_dir(&unreadable).expect("a directory in the log's place");
        let stop = ceiling_over(&unreadable, 5.0)
            .admit(Unlogged::default())
            .expect_err("the log cannot be read");
        assert!(matches!(stop, SpendStop::DayUnreadable { .. }), "{stop}");
        assert!(stop.to_string().contains("cannot be read"), "{stop}");
        assert!(
            ceiling_over(&unreadable, 0.0)
                .admit(Unlogged::default())
                .expect("off")
                .is_none()
        );
        assert!(matches!(
            ceiling_over(&path, -1.0).admit(Unlogged::default()),
            Err(SpendStop::Malformed { key: DAILY_KEY, .. })
        ));
    }

    /// A guard holds its unit to the session's cap and the day's ceiling: its
    /// calls count toward both, the session's survive the unit, and an
    /// unpriced call leaves the session's spend unknown.
    #[tokio::test]
    async fn a_guard_holds_its_unit_to_the_session_and_the_day() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("costs.jsonl");
        let day = ceiling_over(&path, 1.0);
        let session = Arc::new(SessionCeiling::new(0.50));

        let first = SpendGuard::new(Arc::clone(&day))
            .with_session(Arc::clone(&session))
            .with_turn_cap(0.25);
        let left = first.admit().expect("nothing spent");
        assert_eq!(left.turn_usd, Some(0.25));
        assert_eq!(left.session_usd, Some(0.50));
        assert_eq!(left.day_usd, Some(1.0));
        assert_eq!(left.tightest_usd(), Some(0.25));
        first.record_call(0.30, true);
        let left = first.admit().expect("$0.30 of $0.50");
        assert!((left.session_usd.expect("a cap") - 0.20).abs() < 1e-9);
        assert!((left.day_usd.expect("a ceiling") - 0.70).abs() < 1e-9);
        // The unit's row reaches the log; the next unit starts afresh.
        CostsLog::at(&path)
            .append(&row(0.30, true))
            .await
            .expect("append");

        let second = SpendGuard::new(Arc::clone(&day)).with_session(Arc::clone(&session));
        let left = second.admit().expect("the day has $0.70 left");
        assert!((left.day_usd.expect("a ceiling") - 0.70).abs() < 1e-9);
        second.record_call(0.20, true);
        let refusal = second.refuse_turn().expect("$0.50 of $0.50");
        assert!(refusal.contains(SESSION_KEY), "{refusal}");
        assert!(second.refusal().is_some_and(|stop| stop.is_spent()));

        let unknown = SpendGuard::new(day).with_session(Arc::new(SessionCeiling::new(5.0)));
        unknown.record_turn(&Usage {
            input_tokens: 10,
            output_tokens: 5,
            ..Usage::default()
        });
        assert!(matches!(
            unknown.admit(),
            Err(SpendStop::SessionUnpriced { calls: 1, .. })
        ));
    }

    /// A guard with no ceiling refuses nothing and reads nothing.
    #[test]
    fn a_guard_without_a_ceiling_is_off() {
        let guard = SpendGuard::new(Arc::new(DailyCeiling::off()))
            .with_session(Arc::new(SessionCeiling::new(0.0)));
        assert!(guard.is_off());
        guard.record_call(100.0, false);
        assert_eq!(guard.admit().expect("off"), SpendLeft::default());
    }

    /// gap-027d52: a config that caps plans and relied on that cap for a session
    /// or a day is told, in one sentence, which keys cap those; setting
    /// them, or no plan cap, says nothing.
    #[test]
    fn a_plan_cap_relied_on_for_a_session_or_a_day_is_named_once() {
        let budget = BudgetConfig {
            max_plan_usd: 2.0,
            ..BudgetConfig::default()
        };
        let note = plan_cap_scope_note(&budget, PlanCapScope::Session).expect("a note");
        assert_eq!(
            note,
            "budget.max_plan_usd = $2.00 caps each plan run only: set budget.max_session_usd to \
             cap an ACP or chat session, and budget.max_daily_usd to cap a day's spend"
        );
        assert_eq!(
            plan_cap_scope_note(&budget, PlanCapScope::Day).as_deref(),
            Some(note.as_str())
        );
        let capped = BudgetConfig {
            max_session_usd: 1.0,
            max_daily_usd: 5.0,
            ..budget.clone()
        };
        assert_eq!(plan_cap_scope_note(&capped, PlanCapScope::Session), None);
        assert_eq!(plan_cap_scope_note(&capped, PlanCapScope::Day), None);
        assert_eq!(
            plan_cap_scope_note(&BudgetConfig::default(), PlanCapScope::Session),
            None
        );
    }
}
