//! The transport refuses a CPU the TLS provider cannot use, instead of aborting. The refusal runs
//! in a child process: Graviola reads its CPU overrides from the environment, in debug builds only.

#![cfg(debug_assertions)]

use std::env;
use std::error::Error;
use std::process::Command;

use keri_http_client::{HttpTransport, TransportError};

const WITHOUT_AES: &str = "GRAVIOLA_CPU_DISABLE_aes";

#[test]
fn a_cpu_without_the_needed_instructions_is_refused() -> Result<(), Box<dyn Error>> {
    if env::var_os(WITHOUT_AES).is_some() {
        return match HttpTransport::new() {
            Err(TransportError::Connect { .. }) => Ok(()),
            Err(error) => Err(format!("refused with the wrong error: {error}").into()),
            Ok(_) => Err("built a transport on a CPU the provider cannot use".into()),
        };
    }
    let child = Command::new(env::current_exe()?)
        .args(["a_cpu_without_the_needed_instructions_is_refused", "--exact", "--quiet"])
        .env(WITHOUT_AES, "1")
        .output()?;
    // "1 passed" so a renamed test cannot pass by matching nothing.
    let report = String::from_utf8_lossy(&child.stdout);
    if child.status.success() && report.contains("1 passed") {
        Ok(())
    } else {
        Err(format!("the child did not refuse: {report}").into())
    }
}
