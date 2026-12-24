use std::sync::{Arc, Mutex};

use comgu_provider_mocks::{
    DUMMY_ZROK_TOKEN, HttpServer, PROOF_PREFIX, RESERVED_NAME, Response, ZrokMock, http,
};
use comgu_tunnel::*;

const ROOT: &str = "comgu-root";
const LOCAL_URL: &str = "http://127.0.0.1:43829/mcp/core/secret-route-token";
const PROOF_TOKEN: &str = "abcdefghijklmnopqrstuvwxyz012345";
const PROOF_RESPONSE: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopq";
const ORIGIN: &str = "https://tan-comgu-mcp.shares.zrok.io";

fn client(mock: &ZrokMock) -> ZrokApiClient {
    ZrokApiClient::new(&mock.base_url(), DUMMY_ZROK_TOKEN).unwrap()
}

#[test]
fn zrok_reserve_share_stop_over_loopback_http() {
    let mock = ZrokMock::start().unwrap();
    assert!(mock.addr().ip().is_loopback());
    let client = client(&mock);
    assert!(!format!("{client:?}").contains(DUMMY_ZROK_TOKEN));
    let bad = ZrokApiClient::new(&mock.base_url(), "zrok_test_wrong").unwrap();
    assert_eq!(
        bad.reserve(RESERVED_NAME).err(),
        Some(ZrokApiError::Unauthorized)
    );
    let reservation = client.reserve(RESERVED_NAME).unwrap();
    assert_eq!(reservation.name(), RESERVED_NAME);
    assert_eq!(reservation.origin(), ORIGIN);
    assert!(!format!("{reservation:?}").contains("shares.zrok.io"));
    assert_eq!(
        client.reserve(RESERVED_NAME).err(),
        Some(ZrokApiError::Conflict)
    );
    let target = LoopbackTarget::parse(LOCAL_URL).unwrap();
    let share = client.share(RESERVED_NAME, &target).unwrap();
    assert_eq!(share.name(), RESERVED_NAME);
    assert_eq!(share.origin(), ORIGIN);
    assert!(share.token().starts_with("shr_test_"));
    let share_debug = format!("{share:?}");
    assert!(!share_debug.contains(share.token()));
    assert!(!share_debug.contains("shares.zrok.io"));
    let requests = mock.requests();
    assert!(requests.iter().any(|line| line == "POST /v2/reserve"));
    assert!(requests.iter().any(|line| line == "POST /v2/share"));
    assert!(
        !requests
            .iter()
            .any(|line| line.contains("secret-route-token"))
    );
    assert!(!requests.iter().any(|line| line.contains(DUMMY_ZROK_TOKEN)));
    assert_eq!(client.share_state(share.token()).unwrap(), "active");
    client.stop(share.token()).unwrap();
    assert_eq!(client.share_state(share.token()).unwrap(), "stopped");
    assert_eq!(mock.share_state(share.token()), Some("stopped".to_owned()));
    client.release(RESERVED_NAME).unwrap();
    assert!(mock.reservations().is_empty());
    assert_eq!(
        client.release(RESERVED_NAME).err(),
        Some(ZrokApiError::NotFound)
    );
    assert_eq!(
        client.reserve("Bad Name").err(),
        Some(ZrokApiError::InvalidName)
    );
    assert_eq!(
        ZrokApiClient::new("https://api.zrok.io", DUMMY_ZROK_TOKEN).err(),
        Some(ZrokApiError::InvalidEndpoint)
    );
    assert_eq!(
        ZrokApiClient::new(&mock.base_url(), "").err(),
        Some(ZrokApiError::InvalidToken)
    );
}

#[test]
fn zrok_token_proof_gate_over_loopback_http() {
    let mock = ZrokMock::start().unwrap();
    let client = client(&mock);
    let reservation = client.reserve(RESERVED_NAME).unwrap();
    let origin = reservation.origin().to_owned();
    let proof_path = format!("{PROOF_PREFIX}{PROOF_TOKEN}");
    let proof = ZrokProof::new(&origin, &proof_path, PROOF_RESPONSE).unwrap();
    assert!(!format!("{proof:?}").contains(&origin));
    assert!(!format!("{proof:?}").contains(PROOF_RESPONSE));
    let saved = ZrokSavedRoute::parse(&origin, ROOT).unwrap();
    assert_eq!(saved.canonical_issuer(), origin);
    assert_eq!(saved.selected_root(), ROOT);
    let admission = Arc::new(Mutex::new(ZrokAdmission::new(&origin).unwrap()));
    assert!(!admission.lock().unwrap().ready());
    admission
        .lock()
        .unwrap()
        .begin_proof(&proof_path, PROOF_RESPONSE)
        .unwrap();
    let gate = Arc::clone(&admission);
    let server = HttpServer::tcp(move |request| {
        let mut admission = gate.lock().unwrap();
        let decision = admission.serve(&ZrokRequest {
            method: &request.method,
            path: &request.path,
            has_authorization: request.header("authorization").is_some(),
            has_cookie: request.header("cookie").is_some(),
            has_origin: request.header("origin").is_some(),
        });
        match decision {
            ZrokServeDecision::ChallengeServed { response } => Response::text(200, response),
            ZrokServeDecision::Forward => Response::text(200, "forwarded"),
            ZrokServeDecision::NotFound => Response::text(404, "not found"),
        }
    })
    .unwrap();
    verify_zrok_proof_loopback(&server.base_url(), &proof).unwrap();
    mock.set_proof_interstitial(&proof_path);
    assert_eq!(
        verify_zrok_proof_loopback(&mock.base_url(), &proof),
        Err(ZrokProofError::Interstitial)
    );
    mock.set_proof(&proof_path, PROOF_RESPONSE);
    verify_zrok_proof_loopback(&mock.base_url(), &proof).unwrap();
    let wrong = ZrokProof::new(&origin, &proof_path, &"A".repeat(43)).unwrap();
    assert_eq!(
        verify_zrok_proof_loopback(&mock.base_url(), &wrong),
        Err(ZrokProofError::WrongTarget)
    );
    let unknown = http::request(&server.base_url(), "GET", "/unknown", &[], None).unwrap();
    assert_eq!(unknown.status, 404);
    admission.lock().unwrap().complete_proof(true).unwrap();
    assert!(admission.lock().unwrap().ready());
    let forwarded = http::request(&server.base_url(), "GET", "/mcp", &[], None).unwrap();
    assert_eq!(forwarded.status, 200);
    assert_eq!(forwarded.body, b"forwarded");
    let proof_again = http::request(&server.base_url(), "GET", &proof_path, &[], None).unwrap();
    assert_eq!(proof_again.status, 404);
    let fresh = ZrokAdmission::new(&origin).unwrap();
    assert!(!fresh.ready());
    assert_eq!(
        ZrokAdmission::new("https://node.fixture.ts.net/comgu").err(),
        Some(ZrokAdmissionError::InvalidIssuer)
    );
}

#[test]
fn zrok_stop_intent_and_stale_or_copied_evidence_never_consent() {
    let saved = ZrokSavedRoute::parse(ORIGIN, ROOT).unwrap();
    let route_identity = "a".repeat(64);
    let scope_digest = "b".repeat(64);
    let record = ZrokResumeRecord::parse(ORIGIN, ROOT, &route_identity, &scope_digest, 3).unwrap();
    let live_scope = ZrokScope {
        revision: 7,
        capabilities: 3,
    };
    let route = saved.as_route(7);
    let active = ZrokIntent::Active {
        route,
        scope: live_scope,
    };
    let proof = ProofObservation::OwnerObserved {
        route,
        scope: live_scope,
        listener_generation: 7,
    };
    assert_eq!(
        classify_zrok_resume(
            Some(saved.as_route(7)),
            active,
            live_scope,
            PairObservation::OwnerConfirmsExactRetainedPair,
            Some(7),
            proof,
        ),
        ZrokStatus::OwnerReportsVerifiedCurrent
    );
    assert_eq!(
        classify_zrok_resume(
            Some(saved.as_route(7)),
            ZrokIntent::Stopped,
            live_scope,
            PairObservation::OwnerConfirmsExactRetainedPair,
            Some(7),
            proof,
        ),
        ZrokStatus::Stopped
    );
    let stopped = ZrokResumeIntent::parse_json(br#"{"schema":1,"active":false}"#).unwrap();
    assert_eq!(stopped, ZrokResumeIntent::Stopped);
    let active_json = format!(
        r#"{{"schema":1,"active":true,"issuer":"{ORIGIN}","selectedRoot":"{ROOT}","routeIdentity":"{route_identity}","scope":"{scope_digest}","capabilities":3}}"#
    );
    let parsed = ZrokResumeIntent::parse_json(active_json.as_bytes()).unwrap();
    assert!(matches!(parsed, ZrokResumeIntent::Active(_)));
    assert_eq!(
        classify_zrok_resume(
            Some(saved.as_route(7)),
            ZrokIntent::Active {
                route: saved.as_route(8),
                scope: live_scope,
            },
            live_scope,
            PairObservation::OwnerConfirmsExactRetainedPair,
            Some(7),
            proof,
        ),
        ZrokStatus::StaleIntent
    );
    assert_eq!(
        classify_zrok_resume(
            Some(saved.as_route(7)),
            ZrokIntent::Active {
                route,
                scope: ZrokScope {
                    revision: 6,
                    capabilities: 3,
                },
            },
            live_scope,
            PairObservation::OwnerConfirmsExactRetainedPair,
            Some(7),
            proof,
        ),
        ZrokStatus::StaleIntent
    );
    assert_eq!(
        classify_zrok_resume(
            Some(saved.as_route(7)),
            ZrokIntent::Active {
                route,
                scope: ZrokScope {
                    revision: 7,
                    capabilities: 1,
                },
            },
            live_scope,
            PairObservation::OwnerConfirmsExactRetainedPair,
            Some(7),
            proof,
        ),
        ZrokStatus::StaleIntent
    );
    assert_eq!(
        classify_zrok_resume(
            Some(saved.as_route(7)),
            ZrokIntent::UnavailableOrLegacy,
            live_scope,
            PairObservation::OwnerConfirmsExactRetainedPair,
            Some(7),
            proof,
        ),
        ZrokStatus::NeedsVerification
    );
    assert_eq!(
        classify_zrok_resume(
            Some(saved.as_route(7)),
            active,
            live_scope,
            PairObservation::OwnerConfirmsExactRetainedPair,
            Some(8),
            proof,
        ),
        ZrokStatus::NeedsVerification
    );
    assert_eq!(
        classify_zrok_resume(
            Some(saved.as_route(7)),
            active,
            live_scope,
            PairObservation::NotResumable,
            Some(7),
            proof,
        ),
        ZrokStatus::NeedsVerification
    );
    let interstitial = ProofObservation::Interstitial {
        route,
        scope: live_scope,
        listener_generation: 7,
    };
    assert_eq!(
        classify_zrok_resume(
            Some(saved.as_route(7)),
            active,
            live_scope,
            PairObservation::OwnerConfirmsExactRetainedPair,
            Some(7),
            interstitial,
        ),
        ZrokStatus::NeedsManualReview
    );
    assert_eq!(
        classify_zrok_resume(
            Some(saved.as_route(7)),
            active,
            live_scope,
            PairObservation::OwnerConfirmsExactRetainedPair,
            Some(8),
            interstitial,
        ),
        ZrokStatus::NeedsVerification
    );
    assert_eq!(
        plan_zrok_stop(true, true),
        ZrokStopPlan {
            persist_stopped_intent: true,
            close_owner: true,
            clear_ready: true,
        }
    );
    assert_eq!(
        plan_zrok_stop(false, false),
        ZrokStopPlan {
            persist_stopped_intent: false,
            close_owner: false,
            clear_ready: false,
        }
    );
    let debug = format!("{record:?} {saved:?}");
    assert!(!debug.contains(ORIGIN));
    assert!(!debug.contains(&route_identity));
    assert!(!debug.contains(&scope_digest));
}

#[test]
fn zrok_stop_prevents_adopting_old_route() {
    let mock = ZrokMock::start().unwrap();
    let client = client(&mock);
    let reservation = client.reserve(RESERVED_NAME).unwrap();
    let origin = reservation.origin().to_owned();
    let target = LoopbackTarget::parse(LOCAL_URL).unwrap();
    let first = client.share(RESERVED_NAME, &target).unwrap();
    let saved = ZrokSavedRoute::parse(&origin, ROOT).unwrap();
    let old_route = saved.as_route(1);
    let old_scope = ZrokScope {
        revision: 1,
        capabilities: 3,
    };
    let old_proof = ProofObservation::OwnerObserved {
        route: old_route,
        scope: old_scope,
        listener_generation: 1,
    };
    assert_eq!(
        classify_zrok_resume(
            Some(old_route),
            ZrokIntent::Active {
                route: old_route,
                scope: old_scope,
            },
            old_scope,
            PairObservation::OwnerConfirmsExactRetainedPair,
            Some(1),
            old_proof,
        ),
        ZrokStatus::OwnerReportsVerifiedCurrent
    );
    let plan = plan_zrok_stop(true, true);
    assert!(plan.persist_stopped_intent && plan.close_owner && plan.clear_ready);
    client.stop(first.token()).unwrap();
    client.release(RESERVED_NAME).unwrap();
    let stopped = ZrokResumeIntent::parse_json(br#"{"schema":1,"active":false}"#).unwrap();
    assert_eq!(stopped, ZrokResumeIntent::Stopped);
    assert_eq!(
        classify_zrok_resume(
            Some(old_route),
            ZrokIntent::Stopped,
            old_scope,
            PairObservation::OwnerConfirmsExactRetainedPair,
            Some(1),
            old_proof,
        ),
        ZrokStatus::Stopped
    );
    let second_reservation = client.reserve(RESERVED_NAME).unwrap();
    assert_eq!(second_reservation.origin(), origin);
    let second = client.share(RESERVED_NAME, &target).unwrap();
    assert_ne!(second.token(), first.token());
    let new_scope = ZrokScope {
        revision: 2,
        capabilities: 3,
    };
    let new_route = saved.as_route(2);
    assert_eq!(
        classify_zrok_resume(
            Some(old_route),
            ZrokIntent::Active {
                route: new_route,
                scope: new_scope,
            },
            new_scope,
            PairObservation::OwnerConfirmsExactRetainedPair,
            Some(2),
            ProofObservation::OwnerObserved {
                route: new_route,
                scope: new_scope,
                listener_generation: 2,
            },
        ),
        ZrokStatus::StaleIntent
    );
    let mut admission = ZrokAdmission::new(&origin).unwrap();
    assert!(!admission.ready());
    assert_eq!(
        admission.complete_proof(true).err(),
        Some(ZrokAdmissionError::NoProofPending)
    );
    assert_eq!(
        admission.serve(&ZrokRequest {
            method: "GET",
            path: "/mcp",
            has_authorization: false,
            has_cookie: false,
            has_origin: false,
        }),
        ZrokServeDecision::NotFound
    );
}
