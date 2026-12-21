#![forbid(unsafe_code)]

use std::{
    env,
    io::{self, Write},
    process::ExitCode,
};

const HELP: &str = concat!(
    "Usage: comgu-v5-dev-diagnostics <help|version|capabilities>\n",
    "       comgu-v5-dev-diagnostics capabilities [--json]\n",
    "\n",
    "Developer prototype only. No ComGu product runtime.\n",
);
const VERSION: &str = concat!(
    "comgu-v5-dev-diagnostics ",
    env!("CARGO_PKG_VERSION"),
    " (prototype)\n"
);
const CAPABILITIES: &str = concat!(
    "Prototype: developer diagnostics only\n",
    "Product runtime: not present\n",
    "Product capability verification: NOT_RUN\n",
);
const CAPABILITIES_JSON: &str = concat!(
    "{\"binary\":\"comgu-v5-dev-diagnostics\",",
    "\"diagnostics_version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",",
    "\"prototype\":true,\"runtime\":\"not_present\",\"product_verification\":\"NOT_RUN\",",
    "\"reference_product_version\":\"4.1.7\",",
    "\"capabilities\":{",
    "\"core\":\"NOT_RUN\",\"mcp\":\"NOT_RUN\",\"files\":\"NOT_RUN\",\"terminal\":\"NOT_RUN\",",
    "\"jobs\":\"NOT_RUN\",\"computer_use\":\"NOT_RUN\",\"desktop\":\"NOT_RUN\",",
    "\"connectors_and_tunnels\":\"NOT_RUN\",\"profiles_and_migration\":\"NOT_RUN\"}}\n",
);
const UNSUPPORTED: &str = "Unsupported prototype arguments. See comgu-v5-dev-diagnostics --help.\n";

fn response() -> Result<&'static str, ()> {
    let mut args = env::args_os().skip(1);
    let first = args.next();
    let second = args.next();
    if args.next().is_some() {
        return Err(());
    }
    match (first, second) {
        (None, None) => Ok(HELP),
        (Some(cmd), None) => match cmd.to_str() {
            Some("help" | "--help" | "-h") => Ok(HELP),
            Some("version" | "--version" | "-v") => Ok(VERSION),
            Some("capabilities") => Ok(CAPABILITIES),
            _ => Err(()),
        },
        (Some(cmd), Some(flag)) if cmd == "capabilities" && flag == "--json" => {
            Ok(CAPABILITIES_JSON)
        }
        _ => Err(()),
    }
}

fn main() -> ExitCode {
    let response = match response() {
        Ok(text) => text,
        Err(()) => {
            // Do not echo arguments: an invalid invocation might include a secret or host path.
            let _ = io::stderr().lock().write_all(UNSUPPORTED.as_bytes());
            return ExitCode::from(2);
        }
    };
    let mut stdout = io::stdout().lock();
    match stdout
        .write_all(response.as_bytes())
        .and_then(|()| stdout.flush())
    {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(_) => {
            let _ = io::stderr()
                .lock()
                .write_all(b"Prototype output unavailable.\n");
            ExitCode::FAILURE
        }
    }
}
