use comgu_gemini_receipt_rules::*;

fn t(n: u64) -> Millis {
    Millis::new(n).unwrap()
}
fn s(n: u8) -> ScopeKey {
    ScopeKey::from_bridge([n; 32])
}
fn key(owner: u8, req: u8) -> ReceiptKey {
    ReceiptKey {
        scope: s(owner),
        request: RequestKey::from_bridge([req; 32]),
    }
}
fn id(n: u8) -> JobId {
    JobId::from_bytes([n; 16])
}
fn fp(n: u8) -> Fingerprint {
    Fingerprint::from_bridge([n; 32])
}
fn epoch(n: u64) -> OwnerEpoch {
    OwnerEpoch::new(n).unwrap()
}
fn start_key(owner: u8, req: u8, n: u8) -> StartRequest {
    StartRequest {
        key: key(owner, req),
        fingerprint: fp(7),
        suggested_id: id(n),
        approval: ApprovalPolicy::Required,
        kind: SubmitKind::LegacyExplicit,
    }
}
fn permit(owner: u8, op: Operation) -> Access {
    Access::new(s(owner), op, true)
}
fn ready(max_active: usize) -> Registry {
    Recovery::prepare(
        epoch(1),
        Vec::new(),
        max_active,
        t(1),
        PriorOwnerWork::VerifiedQuiescent,
    )
    .unwrap()
    .confirm(Commit::Confirmed)
    .unwrap()
}
fn write(out: Decision) -> Plan {
    let Decision::Write(p) = out else { panic!() };
    p
}
fn reply(out: Decision) -> ReceiptView {
    let Decision::Existing(v) = out else { panic!() };
    v
}
fn applied(reg: &mut Registry, plan: Plan) -> Applied {
    reg.confirm(plan.id(), Commit::Confirmed).unwrap()
}
fn submit(reg: &mut Registry, req: StartRequest) -> Plan {
    write(reg.start(permit(1, Operation::Start), req, t(10)).unwrap())
}
fn begin(reg: &mut Registry, req: StartRequest) -> WorkToken {
    let p = submit(reg, req);
    let post = applied(reg, p);
    assert_eq!(post.view.unwrap().state, WireState::Queued);
    let Effect::CheckRunGrant(token) = post.effect else {
        panic!()
    };
    token
}
fn await_approval(reg: &mut Registry, work: WorkToken) {
    let p = write(reg.advance(work, Event::InitialGrant(true), t(20)).unwrap());
    assert!(matches!(
        applied(reg, p).effect,
        Effect::PromptLocalApproval(_)
    ));
}
fn run(reg: &mut Registry) -> WorkToken {
    let work = begin(reg, start_key(1, 1, 1));
    await_approval(reg, work);
    let p = write(
        reg.advance(
            work,
            Event::Approval {
                affirmed: true,
                current_grant: true,
            },
            t(30),
        )
        .unwrap(),
    );
    assert!(matches!(applied(reg, p).effect, Effect::RunnerReady(_)));
    let DispatchClaim::Proceed(permit) = reg
        .claim_runner(permit(1, Operation::Run), work, t(31))
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(permit.into_token(), work);
    work
}
fn cancel(reg: &mut Registry, job: u8, now: u64) -> Plan {
    write(
        reg.cancel(permit(1, Operation::Cancel), id(job), t(now))
            .unwrap(),
    )
}
fn view(reg: &Registry, job: u8) -> ReceiptView {
    reg.status(permit(1, Operation::Status), id(job)).unwrap()
}
fn settled(code: i64, native_cancelled: bool) -> Event {
    Event::Settled {
        exit: ExitCode::new(code),
        native_cancelled,
    }
}

#[test]
fn wire_spellings_and_numeric_limits_match_legacy() {
    assert_eq!(
        WireState::ALL.map(WireState::wire),
        [
            "queued",
            "awaiting_approval",
            "running",
            "cancelling",
            "succeeded",
            "failed",
            "cancelled",
            "blocked",
            "interrupted"
        ]
    );
    for n in [0, 130, 9, -9, (1_i64 << 53) - 1] {
        assert_eq!(ExitCode::new(n).unwrap().get(), n);
    }
    assert!(ExitCode::new(1_i64 << 53).is_none());
    assert!(ExitCode::new(-(1_i64 << 53)).is_none());
    assert!(Millis::new(1_u64 << 53).is_none());
    assert!(Error::IdempotencyConflict.legacy_label() == Some("JOB_IDEMPOTENCY_CONFLICT"));
    assert!(Error::KnownRetryMissing.legacy_label().is_none());
}

#[test]
fn receipt_is_written_before_grant_check_and_dispatch_after_running_commit() {
    let mut r = ready(2);
    let p = submit(&mut r, start_key(1, 1, 1));
    assert_eq!(p.changes().len(), 1);
    assert_eq!(
        r.status(permit(1, Operation::Status), id(1)),
        Err(Error::WritePending)
    );
    assert!(
        matches!(p.changes()[0],Change::Upsert{before:None,after} if after.state()==WireState::Queued)
    );
    let Effect::CheckRunGrant(work) = applied(&mut r, p).effect else {
        panic!()
    };
    let p = write(r.advance(work, Event::InitialGrant(true), t(20)).unwrap());
    assert!(
        matches!(p.changes()[0],Change::Upsert{before:Some(old),after} if old.state()==WireState::Queued&&after.state()==WireState::AwaitingApproval)
    );
    assert_eq!(applied(&mut r, p).effect, Effect::PromptLocalApproval(work));
    let q = write(
        r.advance(
            work,
            Event::Approval {
                affirmed: true,
                current_grant: true,
            },
            t(30),
        )
        .unwrap(),
    );
    assert!(matches!(q.changes()[0],Change::Upsert{after,..} if after.state()==WireState::Running));
    assert_eq!(applied(&mut r, q).effect, Effect::RunnerReady(work));
    assert_eq!(
        r.advance(
            work,
            Event::Approval {
                affirmed: true,
                current_grant: true
            },
            t(31)
        ),
        Err(Error::InvalidTransition)
    );
}

#[test]
fn same_key_same_spec_returns_same_id_conflict_precedes_capacity() {
    let mut r = ready(1);
    let _ = begin(&mut r, start_key(1, 1, 1));
    let again = reply(
        r.start(permit(1, Operation::Start), start_key(1, 1, 2), t(50))
            .unwrap(),
    );
    assert_eq!(again.job_id, id(1));
    let mut change = start_key(1, 1, 2);
    change.fingerprint = fp(9);
    assert_eq!(
        r.start(permit(1, Operation::Start), change, t(51)),
        Err(Error::IdempotencyConflict)
    );
    assert_eq!(
        r.start(permit(1, Operation::Start), start_key(1, 2, 2), t(52)),
        Err(Error::Busy)
    );
}

#[test]
fn owner_and_grant_scoping_and_proof_mode_do_not_leak() {
    let mut r = ready(2);
    let _ = begin(&mut r, start_key(1, 1, 1));
    assert_eq!(
        r.status(permit(2, Operation::Status), id(1)),
        Err(Error::NotFound)
    );
    assert_eq!(
        r.cancel(permit(2, Operation::Cancel), id(1), t(20)),
        Err(Error::NotFound)
    );
    assert_eq!(
        r.status(Access::new(s(1), Operation::Status, false), id(1)),
        Err(Error::Denied)
    );
    assert_eq!(
        r.status(permit(1, Operation::Start), id(1)),
        Err(Error::Denied)
    );
    let p = write(
        r.start(permit(2, Operation::Start), start_key(2, 1, 2), t(20))
            .unwrap(),
    );
    assert_eq!(applied(&mut r, p).view.unwrap().job_id, id(2));
}

#[test]
fn cancelled_local_approval_cannot_run_after_late_yes() {
    let mut r = ready(1);
    let w = begin(&mut r, start_key(1, 1, 1));
    await_approval(&mut r, w);
    let p = cancel(&mut r, 1, 26);
    let a = applied(&mut r, p);
    assert_eq!(a.effect, Effect::AbortLocal(w));
    assert_eq!(a.view.unwrap().state, WireState::Cancelled);
    assert_eq!(
        r.advance(
            w,
            Event::Approval {
                affirmed: true,
                current_grant: true
            },
            t(27)
        ),
        Ok(Decision::Ignored)
    );
    assert_eq!(view(&r, 1).state, WireState::Cancelled);
    assert!(matches!(
        r.start(permit(1, Operation::Start), start_key(1, 2, 2), t(28)),
        Ok(Decision::Write(_))
    ));
}

#[test]
fn decline_or_lost_grant_after_local_yes_is_blocked_and_not_reprompted() {
    for event in [
        Event::Approval {
            affirmed: false,
            current_grant: true,
        },
        Event::Approval {
            affirmed: true,
            current_grant: false,
        },
    ] {
        let mut r = ready(1);
        let w = begin(&mut r, start_key(1, 1, 1));
        await_approval(&mut r, w);
        let p = write(r.advance(w, event, t(31)).unwrap());
        let result = applied(&mut r, p);
        assert_eq!(result.effect, Effect::None);
        assert_eq!(result.view.unwrap().state, WireState::Blocked);
        assert_eq!(
            reply(
                r.start(permit(1, Operation::Start), start_key(1, 1, 3), t(40))
                    .unwrap()
            )
            .state,
            WireState::Blocked
        );
    }
}

#[test]
fn first_preflight_denial_is_interrupted_per_v4_and_late_denial_cannot_relabel_cancel() {
    let mut r = ready(2);
    let w = begin(&mut r, start_key(1, 1, 1));
    let p = write(r.advance(w, Event::InitialGrant(false), t(20)).unwrap());
    assert_eq!(
        applied(&mut r, p).view.unwrap().state,
        WireState::Interrupted
    );
    let w = begin(&mut r, start_key(1, 2, 2));
    let p = cancel(&mut r, 2, 21);
    applied(&mut r, p);
    assert_eq!(
        r.advance(w, Event::InitialGrant(false), t(22)),
        Ok(Decision::Ignored)
    );
    assert_eq!(view(&r, 2).state, WireState::Cancelled);
}

#[test]
fn cooperative_cancel_keeps_slot_and_actual_normal_exit_wins_stop_race() {
    let mut r = ready(1);
    let token = run(&mut r);
    let p = cancel(&mut r, 1, 40);
    let a = applied(&mut r, p);
    assert_eq!(a.effect, Effect::AbortRunner(token));
    assert_eq!(a.view.unwrap().state, WireState::Cancelling);
    assert_eq!(
        r.start(permit(1, Operation::Start), start_key(1, 2, 2), t(41)),
        Err(Error::Busy)
    );
    assert_eq!(
        reply(
            r.cancel(permit(1, Operation::Cancel), id(1), t(42))
                .unwrap()
        )
        .state,
        WireState::Cancelling
    );
    let p = write(r.advance(token, settled(0, false), t(43)).unwrap());
    let result = applied(&mut r, p).view.unwrap();
    assert_eq!(result.state, WireState::Succeeded);
    assert_eq!(result.exit_code.unwrap().get(), 0);
}

#[test]
fn cancellation_requires_the_actual_runner_ack_and_stop_request() {
    for (requested, outcome, expected) in [
        (
            true,
            Event::Settled {
                exit: None,
                native_cancelled: true,
            },
            WireState::Cancelled,
        ),
        (true, settled(130, true), WireState::Cancelled),
        (
            true,
            Event::Settled {
                exit: None,
                native_cancelled: false,
            },
            WireState::Interrupted,
        ),
        (false, settled(130, true), WireState::Failed),
        (false, Event::UncertainOutcome, WireState::Interrupted),
    ] {
        let mut r = ready(1);
        let w = run(&mut r);
        if requested {
            let p = cancel(&mut r, 1, 40);
            applied(&mut r, p);
        }
        let p = write(r.advance(w, outcome, t(50)).unwrap());
        let actual = applied(&mut r, p).view.unwrap();
        assert_eq!(actual.state, expected);
        let q = reply(
            r.start(permit(1, Operation::Start), start_key(1, 1, 9), t(51))
                .unwrap(),
        );
        assert_eq!(q, actual);
    }
}

#[test]
fn storage_rejection_or_unknown_commit_does_not_issue_a_launch_and_quarantines_owner() {
    for outcome in [Commit::Rejected, Commit::Unknown] {
        let mut r = ready(1);
        let w = begin(&mut r, start_key(1, 1, 1));
        await_approval(&mut r, w);
        let p = write(
            r.advance(
                w,
                Event::Approval {
                    affirmed: true,
                    current_grant: true,
                },
                t(31),
            )
            .unwrap(),
        );
        let result = r.confirm(p.id(), outcome).unwrap();
        assert_eq!(result.view, None);
        assert_eq!(result.effect, Effect::AbortOwner(epoch(1)));
        assert_eq!(
            r.start(permit(1, Operation::Start), start_key(1, 1, 3), t(40)),
            Err(Error::Unavailable)
        );
        assert_eq!(
            r.status(permit(1, Operation::Status), id(1)),
            Err(Error::Unavailable)
        );
        assert_eq!(
            r.confirm(p.id(), Commit::Confirmed),
            Err(Error::Unavailable)
        );
    }
}

#[test]
fn owner_stop_can_accept_real_settlement_while_open_then_seals() {
    let mut r = ready(2);
    let w = run(&mut r);
    let waiting = begin(&mut r, start_key(1, 2, 2));
    let p = write(r.stop_owner(t(100)).unwrap());
    assert_eq!(
        applied(&mut r, p).effect,
        Effect::OwnerStopping {
            owner: epoch(1),
            newly_latched: vec![AbortTarget::Runner(w), AbortTarget::Local(waiting)]
        }
    );
    assert_eq!(
        r.advance(waiting, Event::InitialGrant(true), t(101)),
        Ok(Decision::Ignored)
    );
    let p = write(r.advance(w, settled(130, true), t(102)).unwrap());
    let result = applied(&mut r, p).view.unwrap();
    assert_eq!(result.state, WireState::Cancelled);
    assert_eq!(result.exit_code.unwrap().get(), 130);
    r.seal().unwrap();
    assert_eq!(
        r.advance(w, settled(0, false), t(103)),
        Ok(Decision::Ignored)
    );
    let durable = r.records_for_test();
    assert_eq!(
        durable
            .iter()
            .find(|row| row.id() == id(2))
            .unwrap()
            .state(),
        WireState::Cancelled
    );
}

#[test]
fn recovered_active_states_interrupt_without_rebuilding_live_work() {
    for (i, state) in [
        WireState::Queued,
        WireState::AwaitingApproval,
        WireState::Running,
        WireState::Cancelling,
    ]
    .into_iter()
    .enumerate()
    {
        let old = StoredReceipt::for_recovery(key(1, 1), id(1), fp(7), state, None, t(20), t(25))
            .unwrap();
        let recover = Recovery::prepare(
            epoch(8),
            vec![old],
            1,
            t(40),
            PriorOwnerWork::VerifiedQuiescent,
        )
        .unwrap();
        assert_eq!(recover.changes().len(), 1, "stage {i}");
        let mut n = recover.confirm(Commit::Confirmed).unwrap();
        let previous = reply(
            n.start(permit(1, Operation::Start), start_key(1, 1, 9), t(41))
                .unwrap(),
        );
        assert_eq!(previous.state, WireState::Interrupted);
        assert_eq!(previous.job_id, id(1));
        assert_eq!(previous.exit_code, None);
        assert_eq!(previous.retained_until, Some(t(40 + RETENTION_MS)));
    }
    let mut old = ready(1);
    let previous = run(&mut old);
    let recovered = Recovery::prepare(
        epoch(2),
        old.records_for_test(),
        1,
        t(50),
        PriorOwnerWork::VerifiedQuiescent,
    )
    .unwrap();
    let mut new = recovered.confirm(Commit::Confirmed).unwrap();
    assert_eq!(
        new.advance(previous, settled(0, false), t(60)),
        Ok(Decision::Ignored)
    );
}

#[test]
fn unknown_recovery_ack_never_opens_and_duplicate_rows_are_refused() {
    let old = StoredReceipt::for_recovery(
        key(1, 1),
        id(1),
        fp(7),
        WireState::Running,
        None,
        t(20),
        t(21),
    )
    .unwrap();
    assert!(matches!(
        Recovery::prepare(
            epoch(2),
            vec![old],
            1,
            t(50),
            PriorOwnerWork::VerifiedQuiescent
        )
        .unwrap()
        .confirm(Commit::Unknown),
        Err(Error::Unavailable)
    ));
    assert!(matches!(
        Recovery::prepare(
            epoch(2),
            vec![old, old],
            1,
            t(50),
            PriorOwnerWork::VerifiedQuiescent
        ),
        Err(Error::InvalidRegistry)
    ));
}

#[test]
fn retention_horizon_preserves_boundary_and_never_auto_replays_a_known_retry() {
    let mut r = ready(2);
    let token = run(&mut r);
    let p = write(
        r.advance(token, Event::QuiescedWithoutVerdict, t(40))
            .unwrap(),
    );
    applied(&mut r, p);
    let mut retry = start_key(1, 1, 2);
    retry.kind = SubmitKind::KnownRetry;
    let last = 40 + RETENTION_MS;
    assert_eq!(
        reply(
            r.start(permit(1, Operation::Start), retry, t(last))
                .unwrap()
        )
        .job_id,
        id(1)
    );
    assert_eq!(
        r.start(permit(1, Operation::Start), retry, t(last + 1)),
        Err(Error::KnownRetryMissing)
    );
    retry.kind = SubmitKind::LegacyExplicit;
    let p = write(
        r.start(permit(1, Operation::Start), retry, t(last + 2))
            .unwrap(),
    );
    assert!(matches!(p.changes()[0],Change::Remove{before} if before.id()==id(1)));
    assert_eq!(applied(&mut r, p).view.unwrap().job_id, id(2));
}

fn runner_ready_without_prompt(r: &mut Registry) -> WorkToken {
    let mut spec = start_key(1, 1, 1);
    spec.approval = ApprovalPolicy::NotConfigured;
    let w = begin(r, spec);
    let p = write(r.advance(w, Event::InitialGrant(true), t(20)).unwrap());
    assert_eq!(applied(r, p).effect, Effect::RunnerReady(w));
    w
}

#[test]
fn final_dispatch_claim_rechecks_current_scope_and_is_one_shot() {
    let mut r = ready(1);
    let token = runner_ready_without_prompt(&mut r);
    assert_eq!(
        r.advance(token, settled(0, false), t(21)),
        Err(Error::InvalidTransition)
    );
    assert_eq!(
        r.claim_runner(permit(2, Operation::Run), token, t(22)),
        Err(Error::Denied)
    );
    let DispatchClaim::Proceed(once) = r
        .claim_runner(permit(1, Operation::Run), token, t(22))
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(once.into_token(), token);
    assert_eq!(
        r.claim_runner(permit(1, Operation::Run), token, t(23)),
        Ok(DispatchClaim::Ignored)
    );
}

#[test]
fn grant_revoked_or_cancelled_during_durable_running_handoff_cannot_dispatch() {
    let mut r = ready(1);
    let token = runner_ready_without_prompt(&mut r);
    let DispatchClaim::DeniedWrite(p) = r
        .claim_runner(Access::new(s(1), Operation::Run, false), token, t(24))
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(
        applied(&mut r, p).view.unwrap().state,
        WireState::Interrupted
    );
    assert_eq!(
        r.claim_runner(permit(1, Operation::Run), token, t(25)),
        Ok(DispatchClaim::Ignored)
    );

    let mut r = ready(1);
    let token = runner_ready_without_prompt(&mut r);
    let p = cancel(&mut r, 1, 27);
    let result = applied(&mut r, p);
    assert_eq!(result.view.unwrap().state, WireState::Cancelled);
    assert_eq!(result.effect, Effect::AbortLocal(token));
    assert_eq!(
        r.claim_runner(permit(1, Operation::Run), token, t(28)),
        Ok(DispatchClaim::Ignored)
    );
}

#[test]
fn delayed_ack_for_prior_plan_cannot_confirm_current_plan() {
    let mut r = ready(1);
    let p = submit(&mut r, start_key(1, 1, 1));
    let first = p.id();
    let Effect::CheckRunGrant(w) = applied(&mut r, p).effect else {
        panic!()
    };
    let second = write(r.advance(w, Event::InitialGrant(true), t(20)).unwrap());
    assert_eq!(r.confirm(first, Commit::Confirmed), Err(Error::StalePlan));
    assert_eq!(
        applied(&mut r, second).effect,
        Effect::PromptLocalApproval(w)
    );
}

#[test]
fn deadline_without_runner_and_runtime_revocation_have_distinct_effects() {
    let mut r = ready(1);
    let w = begin(&mut r, start_key(1, 1, 1));
    let p = write(r.advance(w, Event::StopRequested, t(12)).unwrap());
    assert_eq!(applied(&mut r, p).effect, Effect::AbortLocal(w));
    assert_eq!(view(&r, 1).state, WireState::Cancelled);
    let mut r = ready(1);
    let w = run(&mut r);
    let p = write(r.advance(w, Event::StopRequested, t(36)).unwrap());
    assert_eq!(applied(&mut r, p).effect, Effect::AbortRunner(w));
    assert_eq!(view(&r, 1).state, WireState::Cancelling);
    assert_eq!(
        r.advance(w, Event::StopRequested, t(37)),
        Ok(Decision::Existing(view(&r, 1)))
    );
}

#[test]
fn old_active_rows_not_expired_and_log_authorization_matches_receipt_owner() {
    let mut r = ready(1);
    let _ = begin(&mut r, start_key(1, 1, 1));
    let n = RETENTION_MS * 3;
    let existing = reply(
        r.start(permit(1, Operation::Start), start_key(1, 1, 5), t(n))
            .unwrap(),
    );
    assert_eq!(existing.state, WireState::Queued);
    assert_eq!(existing.retained_until, None);
    assert_eq!(
        r.allow_log_lookup(permit(2, Operation::Logs), id(1)),
        Err(Error::NotFound)
    );
    assert_eq!(
        r.allow_log_lookup(permit(1, Operation::Logs), id(1)),
        Ok(())
    );
    assert_eq!(
        r.allow_log_lookup(permit(1, Operation::Status), id(1)),
        Err(Error::Denied)
    );
}

#[test]
fn storage_bound_observes_retained_receipts_and_rejects_oversized_reload() {
    let rows: Vec<_> = (0..MAX_RECEIPTS)
        .map(|ordinal| {
            let raw = u16::try_from(ordinal).unwrap().to_le_bytes();
            let mut request = [3; 32];
            request[..2].copy_from_slice(&raw);
            let mut job = [2; 16];
            job[..2].copy_from_slice(&raw);
            StoredReceipt::for_recovery(
                ReceiptKey {
                    scope: s(1),
                    request: RequestKey::from_bridge(request),
                },
                JobId::from_bytes(job),
                fp(1),
                WireState::Succeeded,
                ExitCode::new(0),
                t(11),
                t(12),
            )
            .unwrap()
        })
        .collect();
    let mut oversized = rows.clone();
    oversized.push(rows[0]);
    assert!(matches!(
        Recovery::prepare(
            epoch(2),
            oversized,
            2,
            t(20),
            PriorOwnerWork::VerifiedQuiescent
        ),
        Err(Error::InvalidRegistry)
    ));
    let mut full = Recovery::prepare(epoch(3), rows, 2, t(20), PriorOwnerWork::VerifiedQuiescent)
        .unwrap()
        .confirm(Commit::Confirmed)
        .unwrap();
    assert_eq!(
        full.start(permit(1, Operation::Start), start_key(1, 14, 1), t(40)),
        Err(Error::Busy)
    );
    let accepted = write(
        full.start(
            permit(1, Operation::Start),
            start_key(1, 14, 1),
            t(13 + RETENTION_MS),
        )
        .unwrap(),
    );
    assert_eq!(accepted.changes().len(), MAX_RECEIPTS + 1);
    assert_eq!(
        applied(&mut full, accepted).view.unwrap().state,
        WireState::Queued
    );
}

#[test]
fn unknown_initial_insert_quarantines_without_any_runner_or_prompt() {
    let mut r = ready(1);
    let insert = submit(&mut r, start_key(1, 1, 1));
    let result = r.confirm(insert.id(), Commit::Unknown).unwrap();
    assert_eq!(
        result,
        Applied {
            effect: Effect::AbortOwner(epoch(1)),
            view: None
        }
    );
    assert_eq!(
        r.start(permit(1, Operation::Start), start_key(1, 1, 2), t(11)),
        Err(Error::Unavailable)
    );
}

#[test]
fn uncertain_runner_keeps_only_slot_and_never_replays_even_past_retention() {
    let mut r = ready(1);
    let token = run(&mut r);
    let p = write(r.advance(token, Event::UncertainOutcome, t(40)).unwrap());
    let observed = applied(&mut r, p);
    assert_eq!(observed.view.unwrap().state, WireState::Interrupted);
    assert_eq!(
        r.start(permit(1, Operation::Start), start_key(1, 2, 2), t(41)),
        Err(Error::Busy)
    );
    assert_eq!(observed.effect, Effect::AbortRunner(token));
    assert_eq!(
        reply(
            r.start(
                permit(1, Operation::Start),
                start_key(1, 1, 3),
                t(41 + RETENTION_MS)
            )
            .unwrap()
        )
        .job_id,
        id(1)
    );
    assert_eq!(
        r.start(
            permit(1, Operation::Start),
            start_key(1, 2, 3),
            t(41 + RETENTION_MS)
        ),
        Err(Error::Busy)
    );
    assert_eq!(
        r.advance(token, Event::UncertainOutcome, t(42 + RETENTION_MS)),
        Ok(Decision::Ignored)
    );
    let p = write(
        r.advance(token, Event::QuiescedWithoutVerdict, t(45 + RETENTION_MS))
            .unwrap(),
    );
    assert_eq!(
        applied(&mut r, p).view.unwrap().state,
        WireState::Interrupted
    );
    let accepted = write(
        r.start(
            permit(1, Operation::Start),
            start_key(1, 2, 3),
            t(46 + RETENTION_MS),
        )
        .unwrap(),
    );
    assert_eq!(
        applied(&mut r, accepted).view.unwrap().state,
        WireState::Queued
    );
}

#[test]
fn uncertainty_after_cancel_does_not_repeat_abort_or_upgrade_receipt() {
    let mut r = ready(1);
    let token = run(&mut r);
    let p = cancel(&mut r, 1, 40);
    assert_eq!(applied(&mut r, p).effect, Effect::AbortRunner(token));
    let p = write(r.advance(token, Event::UncertainOutcome, t(41)).unwrap());
    assert_eq!(applied(&mut r, p).effect, Effect::None);
    assert_eq!(
        r.start(permit(1, Operation::Start), start_key(1, 2, 2), t(42)),
        Err(Error::Busy)
    );
    assert_eq!(
        reply(
            r.cancel(permit(1, Operation::Cancel), id(1), t(43))
                .unwrap()
        )
        .state,
        WireState::Interrupted
    );
    let p = write(r.advance(token, settled(0, true), t(44)).unwrap());
    let receipt = applied(&mut r, p).view.unwrap();
    assert_eq!(receipt.state, WireState::Interrupted);
    assert_eq!(receipt.exit_code, None);
}

#[test]
fn pending_durable_insert_fans_in_only_exact_authenticated_retransmits() {
    let mut r = ready(1);
    let initial = submit(&mut r, start_key(1, 1, 1));
    let mut same = start_key(1, 1, 99);
    assert_eq!(
        r.start(permit(1, Operation::Start), same, t(11)),
        Ok(Decision::JoinPending(initial.id()))
    );
    assert_eq!(
        r.start(permit(2, Operation::Start), same, t(11)),
        Err(Error::Denied)
    );
    same.fingerprint = fp(31);
    assert_eq!(
        r.start(permit(1, Operation::Start), same, t(12)),
        Err(Error::WritePending)
    );
    assert_eq!(Error::WritePending.legacy_label(), None);
    let published = applied(&mut r, initial).view.unwrap();
    assert_eq!(published.job_id, id(1));
    assert_eq!(
        r.start(permit(1, Operation::Start), same, t(13)),
        Err(Error::IdempotencyConflict)
    );
}

#[test]
fn owner_stop_does_not_abort_uncertain_runner_twice_or_replace_quiescence_proof() {
    let mut r = ready(1);
    let w = run(&mut r);
    let p = write(r.advance(w, Event::UncertainOutcome, t(41)).unwrap());
    assert_eq!(applied(&mut r, p).effect, Effect::AbortRunner(w));
    let p = write(r.stop_owner(t(42)).unwrap());
    assert_eq!(
        applied(&mut r, p).effect,
        Effect::OwnerStopping {
            owner: epoch(1),
            newly_latched: vec![]
        }
    );
    r.seal().unwrap();
    assert_eq!(
        r.advance(w, settled(0, false), t(43)),
        Ok(Decision::Ignored)
    );
    let saved = r.records_for_test();
    assert!(matches!(
        Recovery::prepare(epoch(2), saved.clone(), 1, t(44), PriorOwnerWork::Unproven),
        Err(Error::Unavailable)
    ));
    let mut recovered =
        Recovery::prepare(epoch(2), saved, 1, t(46), PriorOwnerWork::VerifiedQuiescent)
            .unwrap()
            .confirm(Commit::Confirmed)
            .unwrap();
    let replay = reply(
        recovered
            .start(permit(1, Operation::Start), start_key(1, 1, 2), t(47))
            .unwrap(),
    );
    assert_eq!(replay.state, WireState::Interrupted);
    assert_eq!(replay.job_id, id(1));
    assert_eq!(replay.exit_code, None);
}

#[test]
fn log_page_proves_scope_and_receipt_before_parsing_cursor_or_reading_metadata() {
    let mut reg = ready(2);
    begin(&mut reg, start_key(1, 1, 1));
    for (access, receipt, expected) in [
        (permit(1, Operation::Status), id(1), Error::Denied),
        (
            Access::new(s(1), Operation::Logs, false),
            id(1),
            Error::Denied,
        ),
        (permit(2, Operation::Logs), id(1), Error::NotFound),
        (permit(1, Operation::Logs), id(99), Error::NotFound),
    ] {
        assert_eq!(
            reg.plan_log_page(
                access,
                receipt,
                || panic!("cursor first"),
                |_| panic!("read first")
            ),
            Err(expected)
        );
    }
    let pending = submit(&mut reg, start_key(1, 2, 2));
    assert_eq!(
        reg.plan_log_page(
            permit(1, Operation::Logs),
            id(1),
            || panic!("pending cursor"),
            |_| panic!("pending read"),
        ),
        Err(Error::WritePending)
    );
    applied(&mut reg, pending);
}

#[test]
fn cursor_paging_uses_legacy_truncation_and_future_bounds_without_output_bytes() {
    let mut reg = ready(2);
    begin(&mut reg, start_key(1, 1, 1));
    for (input, cursor, offset, count, truncated) in [
        (LogCursorInput::Omitted, 0, 0, 100, true),
        (LogCursorInput::Integer(4), 4, 0, 100, true),
        (LogCursorInput::Integer(5), 5, 0, 100, false),
        (LogCursorInput::Integer(6), 6, 1, 99, false),
        (LogCursorInput::Integer(105), 105, 100, 0, false),
    ] {
        let plan = reg
            .plan_log_page(
                permit(1, Operation::Logs),
                id(1),
                || input,
                |bound| bound.retained(5, 105),
            )
            .unwrap();
        assert_eq!((plan.cursor, plan.next_cursor), (cursor, 105));
        assert_eq!(plan.window_slice, Some(LogPageSlice { offset, count }));
        assert_eq!(plan.truncated, truncated);
        assert!(!plan.logs_lost);
    }
    assert_eq!(
        reg.plan_log_page(
            permit(1, Operation::Logs),
            id(1),
            || LogCursorInput::Integer(106),
            |bound| bound.retained(5, 105),
        ),
        Err(Error::BadLogCursor)
    );
    assert_eq!(Error::BadLogCursor.legacy_label(), Some("JOB_BAD_CURSOR"));
}

#[test]
fn invalid_cursor_does_not_read_log_metadata_and_safe_integer_boundary_is_exact() {
    let mut reg = ready(2);
    begin(&mut reg, start_key(1, 1, 1));
    const MAX: i64 = (1_i64 << 53) - 1;
    for input in [
        LogCursorInput::Integer(-1),
        LogCursorInput::Integer(MAX + 1),
        LogCursorInput::Integer(i64::MAX),
        LogCursorInput::Other,
    ] {
        assert_eq!(
            reg.plan_log_page(
                permit(1, Operation::Logs),
                id(1),
                || input,
                |_| panic!("invalid cursor read"),
            ),
            Err(Error::BadLogCursor)
        );
    }
    let retained = reg
        .plan_log_page(
            permit(1, Operation::Logs),
            id(1),
            || LogCursorInput::Integer(MAX),
            |bound| bound.retained(MAX as u64 - 128, MAX as u64),
        )
        .unwrap();
    assert_eq!(
        retained.window_slice,
        Some(LogPageSlice {
            offset: 128,
            count: 0
        })
    );
    let missing = reg
        .plan_log_page(
            permit(1, Operation::Logs),
            id(1),
            || LogCursorInput::Integer(MAX),
            LogBinding::confirmed_absent,
        )
        .unwrap();
    assert_eq!(
        (missing.cursor, missing.next_cursor),
        (MAX as u64, MAX as u64)
    );
    assert_eq!(missing.window_slice, None);
    assert!(missing.logs_lost && missing.truncated);
}

#[test]
fn history_loss_is_verified_absence_only_and_malformed_windows_fail_closed() {
    let mut reg = ready(2);
    begin(&mut reg, start_key(1, 1, 1));
    assert_eq!(
        reg.plan_log_page(
            permit(1, Operation::Logs),
            id(1),
            || LogCursorInput::Omitted,
            LogBinding::unavailable,
        ),
        Err(Error::Unavailable)
    );
    for (first, next) in [(2, 1), (0, 129), (u64::MAX - 2, u64::MAX)] {
        assert_eq!(
            reg.plan_log_page(
                permit(1, Operation::Logs),
                id(1),
                || LogCursorInput::Omitted,
                |bound| bound.retained(first, next),
            ),
            Err(Error::Unavailable)
        );
    }
    let empty = reg
        .plan_log_page(
            permit(1, Operation::Logs),
            id(1),
            || LogCursorInput::Omitted,
            |bound| bound.retained(0, 0),
        )
        .unwrap();
    assert_eq!(
        empty.window_slice,
        Some(LogPageSlice {
            offset: 0,
            count: 0
        })
    );
    assert!(!empty.logs_lost && !empty.truncated);
}

#[test]
fn receipt_and_epoch_are_bound_to_log_metadata_even_for_confirmed_absence() {
    let mut reg = ready(2);
    begin(&mut reg, start_key(1, 1, 1));
    begin(&mut reg, start_key(1, 2, 2));
    let mut first = None;
    reg.plan_log_page(
        permit(1, Operation::Logs),
        id(1),
        || LogCursorInput::Omitted,
        |bound| {
            first = Some(bound);
            bound.retained(0, 1)
        },
    )
    .unwrap();
    let stale = first.unwrap();
    assert_eq!(
        reg.plan_log_page(
            permit(1, Operation::Logs),
            id(2),
            || LogCursorInput::Omitted,
            |_| stale.retained(0, 1),
        ),
        Err(Error::Unavailable)
    );
    let reopened = Recovery::prepare(
        epoch(2),
        reg.records_for_test(),
        2,
        t(100),
        PriorOwnerWork::VerifiedQuiescent,
    )
    .unwrap()
    .confirm(Commit::Confirmed)
    .unwrap();
    assert_eq!(
        reopened.plan_log_page(
            permit(1, Operation::Logs),
            id(1),
            || LogCursorInput::Omitted,
            |_| stale.confirmed_absent(),
        ),
        Err(Error::Unavailable)
    );
}

#[test]
fn log_page_rejects_old_windows_after_exact_receipt_reinsertion() {
    let mut r = ready(2);
    let req = start_key(1, 1, 1);
    let work = begin(&mut r, req);
    let original = r.records_for_test()[0];
    let job = original.id();
    let access = permit(1, Operation::Logs);
    let mut old_binding = None;
    let original_page = r
        .plan_log_page(
            access,
            original.id(),
            || LogCursorInput::Omitted,
            |bound| {
                old_binding = Some(bound);
                bound.retained(3, 5)
            },
        )
        .unwrap();
    let old_binding = old_binding.unwrap();
    let done = write(r.advance(work, Event::InitialGrant(false), t(20)).unwrap());
    applied(&mut r, done);
    let prune = write(
        r.start(
            permit(1, Operation::Start),
            start_key(1, 2, 2),
            t(RETENTION_MS + 21),
        )
        .unwrap(),
    );
    assert!(
        prune
            .changes()
            .iter()
            .any(|change| matches!(change, Change::Remove { before } if before.id() == job))
    );
    applied(&mut r, prune);
    assert_eq!(
        r.plan_log_page(
            access,
            original.id(),
            || panic!("pruned row parsed the cursor"),
            |_| panic!("pruned row observed a window"),
        ),
        Err(Error::NotFound)
    );

    // Roll the clock back to the first creation time with the same grant,
    // request, fingerprint and public ID. The full durable row is identical.
    begin(&mut r, req);
    let replacement = r
        .records_for_test()
        .into_iter()
        .find(|row| row.key() == req.key)
        .unwrap();
    assert_eq!(replacement, original);
    for old in [old_binding.retained(3, 5), old_binding.confirmed_absent()] {
        assert_eq!(
            r.plan_log_page(
                access,
                replacement.id(),
                || LogCursorInput::Omitted,
                |_| old,
            ),
            Err(Error::Unavailable)
        );
    }
    assert_eq!(
        r.plan_log_page(
            access,
            replacement.id(),
            || LogCursorInput::Omitted,
            |bound| bound.retained(3, 5),
        )
        .unwrap(),
        original_page
    );
    assert_eq!(
        r.plan_log_page(
            access,
            replacement.id(),
            || LogCursorInput::Integer(4),
            LogBinding::confirmed_absent,
        )
        .unwrap(),
        LogPagePlan {
            cursor: 4,
            next_cursor: 4,
            window_slice: None,
            logs_lost: true,
            truncated: true,
        }
    );
}

// Two synthetic slot lifetimes in the pure registry. Advancing test time and
// reusing an inert fixture label do not start a runner or access real receipts.
fn two_slot_lifetimes() -> (Registry, WorkToken, WorkToken, u64) {
    let mut r = ready(2);
    let retired = run(&mut r);
    let p = write(
        r.advance(retired, Event::QuiescedWithoutVerdict, t(40))
            .unwrap(),
    );
    assert_eq!(
        applied(&mut r, p).view.unwrap().state,
        WireState::Interrupted
    );

    let now = 41 + RETENTION_MS;
    let p = write(
        r.start(permit(1, Operation::Start), start_key(1, 2, 2), t(now))
            .unwrap(),
    );
    assert_eq!(applied(&mut r, p).view.unwrap().job_id, id(2));
    assert_eq!(
        r.status(permit(1, Operation::Status), id(1)),
        Err(Error::NotFound)
    );

    let mut fixture = start_key(1, 1, 1);
    fixture.approval = ApprovalPolicy::NotConfigured;
    let p = write(
        r.start(permit(1, Operation::Start), fixture, t(now + 1))
            .unwrap(),
    );
    assert_eq!(
        r.status(permit(1, Operation::Status), id(1)),
        Err(Error::WritePending)
    );
    let Applied {
        effect: Effect::CheckRunGrant(current),
        view: Some(view),
    } = applied(&mut r, p)
    else {
        panic!("expected only the fixture grant request");
    };
    assert_eq!((view.job_id, view.state), (id(1), WireState::Queued));
    let p = write(
        r.advance(current, Event::InitialGrant(true), t(now + 2))
            .unwrap(),
    );
    assert_eq!(applied(&mut r, p).effect, Effect::RunnerReady(current));
    (r, retired, current, now + 3)
}

#[test]
fn a_retired_slot_cannot_claim_the_matching_fixture_labels() {
    let (mut r, retired, current, now) = two_slot_lifetimes();
    assert_eq!(
        r.claim_runner(permit(1, Operation::Run), retired, t(now)),
        Ok(DispatchClaim::Ignored)
    );
    assert_eq!(view(&r, 1).state, WireState::Running);
    let DispatchClaim::Proceed(once) = r
        .claim_runner(permit(1, Operation::Run), current, t(now))
        .unwrap()
    else {
        panic!("the current fixture claim must remain available");
    };
    assert_eq!(once.into_token(), current);
    assert_eq!(
        r.claim_runner(permit(1, Operation::Run), current, t(now)),
        Ok(DispatchClaim::Ignored)
    );
}

#[test]
fn a_retired_slot_cannot_settle_the_matching_current_fixture() {
    let (mut r, retired, current, now) = two_slot_lifetimes();
    assert!(matches!(
        r.claim_runner(permit(1, Operation::Run), current, t(now)),
        Ok(DispatchClaim::Proceed(_))
    ));
    let before = view(&r, 1);
    assert_eq!(
        r.advance(retired, settled(0, false), t(now + 1)),
        Ok(Decision::Ignored)
    );
    assert_eq!(view(&r, 1), before);
    let p = write(r.advance(current, settled(0, false), t(now + 1)).unwrap());
    assert_eq!(
        r.status(permit(1, Operation::Status), id(1)),
        Err(Error::WritePending)
    );
    assert_eq!(applied(&mut r, p).view.unwrap().state, WireState::Succeeded);
}

#[test]
fn status_json_matches_the_six_legacy_receipt_fields() {
    let mut r = ready(1);
    begin(&mut r, start_key(1, 1, 0xab));
    assert_eq!(
        r.status_json(permit(1, Operation::Status), id(0xab))
            .unwrap(),
        concat!(
            r#"{"job_id":"abababab-abab-abab-abab-abababababab","state":"queued","#,
            r#""exit_code":null,"created_at":10,"updated_at":10,"retained_until":null}"#
        )
    );

    let mut r = ready(1);
    let work = run(&mut r);
    let plan = write(r.advance(work, settled(-9, false), t(40)).unwrap());
    applied(&mut r, plan);
    assert_eq!(
        r.status_json(permit(1, Operation::Status), id(1)).unwrap(),
        concat!(
            r#"{"job_id":"01010101-0101-0101-0101-010101010101","state":"failed","#,
            r#""exit_code":-9,"created_at":10,"updated_at":40,"retained_until":604800040}"#
        )
    );
}

#[test]
fn status_json_preserves_scope_and_lookup_errors() {
    let mut r = ready(1);
    begin(&mut r, start_key(1, 1, 1));
    assert_eq!(
        r.status_json(permit(2, Operation::Status), id(1)),
        Err(Error::NotFound)
    );
    assert_eq!(
        r.status_json(Access::new(s(1), Operation::Status, false), id(1)),
        Err(Error::Denied)
    );
    assert_eq!(
        r.status_json(permit(1, Operation::Cancel), id(1)),
        Err(Error::Denied)
    );
    assert_eq!(
        r.status_json(permit(1, Operation::Status), id(2)),
        Err(Error::NotFound)
    );
}

#[test]
fn status_json_never_publishes_while_a_write_is_pending() {
    let mut r = ready(2);
    begin(&mut r, start_key(1, 1, 1));
    let request = start_key(1, 2, 2);
    let plan = submit(&mut r, request);
    assert_eq!(
        r.start(permit(1, Operation::Start), request, t(11)),
        Ok(Decision::JoinPending(plan.id()))
    );
    for job in [id(1), id(2)] {
        assert_eq!(
            r.status_json(permit(1, Operation::Status), job),
            Err(Error::WritePending)
        );
    }
    applied(&mut r, plan);
    assert!(r.status_json(permit(1, Operation::Status), id(2)).is_ok());
}

#[test]
fn status_json_returns_unavailable_when_commit_is_unknown() {
    let mut r = ready(2);
    begin(&mut r, start_key(1, 1, 1));
    let plan = submit(&mut r, start_key(1, 2, 2));
    assert!(
        r.confirm(plan.id(), Commit::Unknown)
            .unwrap()
            .view
            .is_none()
    );
    for job in [id(1), id(2)] {
        assert_eq!(
            r.status_json(permit(1, Operation::Status), job),
            Err(Error::Unavailable)
        );
    }
}

#[test]
fn status_json_reports_interrupted_without_inventing_a_verdict() {
    let mut r = ready(1);
    let work = run(&mut r);
    let plan = write(r.advance(work, Event::UncertainOutcome, t(41)).unwrap());
    applied(&mut r, plan);
    assert_eq!(
        r.status_json(permit(1, Operation::Status), id(1)).unwrap(),
        concat!(
            r#"{"job_id":"01010101-0101-0101-0101-010101010101","state":"interrupted","#,
            r#""exit_code":null,"created_at":10,"updated_at":41,"retained_until":604800041}"#
        )
    );
}

fn start_reply(r: &mut Registry, req: StartRequest, now: u64) -> (Plan, StartReply) {
    let StartSubmission::Write { plan, reply } = r
        .start_for_reply(permit(1, Operation::Start), req, t(now))
        .unwrap()
    else {
        panic!()
    };
    (plan, reply)
}

fn join_reply(r: &mut Registry, req: StartRequest, plan: PlanId) -> StartReply {
    let StartSubmission::JoinPending {
        plan: joined,
        reply,
    } = r
        .start_for_reply(permit(1, Operation::Start), req, t(11))
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(plan, joined);
    reply
}

#[test]
fn start_replies_join_one_confirmed_insert_by_actual_id() {
    let mut r = ready(2);
    let req = start_key(1, 1, 1);
    let (plan, author) = start_reply(&mut r, req, 10);
    let retransmit = StartRequest {
        suggested_id: id(99),
        ..req
    };
    let early = join_reply(&mut r, retransmit, plan.id());
    let waiter = join_reply(&mut r, retransmit, plan.id());
    assert_eq!(
        r.finish_start_reply(permit(1, Operation::Start), early, None),
        Err(Error::WritePending)
    );
    let conflict = StartRequest {
        fingerprint: fp(8),
        ..req
    };
    assert!(matches!(
        r.start_for_reply(permit(1, Operation::Start), conflict, t(11)),
        Err(Error::WritePending)
    ));

    let (applied, proof) = r.confirm_with_proof(plan.id(), Commit::Confirmed).unwrap();
    assert!(matches!(applied.effect, Effect::CheckRunGrant(_)));
    assert!(matches!(
        r.confirm_with_proof(plan.id(), Commit::Confirmed),
        Err(Error::StalePlan)
    ));
    let expected = r.status_json(permit(1, Operation::Status), id(1)).unwrap();
    for reply in [author, waiter] {
        assert_eq!(
            r.finish_start_reply(permit(1, Operation::Start), reply, proof.as_ref())
                .unwrap(),
            expected
        );
    }
    assert_eq!(r.records_for_test().len(), 1);
    assert!(matches!(
        r.start_for_reply(permit(1, Operation::Start), conflict, t(11)),
        Err(Error::IdempotencyConflict)
    ));
}

#[test]
fn start_reply_rechecks_scope_and_operation_after_confirm() {
    let mut r = ready(1);
    let req = start_key(1, 1, 1);
    let (plan, revoked) = start_reply(&mut r, req, 10);
    let swapped_scope = join_reply(&mut r, req, plan.id());
    let swapped_op = join_reply(&mut r, req, plan.id());
    let (_, proof) = r.confirm_with_proof(plan.id(), Commit::Confirmed).unwrap();

    for (access, reply) in [
        (Access::new(s(1), Operation::Start, false), revoked),
        (permit(2, Operation::Start), swapped_scope),
        (permit(1, Operation::Status), swapped_op),
    ] {
        assert_eq!(
            r.finish_start_reply(access, reply, proof.as_ref()),
            Err(Error::Denied)
        );
    }
}

#[test]
fn start_reply_withholds_unknown_or_rejected_commits_but_keeps_abort() {
    for ack in [Commit::Unknown, Commit::Rejected] {
        let mut r = ready(2);
        let (first, old_reply) = start_reply(&mut r, start_key(1, 1, 1), 10);
        let (_, old_proof) = r.confirm_with_proof(first.id(), Commit::Confirmed).unwrap();
        let (plan, reply) = start_reply(&mut r, start_key(1, 2, 2), 11);
        let (applied, proof) = r.confirm_with_proof(plan.id(), ack).unwrap();
        assert_eq!(applied.effect, Effect::AbortOwner(epoch(1)));
        assert!(proof.is_none());
        assert_eq!(r.records_for_test().len(), 1);
        for (reply, proof) in [(reply, proof.as_ref()), (old_reply, old_proof.as_ref())] {
            assert_eq!(
                r.finish_start_reply(permit(1, Operation::Start), reply, proof),
                Err(Error::Unavailable)
            );
        }
        assert!(matches!(
            r.confirm_with_proof(plan.id(), Commit::Confirmed),
            Err(Error::Unavailable)
        ));
    }
}

#[test]
fn start_reply_rejects_missing_or_unrelated_confirmed_plan() {
    let mut r = ready(2);
    let first = submit(&mut r, start_key(1, 1, 1));
    let (_, wrong_proof) = r.confirm_with_proof(first.id(), Commit::Confirmed).unwrap();
    let req = start_key(1, 2, 2);
    let (plan, wrong) = start_reply(&mut r, req, 10);
    let missing = join_reply(&mut r, req, plan.id());
    let rightful = join_reply(&mut r, req, plan.id());
    let (_, proof) = r.confirm_with_proof(plan.id(), Commit::Confirmed).unwrap();

    assert_eq!(
        r.finish_start_reply(permit(1, Operation::Start), wrong, wrong_proof.as_ref()),
        Err(Error::StalePlan)
    );
    assert_eq!(
        r.finish_start_reply(permit(1, Operation::Start), missing, None),
        Err(Error::StalePlan)
    );
    assert_eq!(
        r.finish_start_reply(permit(1, Operation::Start), rightful, proof.as_ref()),
        r.status_json(permit(1, Operation::Status), id(2))
    );
}

#[test]
fn start_reply_for_existing_receipt_needs_no_new_write_and_is_owner_bound() {
    let req = start_key(1, 1, 1);
    let mut r = ready(1);
    begin(&mut r, req);
    let mut other = Recovery::prepare(
        epoch(2),
        Vec::new(),
        1,
        t(1),
        PriorOwnerWork::VerifiedQuiescent,
    )
    .unwrap()
    .confirm(Commit::Confirmed)
    .unwrap();
    begin(&mut other, req);
    let existing = |r: &mut Registry| {
        let StartSubmission::Existing(reply) = r
            .start_for_reply(permit(1, Operation::Start), req, t(12))
            .unwrap()
        else {
            panic!()
        };
        reply
    };
    let foreign = existing(&mut r);
    assert_eq!(
        other.finish_start_reply(permit(1, Operation::Start), foreign, None),
        Err(Error::StalePlan)
    );
    let same_owner = existing(&mut r);
    assert_eq!(
        r.finish_start_reply(permit(1, Operation::Start), same_owner, None),
        r.status_json(permit(1, Operation::Status), id(1))
    );
}

#[test]
fn start_reply_for_existing_receipt_waits_for_committed_pruning() {
    let mut r = ready(2);
    let expired = begin(&mut r, start_key(1, 1, 1));
    let plan = write(
        r.advance(expired, Event::InitialGrant(false), t(20))
            .unwrap(),
    );
    applied(&mut r, plan);
    let req = start_key(1, 2, 2);
    begin(&mut r, req);
    let now = 21 + RETENTION_MS;
    let StartSubmission::Write { plan, reply } = r
        .start_for_reply(permit(1, Operation::Start), req, t(now))
        .unwrap()
    else {
        panic!()
    };
    assert!(matches!(
        plan.changes(),
        [Change::Remove { before }] if before.id() == id(1)
    ));
    assert_eq!(
        r.status(permit(1, Operation::Status), id(2)),
        Err(Error::WritePending)
    );
    let (applied, proof) = r.confirm_with_proof(plan.id(), Commit::Confirmed).unwrap();
    assert_eq!(applied.effect, Effect::None);
    assert_eq!(
        r.finish_start_reply(permit(1, Operation::Start), reply, proof.as_ref()),
        r.status_json(permit(1, Operation::Status), id(2))
    );
}

#[test]
fn start_reply_cannot_rebind_after_prune_and_exact_identity_reuse() {
    let mut r = ready(2);
    let earlier = begin(&mut r, start_key(1, 2, 2));
    let done = write(
        r.advance(earlier, Event::InitialGrant(false), t(20))
            .unwrap(),
    );
    applied(&mut r, done);

    let req = start_key(1, 1, 1);
    let (plan, original) = start_reply(&mut r, req, 30);
    let (committed, proof) = r.confirm_with_proof(plan.id(), Commit::Confirmed).unwrap();
    let Effect::CheckRunGrant(old_work) = committed.effect else {
        panic!()
    };
    let expect = r.status_json(permit(1, Operation::Status), id(1)).unwrap();
    let original_row = r
        .records_for_test()
        .into_iter()
        .find(|row| row.key() == req.key)
        .unwrap();
    let StartSubmission::Existing(existing) = r
        .start_for_reply(permit(1, Operation::Start), req, t(31))
        .unwrap()
    else {
        panic!()
    };
    let (prune_only, prune_reply) = start_reply(&mut r, req, RETENTION_MS + 21);
    assert!(matches!(
        prune_only.changes(),
        [Change::Remove { before }] if before.id() == id(2)
    ));
    let (committed, prune_proof) = r
        .confirm_with_proof(prune_only.id(), Commit::Confirmed)
        .unwrap();
    assert_eq!(committed.effect, Effect::None);

    let done = write(
        r.advance(old_work, Event::InitialGrant(false), t(40))
            .unwrap(),
    );
    applied(&mut r, done);
    let (prune, _) = start_reply(&mut r, start_key(1, 3, 3), RETENTION_MS + 41);
    assert!(
        prune
            .changes()
            .iter()
            .any(|change| matches!(change, Change::Remove { before } if before.id() == id(1)))
    );
    applied(&mut r, prune);
    assert_eq!(
        r.status(permit(1, Operation::Status), id(1)),
        Err(Error::NotFound)
    );

    // The wall clock moves back. The replacement has exactly the same
    // persisted row, public UUID, keys, and timestamps as the original.
    let (replacement, fresh_reply) = start_reply(&mut r, req, 30);
    let (committed, fresh_proof) = r
        .confirm_with_proof(replacement.id(), Commit::Confirmed)
        .unwrap();
    let Effect::CheckRunGrant(new_work) = committed.effect else {
        panic!()
    };
    assert_ne!(old_work, new_work);
    let replacement_row = r
        .records_for_test()
        .into_iter()
        .find(|row| row.key() == req.key)
        .unwrap();
    assert_eq!(original_row, replacement_row);
    for (reply, proof) in [
        (original, proof.as_ref()),
        (existing, None),
        (prune_reply, prune_proof.as_ref()),
    ] {
        assert_eq!(
            r.finish_start_reply(permit(1, Operation::Start), reply, proof),
            Err(Error::StalePlan)
        );
    }
    assert_eq!(
        r.finish_start_reply(
            permit(1, Operation::Start),
            fresh_reply,
            fresh_proof.as_ref()
        )
        .unwrap(),
        expect
    );
}

#[test]
fn start_reply_rejects_other_owner_proof_and_stops_at_owner_stop() {
    let mut r = ready(1);
    let req = start_key(1, 1, 1);
    let (plan, wrong_proof) = start_reply(&mut r, req, 10);
    let stopping = join_reply(&mut r, req, plan.id());
    let sealed = join_reply(&mut r, req, plan.id());
    let mut other = Recovery::prepare(
        epoch(2),
        Vec::new(),
        1,
        t(1),
        PriorOwnerWork::VerifiedQuiescent,
    )
    .unwrap()
    .confirm(Commit::Confirmed)
    .unwrap();
    let foreign_plan = submit(&mut other, req);
    let (_, foreign_proof) = other
        .confirm_with_proof(foreign_plan.id(), Commit::Confirmed)
        .unwrap();
    let (_, proof) = r.confirm_with_proof(plan.id(), Commit::Confirmed).unwrap();
    assert_eq!(
        r.finish_start_reply(
            permit(1, Operation::Start),
            wrong_proof,
            foreign_proof.as_ref()
        ),
        Err(Error::StalePlan)
    );
    let stop = write(r.stop_owner(t(15)).unwrap());
    assert!(matches!(
        applied(&mut r, stop).effect,
        Effect::OwnerStopping { .. }
    ));
    assert_eq!(
        r.finish_start_reply(permit(1, Operation::Start), stopping, proof.as_ref()),
        Err(Error::Unavailable)
    );
    r.seal().unwrap();
    assert_eq!(
        r.finish_start_reply(permit(1, Operation::Start), sealed, proof.as_ref()),
        Err(Error::Unavailable)
    );
}

fn cancel_reply_plan(r: &mut Registry, id: JobId, now: u64) -> (Plan, CancelReply) {
    let CancelSubmission::Write { plan, reply } = r
        .cancel_for_reply(permit(1, Operation::Cancel), id, t(now))
        .unwrap()
    else {
        panic!()
    };
    (plan, reply)
}

fn existing_cancel_reply(r: &mut Registry, id: JobId, now: u64) -> CancelReply {
    let CancelSubmission::Existing(reply) = r
        .cancel_for_reply(permit(1, Operation::Cancel), id, t(now))
        .unwrap()
    else {
        panic!()
    };
    reply
}

#[test]
fn cancel_reply_preserves_cancelling_until_native_settlement() {
    let mut r = ready(1);
    let runner = run(&mut r);
    let (plan, reply) = cancel_reply_plan(&mut r, id(1), 40);
    assert!(matches!(
        r.cancel_for_reply(permit(1, Operation::Cancel), id(1), t(41)),
        Err(Error::WritePending)
    ));
    assert_eq!(
        r.status(permit(1, Operation::Status), id(1)),
        Err(Error::WritePending)
    );
    let (outcome, proof) = r.confirm_with_proof(plan.id(), Commit::Confirmed).unwrap();
    assert_eq!(outcome.effect, Effect::AbortRunner(runner));
    assert!(matches!(
        r.confirm_with_proof(plan.id(), Commit::Confirmed),
        Err(Error::StalePlan)
    ));
    let cancelling = r
        .finish_cancel_reply(permit(1, Operation::Cancel), reply, proof.as_ref())
        .unwrap();
    assert_eq!(
        cancelling,
        concat!(
            r#"{"job_id":"01010101-0101-0101-0101-010101010101","state":"cancelling","#,
            r#""exit_code":null,"created_at":10,"updated_at":40,"retained_until":null}"#
        )
    );
    let duplicate = existing_cancel_reply(&mut r, id(1), 41);
    let done = write(r.advance(runner, settled(0, false), t(42)).unwrap());
    assert_eq!(applied(&mut r, done).effect, Effect::None);
    assert_eq!(view(&r, 1).state, WireState::Succeeded);
    assert_eq!(
        r.finish_cancel_reply(permit(1, Operation::Cancel), duplicate, None)
            .unwrap(),
        cancelling
    );
}

#[test]
fn cancel_reply_before_runner_claim_has_one_local_abort_and_no_launch() {
    let mut r = ready(1);
    let work = begin(&mut r, start_key(1, 1, 1));
    await_approval(&mut r, work);
    let ready = write(
        r.advance(
            work,
            Event::Approval {
                affirmed: true,
                current_grant: true,
            },
            t(30),
        )
        .unwrap(),
    );
    assert_eq!(applied(&mut r, ready).effect, Effect::RunnerReady(work));
    let (plan, reply) = cancel_reply_plan(&mut r, id(1), 31);
    assert_eq!(
        r.claim_runner(permit(1, Operation::Run), work, t(31)),
        Err(Error::WritePending)
    );
    let (applied, proof) = r.confirm_with_proof(plan.id(), Commit::Confirmed).unwrap();
    assert_eq!(applied.effect, Effect::AbortLocal(work));
    assert_eq!(
        r.claim_runner(permit(1, Operation::Run), work, t(32)),
        Ok(DispatchClaim::Ignored)
    );
    let cancelled = r
        .finish_cancel_reply(permit(1, Operation::Cancel), reply, proof.as_ref())
        .unwrap();
    assert!(cancelled.contains(r#""state":"cancelled","exit_code":null"#));
    assert_eq!(
        cancelled,
        r.status_json(permit(1, Operation::Status), id(1)).unwrap()
    );
}

#[test]
fn cancel_reply_checks_fresh_cancel_grant_and_scoped_lookup() {
    for access in [
        Access::new(s(1), Operation::Cancel, false),
        permit(2, Operation::Cancel),
        permit(1, Operation::Status),
    ] {
        let mut r = ready(1);
        let work = begin(&mut r, start_key(1, 1, 1));
        assert!(matches!(
            r.cancel_for_reply(permit(2, Operation::Cancel), id(1), t(11)),
            Err(Error::NotFound)
        ));
        assert!(matches!(
            r.cancel_for_reply(permit(1, Operation::Start), id(1), t(11)),
            Err(Error::Denied)
        ));
        let (plan, reply) = cancel_reply_plan(&mut r, id(1), 12);
        let (applied, proof) = r.confirm_with_proof(plan.id(), Commit::Confirmed).unwrap();
        assert_eq!(applied.effect, Effect::AbortLocal(work));
        assert_eq!(
            r.finish_cancel_reply(access, reply, proof.as_ref()),
            Err(Error::Denied)
        );
    }
}

#[test]
fn cancel_reply_rejects_pending_missing_and_unrelated_plan_proofs() {
    let mut r = ready(2);
    for (job, missing) in [(1, false), (2, true)] {
        let start = submit(&mut r, start_key(1, job, job));
        let (_, start_proof) = r.confirm_with_proof(start.id(), Commit::Confirmed).unwrap();
        let (plan, reply) = cancel_reply_plan(&mut r, id(job), 12);
        let (applied, _) = r.confirm_with_proof(plan.id(), Commit::Confirmed).unwrap();
        assert!(matches!(applied.effect, Effect::AbortLocal(_)));
        let wrong = if missing { None } else { start_proof.as_ref() };
        assert_eq!(
            r.finish_cancel_reply(permit(1, Operation::Cancel), reply, wrong),
            Err(Error::StalePlan)
        );
    }
    let mut r = ready(1);
    begin(&mut r, start_key(1, 1, 1));
    let (plan, early) = cancel_reply_plan(&mut r, id(1), 12);
    assert_eq!(
        r.finish_cancel_reply(permit(1, Operation::Cancel), early, None),
        Err(Error::WritePending)
    );
    assert!(matches!(
        applied(&mut r, plan).effect,
        Effect::AbortLocal(_)
    ));
}

#[test]
fn terminal_cancel_reply_keeps_the_real_exit_without_a_write() {
    let mut r = ready(1);
    let runner = run(&mut r);
    let done = write(r.advance(runner, settled(-9, false), t(43)).unwrap());
    assert_eq!(applied(&mut r, done).effect, Effect::None);
    let terminal = view(&r, 1);
    let reply = existing_cancel_reply(&mut r, id(1), 44);
    assert_eq!(view(&r, 1), terminal);
    assert_eq!(
        r.finish_cancel_reply(permit(1, Operation::Cancel), reply, None)
            .unwrap(),
        concat!(
            r#"{"job_id":"01010101-0101-0101-0101-010101010101","state":"failed","#,
            r#""exit_code":-9,"created_at":10,"updated_at":43,"retained_until":604800043}"#
        )
    );
}

#[test]
fn cancel_reply_withholds_rejected_or_unknown_cancellation() {
    for ack in [Commit::Rejected, Commit::Unknown] {
        let mut r = ready(1);
        let _runner = run(&mut r);
        let (plan, reply) = cancel_reply_plan(&mut r, id(1), 45);
        let (applied, proof) = r.confirm_with_proof(plan.id(), ack).unwrap();
        assert_eq!(applied.effect, Effect::AbortOwner(epoch(1)));
        assert!(proof.is_none());
        assert_eq!(
            r.finish_cancel_reply(permit(1, Operation::Cancel), reply, proof.as_ref()),
            Err(Error::Unavailable)
        );
        assert!(matches!(
            r.confirm_with_proof(plan.id(), Commit::Confirmed),
            Err(Error::Unavailable)
        ));
    }
}

#[test]
fn cancel_replies_cannot_target_a_reinserted_receipt_with_the_same_row() {
    let mut r = ready(2);
    let req = start_key(1, 1, 1);
    begin(&mut r, req);
    let (plan, planned) = cancel_reply_plan(&mut r, id(1), 20);
    let (_, proof) = r.confirm_with_proof(plan.id(), Commit::Confirmed).unwrap();
    let existing = existing_cancel_reply(&mut r, id(1), 21);
    let original = r.records_for_test()[0];

    let prune = write(
        r.start(
            permit(1, Operation::Start),
            start_key(1, 2, 2),
            t(RETENTION_MS + 21),
        )
        .unwrap(),
    );
    assert!(
        prune
            .changes()
            .iter()
            .any(|change| matches!(change, Change::Remove { before } if *before == original))
    );
    applied(&mut r, prune);
    assert_eq!(
        r.status(permit(1, Operation::Status), id(1)),
        Err(Error::NotFound)
    );
    begin(&mut r, req);
    let (replacement, fresh) = cancel_reply_plan(&mut r, id(1), 20);
    let (_, fresh_proof) = r
        .confirm_with_proof(replacement.id(), Commit::Confirmed)
        .unwrap();
    let replacement = r
        .records_for_test()
        .into_iter()
        .find(|row| row.key() == req.key)
        .unwrap();
    assert_eq!(replacement, original);

    for (stale, proof) in [(planned, proof.as_ref()), (existing, None)] {
        assert_eq!(
            r.finish_cancel_reply(permit(1, Operation::Cancel), stale, proof),
            Err(Error::StalePlan)
        );
    }
    assert_eq!(
        r.finish_cancel_reply(permit(1, Operation::Cancel), fresh, fresh_proof.as_ref()),
        r.status_json(permit(1, Operation::Status), id(1))
    );
}
