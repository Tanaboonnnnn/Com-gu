use comgu_cua_private_init_contract::{ExpectedInit, InitError, MAX_INIT_BYTES};
use serde_json::{Value, json};
use std::io::{BufReader, Cursor, Read};

const GENERATED: &str = "f07a66be-8a06-4b4a-a61d-1f362cd187a3";
const HOST: &str = "dev.comgu.cua.fixture";
const OWNED_PID: u32 = 2418;

fn ready() -> Value {
    json!({
        "protocol_version": 1, "request_id": 0, "generation": GENERATED,
        "ok": true, "completion": "completed", "result": {
            "ready": true, "pid": OWNED_PID, "host_bundle_id": HOST, "metadata": {
                "driver_version": "0.82.1", "contract_version": "0.9.0",
                "tools_list_schema_version": "1", "capability_version": "1",
                "mcp_protocol_version": "2025-06-18", "pid": OWNED_PID,
                "embedded": true, "host_bundle_id": null
            }
        }
    })
}
fn line(message: &Value) -> Vec<u8> {
    let mut payload = serde_json::to_vec(message).unwrap();
    payload.push(b'\n');
    payload
}
fn expect() -> ExpectedInit<'static> {
    ExpectedInit::from_owned_child(OWNED_PID, GENERATED, HOST).unwrap()
}
fn read(value: &Value) -> Result<(), InitError> {
    expect()
        .read_once(&mut Cursor::new(line(value)))
        .map(|_| ())
}
fn validate_edit(path: &str, value: Value, expected: InitError) {
    let mut wire = ready();
    *wire.pointer_mut(path).unwrap() = value;
    assert_eq!(read(&wire), Err(expected), "{path}");
}

#[test]
fn exact_pinned_owner_identity_matches() {
    assert!(read(&ready()).is_ok());
}
#[test]
fn never_assumes_pid_or_host_and_never_uses_child_pid_as_owner() {
    for path in ["/result/pid", "/result/metadata/pid"] {
        validate_edit(path, json!(OWNED_PID + 1), InitError::Binding);
        validate_edit(path, json!(0), InitError::Binding);
    }
    validate_edit(
        "/result/host_bundle_id",
        json!("dev.other.fixture"),
        InitError::Binding,
    );
    validate_edit(
        "/generation",
        json!("f07a66be-8a06-4b4a-a61d-1f362cd187a2"),
        InitError::Binding,
    );
    validate_edit("/request_id", json!(1), InitError::Binding);
}
#[test]
fn pinned_wire_and_contract_versions_or_fail_closed() {
    validate_edit("/protocol_version", json!(2), InitError::Contract);
    for key in [
        "driver_version",
        "contract_version",
        "tools_list_schema_version",
        "capability_version",
        "mcp_protocol_version",
    ] {
        validate_edit(
            &format!("/result/metadata/{key}"),
            json!("unknown"),
            InitError::Contract,
        );
    }
    validate_edit(
        "/result/metadata/embedded",
        json!(false),
        InitError::Contract,
    );
    // The upstream nested ABI field is always null, unlike the outer host echo.
    validate_edit(
        "/result/metadata/host_bundle_id",
        json!(HOST),
        InitError::Shape,
    );
}
#[test]
fn failure_or_unsolicited_reply_cannot_become_ready() {
    validate_edit("/ok", json!(false), InitError::Shape);
    validate_edit("/completion", json!("unknown"), InitError::Shape);
    validate_edit("/result/ready", json!(false), InitError::Shape);
    let mut missing = ready();
    missing["result"].as_object_mut().unwrap().remove("pid");
    assert_eq!(read(&missing), Err(InitError::Shape));
    let mut extra = ready();
    extra["error"] = json!("fixture text is never exported");
    assert_eq!(read(&extra), Err(InitError::Shape));
}
#[test]
fn missing_and_duplicate_contract_fields_refused() {
    let mut missing = ready();
    missing["result"]["metadata"]
        .as_object_mut()
        .unwrap()
        .remove("host_bundle_id");
    assert_eq!(read(&missing), Err(InitError::Shape));
    let mut bytes = line(&ready());
    bytes.splice(1..1, b"\"ok\":true,".iter().copied());
    assert_eq!(
        expect().read_once(&mut Cursor::new(bytes)),
        Err(InitError::Shape)
    );
}
#[test]
fn cap_fragment_and_no_line_ending() {
    let mut over = Cursor::new(vec![b'x'; MAX_INIT_BYTES * 5]);
    assert_eq!(expect().read_once(&mut over), Err(InitError::Frame));
    assert_eq!(over.position(), (MAX_INIT_BYTES + 1) as u64);
    let mut truncated = line(&ready());
    truncated.pop();
    assert_eq!(
        expect().read_once(&mut Cursor::new(truncated)),
        Err(InitError::Frame)
    );
    let mut fragment = BufReader::with_capacity(7, Cursor::new(line(&ready())));
    assert!(expect().read_once(&mut fragment).is_ok());
}
#[test]
fn consumes_a_single_frame_and_preserves_suffix() {
    let mut bytes = line(&ready());
    bytes.extend_from_slice(b"next-not-read\n");
    let mut buf = Cursor::new(bytes);
    assert!(expect().read_once(&mut buf).is_ok());
    let mut next = Vec::new();
    buf.read_to_end(&mut next).unwrap();
    assert_eq!(next, b"next-not-read\n");
}
#[test]
fn caller_must_provide_an_owned_pid_valid_wire_generation_and_host_label() {
    for (pid, generation, host) in [
        (0, GENERATED, HOST),
        (OWNED_PID, "not-a-generation", HOST),
        (OWNED_PID, GENERATED, ""),
        (OWNED_PID, GENERATED, "untrusted host"),
    ] {
        assert!(matches!(
            ExpectedInit::from_owned_child(pid, generation, host),
            Err(InitError::OwnerEvidence)
        ));
    }
}

// Same field values, but in Serde derive's undesired positional representation.
// These cases use only in-memory inert fixtures, never a worker/transport.
fn positional(object: &Value, fields: &[&str]) -> Value {
    Value::Array(fields.iter().map(|&field| object[field].clone()).collect())
}

#[test]
fn positional_envelope_is_not_the_pinned_map() {
    let wire = ready();
    let positional = positional(
        &wire,
        &[
            "protocol_version",
            "request_id",
            "generation",
            "ok",
            "completion",
            "result",
        ],
    );
    assert_eq!(read(&positional), Err(InitError::Shape));
}

#[test]
fn positional_result_is_not_the_pinned_map() {
    let mut wire = ready();
    wire["result"] = positional(
        &wire["result"],
        &["ready", "pid", "host_bundle_id", "metadata"],
    );
    assert_eq!(read(&wire), Err(InitError::Shape));
}

#[test]
fn positional_metadata_is_not_the_pinned_map() {
    let mut wire = ready();
    wire["result"]["metadata"] = positional(
        &wire["result"]["metadata"],
        &[
            "driver_version",
            "contract_version",
            "tools_list_schema_version",
            "capability_version",
            "mcp_protocol_version",
            "pid",
            "embedded",
            "host_bundle_id",
        ],
    );
    assert_eq!(read(&wire), Err(InitError::Shape));
}

#[test]
fn escaped_duplicate_keys_and_unknown_nested_fields_stay_rejected() {
    let encoded = serde_json::to_string(&ready()).unwrap();
    for (original, replacement) in [
        (r#""ok":true"#, r#""\u006fk":true,"ok":true"#),
        (r#""ready":true"#, r#""r\u0065ady":true,"ready":true"#),
        (
            r#""embedded":true"#,
            r#""\u0065mbedded":true,"embedded":true"#,
        ),
    ] {
        let duplicate = encoded.replacen(original, replacement, 1);
        assert_ne!(duplicate, encoded);
        let input = format!("{duplicate}\n");
        assert_eq!(
            expect().read_once(&mut Cursor::new(input)),
            Err(InitError::Shape)
        );
    }
    for path in ["/result", "/result/metadata"] {
        let mut wire = ready();
        wire.pointer_mut(path)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert("unexpected".into(), json!(true));
        assert_eq!(read(&wire), Err(InitError::Shape));
    }
}
