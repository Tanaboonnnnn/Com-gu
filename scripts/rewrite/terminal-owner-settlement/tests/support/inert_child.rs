use std::env;
use std::io::{self, Read, Write};
use std::process::ExitCode;

fn main() -> io::Result<ExitCode> {
    match env::var("COMGU_TEST_INERT_MODE").as_deref() {
        Ok("success") => {
            io::stdout().write_all(b"fixture-ok\n")?;
            Ok(ExitCode::SUCCESS)
        }
        Ok("nonzero") => {
            io::stderr().write_all(b"fixture-err\n")?;
            Ok(ExitCode::from(23))
        }
        Ok("burst") => {
            let mut stdout = io::stdout().lock();
            let mut stderr = io::stderr().lock();
            for _ in 0..192 {
                stdout.write_all(&[b'o'; 1024])?;
                stderr.write_all(&[b'e'; 1536])?;
            }
            Ok(ExitCode::SUCCESS)
        }
        Ok("exact") => {
            io::stdout().write_all(&[b'x'; 4096])?;
            Ok(ExitCode::SUCCESS)
        }
        Ok("hold") => {
            // Only the parent retains this pipe writer. No arguments or input protocol.
            let mut never_supplied = [0];
            let _ = io::stdin().read(&mut never_supplied)?;
            Ok(ExitCode::from(24))
        }
        _ => Ok(ExitCode::from(25)),
    }
}
