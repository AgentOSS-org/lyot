//! Shared JSON engine, on-disk rules and team revision format.
#![forbid(unsafe_code)]
pub mod compat;
pub mod engine;
pub mod os;
pub mod store;
use engine::Profile;
use serde::Deserialize;
use serde_json::{Value, json};
#[derive(Debug, Deserialize)]
pub struct Revision {
    pub source: String,
    pub version: i64,
    pub profile: Profile,
    pub author: String,
    pub reviewer: String,
    pub reason: String,
    pub created: i64,
    pub agent: Option<String>,
    pub proposal_id: Option<i64>,
    pub restored_from: Option<i64>,
}
impl Revision {
    pub fn origin(&self, project: &str) -> Value {
        json!({"project":project,"team_version":self.version,"agent":self.agent,
            "author":self.author,"reviewer":self.reviewer,"reason":self.reason,
            "created":self.created,"proposal_id":self.proposal_id,"restored_from":self.restored_from})
    }
}
