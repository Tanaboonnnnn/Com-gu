//! Authenticated local control client commands (`status`, `stop`).

use crate::style;
use comgu_local_control::Method;
use comgu_local_control::status_client::StatusReply;
use comgu_local_control::token::read_token;
use comgu_local_control::transport::{self, RequestError};
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

const STATUS_JSON: &[u8] =
    b"{\"runtime\":\"running\",\"lease\":\"held\",\"storage\":\"not_opened\"}\n";

pub fn status(profile: &Path, json: bool, no_color: bool) -> ExitCode {
    let admitted = match crate::profile::admit(profile) {
        Ok(admitted) => admitted,
        Err(()) => return fail(no_color, "ComGu profile location refused."),
    };
    let token = match read_token(&admitted) {
        Ok(token) => token,
        Err(_) => return fail(no_color, "ComGu control token refused."),
    };
    match transport::request(&admitted, token.as_str(), Method::Status) {
        Ok(StatusReply::LeaseHeldStorageNotOpened) => {
            if json {
                write_stdout(STATUS_JSON)
            } else {
                let rendered = style::status(style::stdout_depth(no_color));
                write_stdout(rendered.as_bytes())
            }
        }
        Ok(StatusReply::Refused) => fail(no_color, "ComGu Core refused the control request."),
        Err(RequestError::Connect) => fail(no_color, "No ComGu Core owns this profile."),
        Err(RequestError::Exchange(_)) => fail(no_color, "ComGu Core control exchange failed."),
    }
}

pub fn stop(profile: &Path, no_color: bool) -> ExitCode {
    let admitted = match crate::profile::admit(profile) {
        Ok(admitted) => admitted,
        Err(()) => return fail(no_color, "ComGu profile location refused."),
    };
    let token = match read_token(&admitted) {
        Ok(token) => token,
        Err(_) => return fail(no_color, "ComGu control token refused."),
    };
    match transport::request(&admitted, token.as_str(), Method::Shutdown) {
        Ok(StatusReply::LeaseHeldStorageNotOpened) => {
            let rendered = style::stop_requested(style::stdout_depth(no_color));
            write_stdout(rendered.as_bytes())
        }
        Ok(StatusReply::Refused) => fail(no_color, "ComGu Core refused the control request."),
        Err(RequestError::Connect) => fail(no_color, "No ComGu Core owns this profile."),
        Err(RequestError::Exchange(_)) => fail(no_color, "ComGu Core control exchange failed."),
    }
}

fn write_stdout(bytes: &[u8]) -> ExitCode {
    match io::stdout().lock().write_all(bytes) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn fail(no_color: bool, message: &str) -> ExitCode {
    let rendered = style::error(style::stderr_depth(no_color), message);
    let mut stderr = io::stderr().lock();
    let _ = stderr.write_all(rendered.as_bytes());
    ExitCode::FAILURE
}
