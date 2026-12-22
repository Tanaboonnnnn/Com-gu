#![forbid(unsafe_code)]
//! Pure Gemini receipt rules. No storage, authorization verifier, timers, or runner.
//! A trusted adapter supplies scope/fingerprint inputs, obtains a unique owner epoch,
//! applies each plan atomically, and executes any advisory effect at most once *after*
//! the exact plan is confirmed durable. A lost effect is never replayed by recovery.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub mod historical;
mod log_page;

pub use log_page::{LogBinding, LogCursorInput, LogPagePlan, LogPageSlice, LogWindowObservation};

pub const RETENTION_MS: u64 = 7 * 86_400_000;
pub const MAX_RECEIPTS: usize = 1024;
pub const MAX_ACTIVE: usize = 8;
const MAX_JS_SAFE_INT: i64 = (1_i64 << 53) - 1;

macro_rules! opaque_key {
    ($ty:ident) => {
        #[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd)]
        pub struct $ty([u8; 32]);
        impl $ty {
            /// Trusted bridge input; this constructs no authorization or cryptographic proof.
            pub const fn from_bridge(bytes: [u8; 32]) -> Self {
                Self(bytes)
            }
            pub const fn storage_bytes(self) -> [u8; 32] {
                self.0
            }
        }
        impl fmt::Debug for $ty {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(concat!(stringify!($ty), "([opaque])"))
            }
        }
    };
}
opaque_key!(ScopeKey);
opaque_key!(RequestKey);
opaque_key!(Fingerprint);

#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct JobId([u8; 16]);
impl JobId {
    pub const fn from_bytes(value: [u8; 16]) -> Self {
        Self(value)
    }
    pub const fn bytes(self) -> [u8; 16] {
        self.0
    }
}
impl fmt::Display for JobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, byte) in self.0.iter().enumerate() {
            if matches!(i, 4 | 6 | 8 | 10) {
                f.write_str("-")?;
            }
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct Millis(u64);
impl Millis {
    // Wire timestamps stay in the JS-safe range. Commit inputs reserve room
    // for retention arithmetic separately. Do not assume clock monotonicity.
    pub const fn new(value: u64) -> Option<Self> {
        if value <= MAX_JS_SAFE_INT as u64 {
            Some(Self(value))
        } else {
            None
        }
    }
    pub const fn get(self) -> u64 {
        self.0
    }
}
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct ExitCode(i64);
impl ExitCode {
    pub const fn new(value: i64) -> Option<Self> {
        if value >= -MAX_JS_SAFE_INT && value <= MAX_JS_SAFE_INT {
            Some(Self(value))
        } else {
            None
        }
    }
    pub const fn get(self) -> i64 {
        self.0
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct OwnerEpoch(u64);
impl OwnerEpoch {
    /// Must be unique across real owners; the pure model does not issue a lease.
    pub const fn new(value: u64) -> Option<Self> {
        if value != 0 { Some(Self(value)) } else { None }
    }
}
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct ReceiptKey {
    pub scope: ScopeKey,
    pub request: RequestKey,
}
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Operation {
    Start,
    Status,
    Logs,
    Cancel,
    Run,
}
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct Access {
    scope: ScopeKey,
    op: Operation,
    allowed: bool,
}
impl Access {
    /// Verdict from current trusted caller for this particular operation.
    /// A public MCP client must never construct this value.
    pub const fn new(scope: ScopeKey, op: Operation, allowed: bool) -> Self {
        Self { scope, op, allowed }
    }
    fn check(self, op: Operation) -> Result<ScopeKey, Error> {
        if self.allowed && self.op == op {
            Ok(self.scope)
        } else {
            Err(Error::Denied)
        }
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum WireState {
    Queued,
    AwaitingApproval,
    Running,
    Cancelling,
    Succeeded,
    Failed,
    Cancelled,
    Blocked,
    Interrupted,
}
impl WireState {
    pub const ALL: [Self; 9] = [
        Self::Queued,
        Self::AwaitingApproval,
        Self::Running,
        Self::Cancelling,
        Self::Succeeded,
        Self::Failed,
        Self::Cancelled,
        Self::Blocked,
        Self::Interrupted,
    ];
    pub const fn wire(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::AwaitingApproval => "awaiting_approval",
            Self::Running => "running",
            Self::Cancelling => "cancelling",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Blocked => "blocked",
            Self::Interrupted => "interrupted",
        }
    }
    pub const fn is_active(self) -> bool {
        matches!(
            self,
            Self::Queued | Self::AwaitingApproval | Self::Running | Self::Cancelling
        )
    }
    const fn accepts(self, code: Option<ExitCode>) -> bool {
        match (self, code) {
            (Self::Succeeded, Some(ExitCode(0))) | (Self::Cancelled, _) => true,
            (Self::Failed, Some(ExitCode(n))) => n != 0,
            (Self::Succeeded | Self::Failed, _) => false,
            (_, None) => true,
            _ => false,
        }
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct ReceiptView {
    pub job_id: JobId,
    pub state: WireState,
    pub exit_code: Option<ExitCode>,
    pub created_at: Millis,
    pub updated_at: Millis,
    pub retained_until: Option<Millis>,
}
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct StoredReceipt {
    key: ReceiptKey,
    id: JobId,
    fingerprint: Fingerprint,
    state: WireState,
    code: Option<ExitCode>,
    created: Millis,
    updated: Millis,
}
impl StoredReceipt {
    pub fn for_recovery(
        key: ReceiptKey,
        id: JobId,
        fingerprint: Fingerprint,
        state: WireState,
        code: Option<ExitCode>,
        created: Millis,
        updated: Millis,
    ) -> Result<Self, Error> {
        if created.0 > MAX_JS_SAFE_INT as u64 - RETENTION_MS
            || updated.0 > MAX_JS_SAFE_INT as u64 - RETENTION_MS
            || !state.accepts(code)
        {
            return Err(Error::InvalidRegistry);
        }
        Ok(Self {
            key,
            id,
            fingerprint,
            state,
            code,
            created,
            updated,
        })
    }
    pub const fn key(self) -> ReceiptKey {
        self.key
    }
    pub const fn id(self) -> JobId {
        self.id
    }
    pub const fn fingerprint(self) -> Fingerprint {
        self.fingerprint
    }
    pub const fn state(self) -> WireState {
        self.state
    }
    pub const fn view(self) -> ReceiptView {
        ReceiptView {
            job_id: self.id,
            state: self.state,
            exit_code: self.code,
            created_at: self.created,
            updated_at: self.updated,
            retained_until: if self.state.is_active() {
                None
            } else {
                Some(Millis(self.updated.0 + RETENTION_MS))
            },
        }
    }
    fn expired(self, now: Millis) -> bool {
        !self.state.is_active() && now.0 > self.updated.0 + RETENTION_MS
    }
    fn with(self, state: WireState, code: Option<ExitCode>, now: Millis) -> Self {
        Self {
            state,
            code,
            updated: now,
            ..self
        }
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Error {
    Denied,
    NotFound,
    BadLogCursor,
    IdempotencyConflict,
    Busy,
    /// An internal write is in flight, not the wire-level capacity error.
    WritePending,
    Unavailable,
    KnownRetryMissing,
    InvalidTransition,
    InvalidRegistry,
    StalePlan,
}
impl Error {
    pub const fn legacy_label(self) -> Option<&'static str> {
        match self {
            Self::Denied => Some("JOB_DENIED"),
            Self::NotFound => Some("JOB_NOT_FOUND"),
            Self::BadLogCursor => Some("JOB_BAD_CURSOR"),
            Self::IdempotencyConflict => Some("JOB_IDEMPOTENCY_CONFLICT"),
            Self::Busy => Some("JOB_BUSY"),
            Self::Unavailable => Some("JOB_UNAVAILABLE"),
            _ => None,
        }
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ApprovalPolicy {
    Required,
    NotConfigured,
}
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum SubmitKind {
    /// V4 request semantics. A submit can create a new row beyond terminal retention.
    LegacyExplicit,
    /// A bridge that already knows this is a retry must not create a replacement.
    KnownRetry,
}
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct StartRequest {
    pub key: ReceiptKey,
    pub fingerprint: Fingerprint,
    pub suggested_id: JobId,
    pub approval: ApprovalPolicy,
    pub kind: SubmitKind,
}
/// In-memory identity for one committed live slot, not a native lease or grant.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct WorkToken {
    owner: OwnerEpoch,
    key: ReceiptKey,
    id: JobId,
    incarnation: Incarnation,
}
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Event {
    InitialGrant(bool),
    Approval {
        affirmed: bool,
        current_grant: bool,
    },
    /// Deadline or runtime permission revocation observed by a trusted owner.
    StopRequested,
    /// The trusted native owner proved this exact runner generation is quiescent
    /// and may report its exit metadata. Merely dropping a callback is not proof.
    Settled {
        exit: Option<ExitCode>,
        native_cancelled: bool,
    },
    /// Execution may still own work. Quarantine its slot and abort if not latched.
    UncertainOutcome,
    /// Independent proof that the exact owned work is gone, without a result verdict.
    QuiescedWithoutVerdict,
}
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum AbortTarget {
    Local(WorkToken),
    Runner(WorkToken),
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Effect {
    None,
    CheckRunGrant(WorkToken),
    PromptLocalApproval(WorkToken),
    RunnerReady(WorkToken),
    AbortLocal(WorkToken),
    AbortRunner(WorkToken),
    /// Emergency owner-wide signal; the runner adapter must coalesce already
    /// latched requests because the write result is not known.
    AbortOwner(OwnerEpoch),
    OwnerStopping {
        owner: OwnerEpoch,
        newly_latched: Vec<AbortTarget>,
    },
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Applied {
    pub effect: Effect,
    pub view: Option<ReceiptView>,
}
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Change {
    Upsert {
        before: Option<StoredReceipt>,
        after: StoredReceipt,
    },
    Remove {
        before: StoredReceipt,
    },
}
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct PlanId(OwnerEpoch, u64);
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Plan {
    id: PlanId,
    changes: Vec<Change>,
}
impl Plan {
    pub const fn id(&self) -> PlanId {
        self.id
    }
    pub fn changes(&self) -> &[Change] {
        &self.changes
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Decision {
    Write(Plan),
    /// An authenticated exact retransmit may join this pending insert. No ID
    /// is published until storage acknowledges it and access is rechecked.
    JoinPending(PlanId),
    Existing(ReceiptView),
    Ignored,
}

/// Proof that this owner adopted one exact storage plan. Only the registry
/// can issue it, after the storage owner attests to an atomic durable commit.
/// This proof correlates replies; it does not run or authorize any effect.
pub struct ConfirmedPlan(PlanId);

struct BoundReceiptReply {
    owner: OwnerEpoch,
    key: ReceiptKey,
    fingerprint: Fingerprint,
    generation: ReceiptGeneration,
    view: ReceiptView,
    plan: Option<PlanId>,
}

/// An in-memory continuation for one authorized Start request. The snapshot
/// must not be returned to the caller until `finish_start_reply` succeeds.
pub struct StartReply(BoundReceiptReply);

pub enum StartSubmission {
    Existing(StartReply),
    Write { plan: Plan, reply: StartReply },
    JoinPending { plan: PlanId, reply: StartReply },
}

/// An in-memory continuation for one authorized Cancel request. It carries a
/// receipt snapshot, not permission to signal a runner or proof of its exit.
pub struct CancelReply(BoundReceiptReply);

pub enum CancelSubmission {
    Existing(CancelReply),
    Write { plan: Plan, reply: CancelReply },
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Commit {
    Confirmed,
    Rejected,
    Unknown,
}

#[must_use]
#[derive(Debug, Eq, PartialEq)]
pub struct RunnerPermit(WorkToken);
impl RunnerPermit {
    /// The trusted runner consumes this once, revalidates authorization at its
    /// own action boundary, and reports actual settlement tagged with this token.
    pub fn into_token(self) -> WorkToken {
        self.0
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum DispatchClaim {
    Proceed(RunnerPermit),
    DeniedWrite(Plan),
    Ignored,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum PriorOwnerWork {
    /// Trusted evidence that no earlier native work remains; a lease or lock alone
    /// is not sufficient. For clean initialization, trust verified absence.
    VerifiedQuiescent,
    Unproven,
}

pub struct Recovery {
    owner: OwnerEpoch,
    rows: BTreeMap<ReceiptKey, StoredReceipt>,
    changes: Vec<Change>,
    max_active: usize,
}
impl Recovery {
    pub fn prepare(
        owner: OwnerEpoch,
        stored: Vec<StoredReceipt>,
        max_active: usize,
        now: Millis,
        prior_work: PriorOwnerWork,
    ) -> Result<Self, Error> {
        if prior_work != PriorOwnerWork::VerifiedQuiescent {
            return Err(Error::Unavailable);
        }
        if !(1..=MAX_ACTIVE).contains(&max_active)
            || stored.len() > MAX_RECEIPTS
            || now.0 > MAX_JS_SAFE_INT as u64 - RETENTION_MS
        {
            return Err(Error::InvalidRegistry);
        }
        let mut rows = BTreeMap::new();
        let mut ids = BTreeSet::new();
        let mut changes = Vec::new();
        for old in stored {
            if !ids.insert(old.id) || rows.contains_key(&old.key) {
                return Err(Error::InvalidRegistry);
            }
            let row = if old.state.is_active() {
                let row = old.with(WireState::Interrupted, None, now);
                changes.push(Change::Upsert {
                    before: Some(old),
                    after: row,
                });
                row
            } else {
                old
            };
            rows.insert(row.key, row);
        }
        Ok(Self {
            owner,
            rows,
            changes,
            max_active,
        })
    }
    /// Rows must be read under a trusted single-owner, serial storage transaction.
    pub fn changes(&self) -> &[Change] {
        &self.changes
    }
    pub fn confirm(self, ack: Commit) -> Result<Registry, Error> {
        if ack != Commit::Confirmed {
            return Err(Error::Unavailable);
        }
        let generations = self
            .rows
            .values()
            .map(|row| (row.id, ReceiptGeneration(0)))
            .collect();
        Ok(Registry {
            owner: self.owner,
            rows: self.rows,
            generations,
            lives: BTreeMap::new(),
            max_active: self.max_active,
            state: OwnerState::Open,
            sequence: 0,
            pending: None,
        })
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Live {
    Before(ApprovalPolicy),
    Awaiting,
    ReadyForClaim,
    Dispatched,
    // Public Interrupted; live occupancy and local abort latch remain.
    QuarantinedRunner,
}
impl Live {
    fn might_own_native_work(self) -> bool {
        matches!(self, Self::Dispatched | Self::QuarantinedRunner)
    }
}
/// The insertion plan's checked sequence within this owner epoch. Unlike
/// retained public IDs, an incarnation is not reused after pruning.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
struct Incarnation(u64);

/// A confirmed insertion's sequence, retained even after the live slot ends.
/// Recovered rows use zero under a new owner epoch; new plans always use a
/// positive, checked sequence. No public ID or clock value is a generation.
#[derive(Copy, Clone, Eq, PartialEq)]
struct ReceiptGeneration(u64);

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
struct LiveSlot {
    phase: Live,
    incarnation: Incarnation,
}

impl LiveSlot {
    const fn with_phase(self, phase: Live) -> Self {
        Self { phase, ..self }
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum OwnerState {
    Open,
    Stopping,
    Sealed,
    Quarantined,
}
struct Prepare {
    plan: Plan,
    live_updates: Vec<(ReceiptKey, Option<LiveSlot>)>,
    effect: Effect,
    view: Option<ReceiptView>,
    begin_stop: bool,
}
pub struct Registry {
    owner: OwnerEpoch,
    rows: BTreeMap<ReceiptKey, StoredReceipt>,
    generations: BTreeMap<JobId, ReceiptGeneration>,
    lives: BTreeMap<ReceiptKey, LiveSlot>,
    max_active: usize,
    state: OwnerState,
    sequence: u64,
    pending: Option<Prepare>,
}
impl Registry {
    // Read-only bounded storage export for fixture adapters; never expose this on the wire.
    pub fn records_for_test(&self) -> Vec<StoredReceipt> {
        self.rows.values().copied().collect()
    }

    fn idle(&self) -> Result<(), Error> {
        if matches!(self.state, OwnerState::Sealed | OwnerState::Quarantined) {
            Err(Error::Unavailable)
        } else if self.pending.is_some() {
            Err(Error::WritePending)
        } else {
            Ok(())
        }
    }
    fn open(&self) -> Result<(), Error> {
        self.idle()?;
        if self.state == OwnerState::Open {
            Ok(())
        } else {
            Err(Error::Unavailable)
        }
    }
    fn find(&self, scope: ScopeKey, id: JobId) -> Result<StoredReceipt, Error> {
        self.rows
            .values()
            .find(|r| r.id == id && r.key.scope == scope)
            .copied()
            .ok_or(Error::NotFound)
    }
    pub fn status(&self, access: Access, id: JobId) -> Result<ReceiptView, Error> {
        let scope = access.check(Operation::Status)?;
        self.open()?;
        Ok(self.find(scope, id)?.view())
    }

    /// Project an already authorized, committed status into the legacy JSON body.
    /// This does not acknowledge writes or assert that the job settled successfully.
    pub fn status_json(&self, access: Access, id: JobId) -> Result<String, Error> {
        Ok(Self::receipt_json(self.status(access, id)?))
    }

    fn receipt_json(view: ReceiptView) -> String {
        let exit_code = view
            .exit_code
            .map_or_else(|| "null".to_owned(), |code| code.get().to_string());
        let retained_until = view
            .retained_until
            .map_or_else(|| "null".to_owned(), |at| at.get().to_string());
        format!(
            concat!(
                r#"{{"job_id":"{}","state":"{}","exit_code":{},"#,
                r#""created_at":{},"updated_at":{},"retained_until":{}}}"#
            ),
            view.job_id,
            view.state.wire(),
            exit_code,
            view.created_at.get(),
            view.updated_at.get(),
            retained_until
        )
    }

    pub fn allow_log_lookup(&self, access: Access, id: JobId) -> Result<(), Error> {
        let scope = access.check(Operation::Logs)?;
        self.open()?;
        self.find(scope, id).map(|_| ())
    }
    fn now(now: Millis) -> Result<(), Error> {
        if now.0 <= MAX_JS_SAFE_INT as u64 - RETENTION_MS {
            Ok(())
        } else {
            Err(Error::InvalidRegistry)
        }
    }
    fn token(&self, row: StoredReceipt, incarnation: Incarnation) -> WorkToken {
        WorkToken {
            owner: self.owner,
            key: row.key,
            id: row.id,
            incarnation,
        }
    }

    fn matching_slot(&self, token: WorkToken) -> Option<(StoredReceipt, LiveSlot)> {
        let row = *self.rows.get(&token.key)?;
        let slot = *self.lives.get(&token.key)?;
        (self.token(row, slot.incarnation) == token).then_some((row, slot))
    }

    fn next_plan_id(&self) -> Result<PlanId, Error> {
        self.sequence
            .checked_add(1)
            .map(|sequence| PlanId(self.owner, sequence))
            .ok_or(Error::Unavailable)
    }

    fn stage(
        &mut self,
        changes: Vec<Change>,
        live_updates: Vec<(ReceiptKey, Option<LiveSlot>)>,
        effect: Effect,
        view: Option<ReceiptView>,
        begin_stop: bool,
    ) -> Result<Decision, Error> {
        self.idle()?;
        let id = self.next_plan_id()?;
        self.sequence = id.1;
        let plan = Plan { id, changes };
        self.pending = Some(Prepare {
            plan: plan.clone(),
            live_updates,
            effect,
            view,
            begin_stop,
        });
        Ok(Decision::Write(plan))
    }
    fn update(
        &mut self,
        old: StoredReceipt,
        next: StoredReceipt,
        live: Option<Live>,
        effect: Effect,
    ) -> Result<Decision, Error> {
        let live = match live {
            Some(phase) => Some(
                self.lives
                    .get(&old.key)
                    .ok_or(Error::InvalidRegistry)?
                    .with_phase(phase),
            ),
            None => None,
        };
        self.stage(
            vec![Change::Upsert {
                before: Some(old),
                after: next,
            }],
            vec![(old.key, live)],
            effect,
            Some(next.view()),
            false,
        )
    }
    pub fn confirm(&mut self, id: PlanId, ack: Commit) -> Result<Applied, Error> {
        self.confirm_with_proof(id, ack).map(|(applied, _)| applied)
    }

    /// The trusted storage owner may attest only after comparing predecessors
    /// and committing all changes. Even on unknown/rejected writes, the owner
    /// still receives the emergency effect; no reply proof is issued.
    pub fn confirm_with_proof(
        &mut self,
        id: PlanId,
        ack: Commit,
    ) -> Result<(Applied, Option<ConfirmedPlan>), Error> {
        if matches!(self.state, OwnerState::Sealed | OwnerState::Quarantined) {
            return Err(Error::Unavailable);
        }
        if self.pending.as_ref().is_none_or(|p| p.plan.id != id) {
            return Err(Error::StalePlan);
        }
        let prepared = self.pending.take().ok_or(Error::StalePlan)?;
        if ack != Commit::Confirmed {
            self.state = OwnerState::Quarantined;
            self.generations.clear();
            self.lives.clear();
            return Ok((
                Applied {
                    effect: Effect::AbortOwner(self.owner),
                    view: None,
                },
                None,
            ));
        }
        for change in prepared.plan.changes {
            match change {
                Change::Upsert { before, after } => {
                    if before.is_none() {
                        self.generations.insert(after.id, ReceiptGeneration(id.1));
                    }
                    self.rows.insert(after.key, after);
                }
                Change::Remove { before } => {
                    self.generations.remove(&before.id);
                    self.rows.remove(&before.key);
                }
            }
        }
        for (key, live) in prepared.live_updates {
            if let Some(stage) = live {
                self.lives.insert(key, stage);
            } else {
                self.lives.remove(&key);
            }
        }
        if prepared.begin_stop {
            self.state = OwnerState::Stopping;
        }
        Ok((
            Applied {
                effect: prepared.effect,
                view: prepared.view,
            },
            Some(ConfirmedPlan(id)),
        ))
    }

    fn reply_generation(&self, id: JobId) -> Result<ReceiptGeneration, Error> {
        self.generations
            .get(&id)
            .copied()
            .ok_or(Error::InvalidRegistry)
    }

    /// Prepare a Start result without exposing its wire body. Exact retry
    /// joiners get their own reply continuation, not another write or effect.
    pub fn start_for_reply(
        &mut self,
        access: Access,
        req: StartRequest,
        now: Millis,
    ) -> Result<StartSubmission, Error> {
        let decision = self.start(access, req, now)?;
        let owner = self.owner;
        let reply = |view, generation, plan| {
            StartReply(BoundReceiptReply {
                owner,
                key: req.key,
                fingerprint: req.fingerprint,
                generation,
                view,
                plan,
            })
        };
        let pending_reply = |id: PlanId| -> Result<StartReply, Error> {
            let prepared = self
                .pending
                .as_ref()
                .filter(|prepared| prepared.plan.id == id)
                .ok_or(Error::InvalidRegistry)?;
            let view = prepared.view.ok_or(Error::InvalidRegistry)?;
            let inserts = prepared.plan.changes.iter().any(|change| {
                matches!(change, Change::Upsert { before: None, after }
                    if after.key == req.key && after.id == view.job_id)
            });
            let generation = if inserts {
                ReceiptGeneration(id.1)
            } else {
                self.reply_generation(view.job_id)?
            };
            Ok(reply(view, generation, Some(id)))
        };
        match decision {
            Decision::Existing(view) => Ok(StartSubmission::Existing(reply(
                view,
                self.reply_generation(view.job_id)?,
                None,
            ))),
            Decision::Write(plan) => {
                let reply = pending_reply(plan.id())?;
                Ok(StartSubmission::Write { plan, reply })
            }
            Decision::JoinPending(id) => {
                let reply = pending_reply(id)?;
                Ok(StartSubmission::JoinPending { plan: id, reply })
            }
            Decision::Ignored => Err(Error::InvalidRegistry),
        }
    }

    /// Release the legacy Start body after checking a fresh trusted grant for
    /// this original request. The adapter revalidates the original bearer and
    /// the current writable workspace/pair before creating `access`; no client
    /// input or scope key alone is proof of authorization.
    /// A waiter may borrow the exact commit proof, but never its effects.
    /// This consumes one reply even on `WritePending`. Settle and publish under
    /// the serialized owner before another write; never replay a side effect.
    pub fn finish_start_reply(
        &self,
        access: Access,
        reply: StartReply,
        confirmed: Option<&ConfirmedPlan>,
    ) -> Result<String, Error> {
        self.finish_receipt_reply(access, Operation::Start, reply.0, confirmed)
    }

    fn finish_receipt_reply(
        &self,
        access: Access,
        operation: Operation,
        reply: BoundReceiptReply,
        confirmed: Option<&ConfirmedPlan>,
    ) -> Result<String, Error> {
        if access.check(operation)? != reply.key.scope {
            return Err(Error::Denied);
        }
        self.open()?;
        if self.owner != reply.owner || reply.plan.as_ref() != confirmed.map(|proof| &proof.0) {
            return Err(Error::StalePlan);
        }
        let row = self.rows.get(&reply.key).ok_or(Error::NotFound)?;
        if row.id != reply.view.job_id
            || row.fingerprint != reply.fingerprint
            || self.reply_generation(row.id)? != reply.generation
        {
            return Err(Error::StalePlan);
        }
        Ok(Self::receipt_json(reply.view))
    }

    pub fn start(
        &mut self,
        access: Access,
        req: StartRequest,
        now: Millis,
    ) -> Result<Decision, Error> {
        if access.check(Operation::Start)? != req.key.scope {
            return Err(Error::Denied);
        }
        if let Some(pending) = self
            .pending
            .as_ref()
            .filter(|_| self.state == OwnerState::Open)
        {
            let matches = pending.plan.changes.iter().any(|change| {
                matches!(change, Change::Upsert { before: None, after }
                    if after.key == req.key && after.fingerprint == req.fingerprint)
            });
            if matches {
                return Ok(Decision::JoinPending(pending.plan.id));
            }
        }
        self.open()?;
        Self::now(now)?;
        let previous = self
            .rows
            .get(&req.key)
            .copied()
            .filter(|r| !r.expired(now) || self.lives.contains_key(&r.key));
        if previous.is_none() && req.kind == SubmitKind::KnownRetry {
            return Err(Error::KnownRetryMissing);
        }
        if previous.is_some_and(|r| r.fingerprint != req.fingerprint) {
            return Err(Error::IdempotencyConflict);
        }
        let mut changes: Vec<_> = self
            .rows
            .values()
            .filter(|row| row.expired(now) && !self.lives.contains_key(&row.key))
            .map(|row| Change::Remove { before: *row })
            .collect();
        if let Some(old) = previous {
            return if changes.is_empty() {
                Ok(Decision::Existing(old.view()))
            } else {
                self.stage(changes, vec![], Effect::None, Some(old.view()), false)
            };
        }
        if self.lives.len() >= self.max_active || self.rows.len() - changes.len() >= MAX_RECEIPTS {
            return Err(Error::Busy);
        }
        if self.rows.values().any(|row| row.id == req.suggested_id) {
            return Err(Error::InvalidRegistry);
        }
        let next = StoredReceipt::for_recovery(
            req.key,
            req.suggested_id,
            req.fingerprint,
            WireState::Queued,
            None,
            now,
            now,
        )?;
        changes.push(Change::Upsert {
            before: None,
            after: next,
        });
        // stage consumes this same next ID synchronously under &mut self.
        // Neither the slot nor its token is published before confirm.
        let incarnation = Incarnation(self.next_plan_id()?.1);
        let slot = LiveSlot {
            phase: Live::Before(req.approval),
            incarnation,
        };
        self.stage(
            changes,
            vec![(next.key, Some(slot))],
            Effect::CheckRunGrant(self.token(next, incarnation)),
            Some(next.view()),
            false,
        )
    }
    fn cancel_target(
        &self,
        access: Access,
        id: JobId,
        now: Millis,
    ) -> Result<StoredReceipt, Error> {
        let scope = access.check(Operation::Cancel)?;
        self.open()?;
        Self::now(now)?;
        self.find(scope, id)
    }

    pub fn cancel(&mut self, access: Access, id: JobId, now: Millis) -> Result<Decision, Error> {
        let row = self.cancel_target(access, id, now)?;
        self.stop_one(row, now)
    }

    /// Prepare one scoped Cancel reply. A dispatched runner remains cancelling
    /// until trusted settlement. While storage is pending, Cancel does not join
    /// or signal again. Only the owner may deliver the confirmed abort effect.
    pub fn cancel_for_reply(
        &mut self,
        access: Access,
        id: JobId,
        now: Millis,
    ) -> Result<CancelSubmission, Error> {
        let row = self.cancel_target(access, id, now)?;
        let generation = self.reply_generation(row.id)?;
        let owner = self.owner;
        let reply = |view, plan| {
            CancelReply(BoundReceiptReply {
                owner,
                key: row.key,
                fingerprint: row.fingerprint,
                generation,
                view,
                plan,
            })
        };
        match self.stop_one(row, now)? {
            Decision::Existing(view) => Ok(CancelSubmission::Existing(reply(view, None))),
            Decision::Write(plan) => {
                let [change] = plan.changes() else {
                    return Err(Error::InvalidRegistry);
                };
                let Change::Upsert {
                    before: Some(before),
                    after,
                } = change
                else {
                    return Err(Error::InvalidRegistry);
                };
                if *before != row || after.key != row.key || after.id != row.id {
                    return Err(Error::InvalidRegistry);
                }
                let reply = reply(after.view(), Some(plan.id()));
                Ok(CancelSubmission::Write { plan, reply })
            }
            Decision::JoinPending(_) | Decision::Ignored => Err(Error::InvalidRegistry),
        }
    }

    /// Release the point-in-time legacy Cancel snapshot, not a newer settlement.
    /// The adapter revalidates this original bearer and the current writable
    /// workspace/pair to create fresh Cancel access, just as for Start.
    /// Consume the reply even on `WritePending`; do not replay cancellation.
    pub fn finish_cancel_reply(
        &self,
        access: Access,
        reply: CancelReply,
        confirmed: Option<&ConfirmedPlan>,
    ) -> Result<String, Error> {
        self.finish_receipt_reply(access, Operation::Cancel, reply.0, confirmed)
    }

    fn stop_one(&mut self, old: StoredReceipt, now: Millis) -> Result<Decision, Error> {
        let Some(slot) = self.lives.get(&old.key).copied() else {
            return Ok(Decision::Existing(old.view()));
        };
        let token = self.token(old, slot.incarnation);
        match slot.phase {
            Live::Dispatched if old.state == WireState::Running => self.update(
                old,
                old.with(WireState::Cancelling, None, now),
                Some(Live::Dispatched),
                Effect::AbortRunner(token),
            ),
            Live::Before(_) | Live::Awaiting | Live::ReadyForClaim => self.update(
                old,
                old.with(WireState::Cancelled, None, now),
                None,
                Effect::AbortLocal(token),
            ),
            _ => Ok(Decision::Existing(old.view())),
        }
    }
    pub fn advance(
        &mut self,
        token: WorkToken,
        event: Event,
        now: Millis,
    ) -> Result<Decision, Error> {
        if token.owner != self.owner || self.state == OwnerState::Sealed {
            return Ok(Decision::Ignored);
        }
        self.idle()?;
        Self::now(now)?;
        let Some((old, slot)) = self.matching_slot(token) else {
            return Ok(Decision::Ignored);
        };
        if self.state == OwnerState::Stopping
            && !matches!(
                event,
                Event::Settled { .. } | Event::UncertainOutcome | Event::QuiescedWithoutVerdict
            )
        {
            return Ok(Decision::Ignored);
        }
        let (state, code, keep, action) = match (slot.phase, event) {
            (Live::Before(_), Event::InitialGrant(false)) => {
                (WireState::Interrupted, None, None, Effect::None)
            }
            (Live::Before(ApprovalPolicy::Required), Event::InitialGrant(true)) => (
                WireState::AwaitingApproval,
                None,
                Some(Live::Awaiting),
                Effect::PromptLocalApproval(token),
            ),
            (Live::Before(ApprovalPolicy::NotConfigured), Event::InitialGrant(true))
            | (
                Live::Awaiting,
                Event::Approval {
                    affirmed: true,
                    current_grant: true,
                },
            ) => (
                WireState::Running,
                None,
                Some(Live::ReadyForClaim),
                Effect::RunnerReady(token),
            ),
            (Live::Awaiting, Event::Approval { .. }) => {
                (WireState::Blocked, None, None, Effect::None)
            }
            (_, Event::StopRequested) => return self.stop_one(old, now),
            (
                Live::Dispatched,
                Event::Settled {
                    exit,
                    native_cancelled,
                },
            ) => {
                if native_cancelled
                    && (old.state == WireState::Cancelling || self.state == OwnerState::Stopping)
                {
                    (WireState::Cancelled, exit, None, Effect::None)
                } else {
                    let final_state = match exit {
                        Some(ExitCode(0)) => WireState::Succeeded,
                        Some(_) => WireState::Failed,
                        None => WireState::Interrupted,
                    };
                    (final_state, exit, None, Effect::None)
                }
            }
            (Live::Dispatched, Event::UncertainOutcome) => {
                let abort =
                    if old.state == WireState::Cancelling || self.state == OwnerState::Stopping {
                        Effect::None // existing per-job or owner stop is already latched
                    } else {
                        Effect::AbortRunner(token)
                    };
                (
                    WireState::Interrupted,
                    None,
                    Some(Live::QuarantinedRunner),
                    abort,
                )
            }
            (Live::QuarantinedRunner, Event::UncertainOutcome) => return Ok(Decision::Ignored),
            (Live::QuarantinedRunner, Event::Settled { .. } | Event::QuiescedWithoutVerdict)
            | (Live::Dispatched, Event::QuiescedWithoutVerdict) => {
                // Late proof discharges ownership, never relabels an unknown effect
                // as succeeded/cancelled or authorizes a replay.
                (WireState::Interrupted, None, None, Effect::None)
            }
            _ => return Err(Error::InvalidTransition),
        };
        self.update(old, old.with(state, code, now), keep, action)
    }
    /// Follow a confirmed Running transition with a fresh, scope-bound grant check.
    /// Only a currently owned unclaimed receipt can produce a one-use handoff.
    /// This must execute in the same owner serialization boundary as actual handoff.
    pub fn claim_runner(
        &mut self,
        access: Access,
        token: WorkToken,
        now: Millis,
    ) -> Result<DispatchClaim, Error> {
        if access.op != Operation::Run || access.scope != token.key.scope {
            return Err(Error::Denied);
        }
        if token.owner != self.owner
            || matches!(self.state, OwnerState::Stopping | OwnerState::Sealed)
        {
            return Ok(DispatchClaim::Ignored);
        }
        self.open()?;
        Self::now(now)?;
        let Some((old, slot)) = self.matching_slot(token) else {
            return Ok(DispatchClaim::Ignored);
        };
        if old.state != WireState::Running || slot.phase != Live::ReadyForClaim {
            return Ok(DispatchClaim::Ignored);
        }
        if !access.allowed {
            let Decision::Write(plan) = self.update(
                old,
                old.with(WireState::Interrupted, None, now),
                None,
                Effect::None,
            )?
            else {
                return Err(Error::InvalidTransition);
            };
            return Ok(DispatchClaim::DeniedWrite(plan));
        }
        self.lives
            .insert(token.key, slot.with_phase(Live::Dispatched));
        Ok(DispatchClaim::Proceed(RunnerPermit(token)))
    }

    pub fn stop_owner(&mut self, now: Millis) -> Result<Decision, Error> {
        self.open()?;
        Self::now(now)?;
        let (mut changes, mut lives, mut aborts) = (Vec::new(), Vec::new(), Vec::new());
        for (key, slot) in &self.lives {
            let old = *self.rows.get(key).ok_or(Error::InvalidRegistry)?;
            let wait = slot.phase.might_own_native_work();
            let token = self.token(old, slot.incarnation);
            if !wait {
                aborts.push(AbortTarget::Local(token));
            } else if slot.phase == Live::Dispatched && old.state == WireState::Running {
                aborts.push(AbortTarget::Runner(token));
            }
            let state = if wait {
                WireState::Interrupted
            } else {
                WireState::Cancelled
            };
            changes.push(Change::Upsert {
                before: Some(old),
                after: old.with(state, None, now),
            });
            if !wait {
                lives.push((*key, None));
            }
        }
        self.stage(
            changes,
            lives,
            Effect::OwnerStopping {
                owner: self.owner,
                newly_latched: aborts,
            },
            None,
            true,
        )
    }
    /// The real caller has finished its bounded wait. No callbacks hold authority
    /// after seal, even if the action can still settle elsewhere.
    pub fn seal(&mut self) -> Result<(), Error> {
        self.idle()?;
        if self.state != OwnerState::Stopping {
            return Err(Error::InvalidTransition);
        }
        self.generations.clear();
        self.lives.clear();
        self.state = OwnerState::Sealed;
        Ok(())
    }
}
