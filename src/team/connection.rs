//! Resolve one endpoint and credential source together for each command.
use super::{Command, Result, configured_port, credentials, current_team, team_var};
use crate::store::{Enrollment, Store};
use serde_json::{Value, json};
use std::{env, time::Duration};

pub(crate) struct Session {
    agent: ureq::Agent,
    port: u16,
    pub project: String,
    pub id: String,
    pub(crate) user: Option<String>,
    token: String,
    /// Where the token came from, if a file was named for this connection.
    file: Option<String>,
}

/// The project that the environment names.
fn env_project() -> Result<String> {
    team_var("PROJECT")
        .unwrap_or_else(|| "default".into())
        .into_string()
        .map_err(|_| "Invalid LYOT_PROJECT.".into())
}

/// Partial renames can otherwise send a new token to a default endpoint when
/// the operator intended an existing nondefault one.
fn check_complete() -> Result<()> {
    if current_team()
        && ["PROJECT", "TEAM_PORT"]
            .iter()
            .any(|key| team_var(key).is_none() && env::var_os(format!("FIELDKEEP_{key}")).is_some())
    {
        return Err("Incomplete team configuration. Move the project, port and token settings to LYOT_ together.".into());
    }
    Ok(())
}

fn check_env(project: &str, port: u16, path: &str) -> Result<()> {
    for (key, expected) in [
        ("PROJECT", project),
        ("TEAM_PORT", &port.to_string()),
        ("TEAM_TOKEN_FILE", path),
    ] {
        if team_var(key).is_some_and(|v| v != expected) {
            return Err(format!(
                "Unset the {key} override. This workspace uses an explicit team connection."
            ));
        }
    }
    if team_var("TEAM_TOKEN").is_some() {
        return Err("Unset the team token override before using an enrolled workspace.".into());
    }
    Ok(())
}

impl Session {
    pub fn connect(db: &Store, cmd: &Command, saved: Option<&Enrollment>) -> Result<Self> {
        let (project, port, file, expected) = if let Command::Join {
            project,
            port,
            token_file,
            project_id,
        } = cmd
        {
            if saved.is_some() {
                return Err("Already joined. Use team leave before joining again.".into());
            }
            if project.is_none() || port.is_none() || token_file.is_none() {
                check_complete()?;
            }
            let project = project.clone().map_or_else(env_project, Ok)?;
            let port = port.map_or_else(configured_port, Ok)?;
            let file = match token_file {
                Some(file) => file.clone(),
                None => team_var("TEAM_TOKEN_FILE")
                    .and_then(|file| file.into_string().ok())
                    .ok_or("Missing --token-file <TOKEN_FILE>. Pass the absolute path of your private token file, or set LYOT_TEAM_TOKEN_FILE to it.")?,
            };
            check_env(&project, port, &file)?;
            (project, port, Some(file), project_id.as_deref())
        } else if let Some(e) = saved {
            check_env(&e.project, e.port, &e.token_file)?;
            (
                e.project.clone(),
                e.port,
                Some(e.token_file.clone()),
                Some(e.project_id.as_str()),
            )
        } else {
            check_complete()?;
            (env_project()?, configured_port()?, None, None)
        };
        if !crate::valid_name(&project) {
            return Err("Invalid LYOT_PROJECT.".into());
        }
        let token = credentials(file.as_deref())?;
        if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("Invalid team token.".into());
        }
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(10)))
            .build()
            .into();
        let mut session = Self {
            agent,
            project,
            port,
            id: String::new(),
            user: saved.map(|e| e.user.clone()),
            token,
            file,
        };
        let identity = session.request("identity", None)?;
        let id = identity["project_id"]
            .as_str()
            .ok_or("Missing team project identity. Upgrade the server.")?;
        if identity["project"] != session.project || expected.is_some_and(|v| v != id) {
            return Err("Team project identity mismatch. Check the project and tunnel.".into());
        }
        db.check_team(&session.project, id)?;
        session.id = id.to_owned();
        Ok(session)
    }

    /// Page through a stable source order without OFFSET drift. Bind every
    /// page to the same account, including for environment credentials.
    pub(super) fn pages(
        &self,
        summary: bool,
        mut consume: impl FnMut(Value) -> Result<()>,
    ) -> Result<(String, String)> {
        let mut after = String::new();
        let mut account = None;
        loop {
            let mut page = self.request("fetch", Some(json!({"after":after,"summary":summary})))?;
            let user = page["user"]
                .as_str()
                .filter(|v| crate::valid_name(v))
                .ok_or("Invalid team user.")?;
            let role = page["role"]
                .as_str()
                .filter(|r| matches!(*r, "reader" | "writer" | "admin" | "reviewer"))
                .ok_or("Invalid team role.")?;
            let current = (user.to_owned(), role.to_owned());
            if account.as_ref().is_some_and(|first| first != &current) {
                return Err("Team account changed during sync.".into());
            }
            let rows = page["revisions"]
                .as_array()
                .ok_or("Invalid team revisions.")?;
            if rows.is_empty() {
                return Ok(current);
            }
            account = Some(current);
            for row in rows {
                let source = row["source"]
                    .as_str()
                    .filter(|v| crate::valid_name(v) && *v > after.as_str())
                    .ok_or("Invalid team source order.")?;
                after = source.to_owned();
            }
            consume(page["revisions"].take())?;
        }
    }

    pub fn status(&self, db: &Store, cmd: &Command, workspace: &str, saved: bool) -> Result<Value> {
        let mut profiles = db.team_profiles()?;
        let mut latest = std::collections::BTreeMap::new();
        let (user, role) = self.pages(true, |rows| {
            for rev in rows.as_array().ok_or("Invalid team revisions.")? {
                let source = rev["source"].as_str().ok_or("Invalid team source.")?;
                let version = rev["version"]
                    .as_i64()
                    .filter(|v| *v > 0)
                    .ok_or("Invalid team version.")?;
                latest.insert(source.to_owned(), version);
            }
            Ok(())
        })?;
        for p in &mut profiles {
            p["latest"] = json!(latest.remove(p["source"].as_str().unwrap_or_default()));
        }
        for (source, version) in latest {
            profiles.push(json!({"source":source,"latest":version,"local":null,"team":null,"personal":false,"pinned":false}));
        }
        let joining = matches!(cmd, Command::Join { .. });
        if let (Command::Join { .. }, Some(token_file)) = (cmd, &self.file) {
            db.join(&Enrollment {
                project: self.project.clone(),
                project_id: self.id.clone(),
                port: self.port,
                token_file: token_file.clone(),
                user: user.clone(),
                role: role.clone(),
            })?;
        }
        Ok(super::status_page(
            cmd,
            profiles,
            json!({"workspace":workspace,"joined":saved||joining,"connection":if saved||joining{"saved"}else{"environment"},
            "project":self.project,"project_id":self.id,"port":self.port,"user":user,"role":role,
            "updates":"Status compares version numbers only. Run team sync to compare rules and provenance or team watch to follow updates."}),
        ))
    }

    pub fn request(&self, route: &str, body: Option<Value>) -> Result<Value> {
        let url = format!("http://127.0.0.1:{}/api/{route}", self.port);
        let auth = format!("Bearer {}", self.token);
        let mut response = match body {
            Some(v) => {
                let mut req = self
                    .agent
                    .post(&url)
                    .header("Authorization", &auth)
                    .header("X-Lyot-Project", &self.project)
                    .header("X-Lyot-Project-Id", &self.id)
                    .header("X-Fieldkeep-Project", &self.project)
                    .header("X-Fieldkeep-Project-Id", &self.id)
                    .header("Content-Type", "application/json");
                if let Some(user) = &self.user {
                    req = req
                        .header("X-Lyot-User", user)
                        .header("X-Fieldkeep-User", user);
                }
                req.send(v.to_string())
            }
            None if route == "identity" => self.agent.get(&url).call(),
            None => {
                let mut req = self
                    .agent
                    .get(&url)
                    .header("Authorization", &auth)
                    .header("X-Lyot-Project", &self.project)
                    .header("X-Lyot-Project-Id", &self.id)
                    .header("X-Fieldkeep-Project", &self.project)
                    .header("X-Fieldkeep-Project-Id", &self.id);
                if let Some(user) = &self.user {
                    req = req
                        .header("X-Lyot-User", user)
                        .header("X-Fieldkeep-User", user);
                }
                req.call()
            }
        }
        .map_err(|_| "Cannot reach the team service. A write may have reached the service.")?;
        let status = response.status().as_u16();
        let data = response
            .body_mut()
            .with_config()
            // A catalog can hold 100 x 12 revisions, 256 proposals and 256 heads with deltas.
            .limit(if route == "catalog" {
                48 * 1024 * 1024
            } else {
                12 * 1024 * 1024
            })
            .read_to_vec()
            .map_err(|_| "Failed to read a bounded response.")?;
        let value: Value = serde_json::from_slice(&data).map_err(|_| "Invalid team response.")?;
        if status != 200 {
            let message = value["error"]
                .as_str()
                .filter(|v| v.len() <= 240 && !v.chars().any(char::is_control))
                .unwrap_or("Request failed.");
            return Err(format!("Team ({status}) {message}"));
        }

        if matches!(route, "fetch" | "catalog")
            && (value["project"] != self.project
                || value["project_id"] != self.id
                || self.user.as_ref().is_some_and(|u| value["user"] != *u))
        {
            return Err("Team project identity or account mismatch.".into());
        }
        Ok(value)
    }
}
