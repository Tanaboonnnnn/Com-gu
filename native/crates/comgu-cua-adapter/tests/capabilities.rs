mod common;

use std::sync::Arc;
use std::thread;
use std::time::Duration;

use comgu_cua_adapter::{
    Authorizer, CapabilitySet, CuaError, GrantTable, GuiRequest, Operation, Phase, Refusal,
};
use common::*;
use serde_json::json;

#[test]
fn capability_guard_refuses_before_start() {
    let dir = TestDir::new("cap-refuse");
    let grants = Arc::new(GrantTable::new(CapabilitySet::SCREEN));
    let cua = adapter(&dir, fast_config(), &[], allow_all(), Arc::clone(&grants));
    let error = cua
        .execute(GuiRequest::new(Operation::Control, json!({})))
        .unwrap_err();
    assert_eq!(
        error,
        CuaError::Refused(Refusal::MissingGrant(CapabilitySet::CONTROL))
    );
    assert_eq!(spawn_count(&dir), 0);
    assert_eq!(cua.phase().unwrap(), Phase::Stopped);
    let error = cua
        .execute(GuiRequest::new(Operation::ClipboardRead, json!({})))
        .unwrap_err();
    assert_eq!(
        error,
        CuaError::Refused(Refusal::MissingGrant(CapabilitySet::CLIPBOARD_READ))
    );
    assert_eq!(spawn_count(&dir), 0);
    cua.execute(GuiRequest::new(Operation::Observe, json!({})))
        .unwrap();
    assert_eq!(spawn_count(&dir), 1);
    assert!(cua.shutdown().is_ok());
}

#[test]
fn authorizer_denial_refuses_before_start() {
    let dir = TestDir::new("auth-deny");
    let authorizer: Arc<dyn Authorizer> = Arc::new(|request: &GuiRequest| {
        if request.operation == Operation::Control {
            Err(Refusal::Unauthorized)
        } else {
            Ok(())
        }
    });
    let cua = adapter(&dir, fast_config(), &[], authorizer, all_grants());
    let error = cua
        .execute(GuiRequest::new(Operation::Control, json!({})))
        .unwrap_err();
    assert_eq!(error, CuaError::Refused(Refusal::Unauthorized));
    assert_eq!(spawn_count(&dir), 0);
    cua.execute(GuiRequest::new(Operation::Observe, json!({})))
        .unwrap();
    assert_eq!(spawn_count(&dir), 1);
    assert!(cua.shutdown().is_ok());
}

#[test]
fn payload_bound_refuses_before_start() {
    let dir = TestDir::new("payload");
    let mut config = fast_config();
    config.max_payload_bytes = 64;
    let cua = adapter(&dir, config, &[], allow_all(), all_grants());
    let error = cua
        .execute(GuiRequest::new(
            Operation::Observe,
            json!({"text": "x".repeat(100)}),
        ))
        .unwrap_err();
    assert_eq!(
        error,
        CuaError::Refused(Refusal::PayloadTooLarge { limit: 64 })
    );
    assert_eq!(spawn_count(&dir), 0);
    assert!(cua.shutdown().is_ok());
}

#[test]
fn driver_capability_mismatch_refuses_at_dispatch_without_faulting_driver() {
    let dir = TestDir::new("driver-caps");
    let cua = adapter(
        &dir,
        fast_config(),
        &["--capabilities", "screen"],
        allow_all(),
        all_grants(),
    );
    let error = cua
        .execute(GuiRequest::new(Operation::Control, json!({})))
        .unwrap_err();
    assert_eq!(
        error,
        CuaError::Refused(Refusal::UnsupportedByDriver(CapabilitySet::CONTROL))
    );
    assert_eq!(spawn_count(&dir), 1);
    assert!(
        ops(&dir).is_empty(),
        "refused request must never reach the driver"
    );
    assert_eq!(cua.phase().unwrap(), Phase::Idle);
    let response = cua
        .execute(GuiRequest::new(Operation::Observe, json!({"ok": true})))
        .unwrap();
    assert_eq!(response.payload["op"], "observe");
    assert_eq!(spawn_count(&dir), 1);
    assert_eq!(ops(&dir), vec!["observe"]);
    assert!(cua.shutdown().is_ok());
}

#[test]
fn revoked_grant_is_rechecked_before_dispatch() {
    let dir = TestDir::new("revoke");
    let grants = all_grants();
    let cua = adapter(
        &dir,
        fast_config(),
        &["--startup-delay-ms", "1500"],
        allow_all(),
        Arc::clone(&grants),
    );
    let submitter = {
        let cua = cua.clone();
        thread::spawn(move || cua.execute(GuiRequest::new(Operation::Control, json!({"click": 1}))))
    };
    assert!(
        wait_until(Duration::from_secs(5), || spawn_count(&dir) == 1),
        "driver should start for the submitted request"
    );
    grants.revoke(CapabilitySet::CONTROL);
    let error = submitter.join().unwrap().unwrap_err();
    assert_eq!(
        error,
        CuaError::Refused(Refusal::MissingGrant(CapabilitySet::CONTROL))
    );
    assert_eq!(spawn_count(&dir), 1);
    assert!(
        ops(&dir).is_empty(),
        "revoked request must never reach the driver"
    );
    assert_eq!(cua.phase().unwrap(), Phase::Idle);
    grants.grant(CapabilitySet::CONTROL);
    let response = cua
        .execute(GuiRequest::new(Operation::Control, json!({"click": 2})))
        .unwrap();
    assert_eq!(response.payload["op"], "control");
    assert_eq!(spawn_count(&dir), 1);
    assert_eq!(ops(&dir), vec!["control"]);
    assert!(cua.shutdown().is_ok());
}
