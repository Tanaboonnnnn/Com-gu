# Local-control request framing

This is a pure Rust intake predicate for one bounded newline-delimited request.
It has no listener, credential-file reader, process access, authorization to
perform any action, acknowledgement encoder, or network. Treatment of the 64
hex characters, case-sensitive exact challenge, and intended method names follows
the pinned [v4 local control source](https://github.com/Tanaboonnnnn/Com-gu/blob/11bcbf23d30b2332483e78bbcd29b3be6cebdbb6/src/main/runtime/control.ts).

A future local listener must supply a challenge from a verified private v5
profile and current owner generation, never a value chosen by the requester.
Challenge and method types are not permissions. Validate current OS peer,
allowed operation and applicable scopes; explicitly bound concurrent sockets,
read/write absolute deadlines and shutdown drain. Return at most one reply
and close, even if the buffered input contains another line. Do not handle
retries of effects with an unknown outcome by replaying the call.

Duplicate known fields and non-objects fail closed. Byte limits apply to the
first frame including LF, independent of the transport's chunk sizes. Internal
generic denial is not a promise about the legacy response's error strings or
envelope; these require separate wire tests. Credential provenance, native
listener, connection lifetime and provider integration are NOT_RUN.

Uses patched serde_json and the established constant-time helper subtle.
See [subtle's third-party notice](../comgu-mcp-admission/THIRD_PARTY_NOTICES.txt).
