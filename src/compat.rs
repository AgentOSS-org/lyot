//! Read transitional settings without changing the process environment.
use std::{env, ffi::OsString};

pub fn local(key: &str) -> Option<OsString> {
    env::var_os(format!("LYOT_{key}")).or_else(|| env::var_os(format!("FIELDKEEP_{key}")))
}

pub fn workspace(explicit: Option<String>) -> Result<String, String> {
    if let Some(name) = explicit {
        return Ok(name);
    }
    local("WORKSPACE")
        .unwrap_or_else(|| "default".into())
        .into_string()
        .map_err(|_| "Invalid LYOT_WORKSPACE.".into())
}
