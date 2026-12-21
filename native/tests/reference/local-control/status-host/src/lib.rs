#![forbid(unsafe_code)]

//! Historical reference path. The one lifecycle implementation now lives in
//! the native workspace; do not add another worker or ownership layer here.
pub use comgu_runtime_owner::{
    DrainingStatusHost, Health, HostError, LeaseState, MAX_CAPACITY, MAX_HEALTH_WAIT,
    MailboxCapacity, StatusHost, StatusTicket, StorageState,
};
