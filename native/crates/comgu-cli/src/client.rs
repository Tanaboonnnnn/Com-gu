//! Authenticated local control client commands (`status`, `stop`).

use comgu_local_control::Method;
use comgu_local_control::status_client::StatusReply;
use comgu_local_control::token::read_token;
use comgu_local_control::transport::{self, RequestError};
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

const STATUS_JSON: &[u8] =
    b"{\"runtime\":\"running\",\"lease\":\"held\",\"storage\":\"not_opened\"}\n";
const STATUS_PLAIN: &[u8] = b"ComGu Core: running\nLease: held\nStorage: not_opened\n";
const STOP_REQUESTED: &[u8] = b"Stop requested.\n";

pub fn status(profile: &Path, json: bool) -> ExitCode {
    let admitted = match crate::profile::admit(profile) {
        Ok(admitted) => admitted,
        Err(()) => return fail("ComGu profile location refused."),
    };
    let token = match read_token(&admitted) {
        Ok(token) => token,
        Err(_) => return fail("ComGu control token refused."),
    };
    match transport::request(&admitted, token.as_str(), Method::Status) {
        Ok(StatusReply::LeaseHeldStorageNotOpened) => {
            write_stdout(if json { STATUS_JSON } else { STATUS_PLAIN })
        }
        Ok(StatusReply::Refused) => fail("ComGu Core refused the control request."),
        Err(RequestError::Connect) => fail("No ComGu Core owns this profile."),
        Err(RequestError::Exchange(_)) => fail("ComGu Core control exchange failed."),
    }
}

pub fn stop(profile: &Path) -> ExitCode {
    let admitted = match crate::profile::admit(profile) {
        Ok(admitted) => admitted,
        Err(()) => return fail("ComGu profile location refused."),
    };
    let token = match read_token(&admitted) {
        Ok(token) => token,
        Err(_) => return fail("ComGu control token refused."),
    };
    match transport::request(&admitted, token.as_str(), Method::Shutdown) {
        Ok(StatusReply::LeaseHeldStorageNotOpened) => write_stdout(STOP_REQUESTED),
        Ok(StatusReply::Refused) => fail("ComGu Core refused the control request."),
        Err(RequestError::Connect) => fail("No ComGu Core owns this profile."),
        Err(RequestError::Exchange(_)) => fail("ComGu Core control exchange failed."),
    }
}

fn write_stdout(bytes: &[u8]) -> ExitCode {
    match io::stdout().lock().write_all(bytes) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn fail(message: &str) -> ExitCode {
    let mut stderr = io::stderr().lock();
    let _ = stderr.write_all(message.as_bytes());
    let _ = stderr.write_all(b"\n");
    ExitCode::FAILURE
}
