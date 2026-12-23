//! Run with cargo test --release --locked --test usage_load -- --ignored --nocapture.
//! Set LYOT_LOAD_FULL=1 for 102,400 calls. The Python parent owns the temporary
//! homes, daemon, timeout and process sampling. Each worker is a warm client.
use lyot::{engine, store::Store};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::Write,
    process::Command,
    time::{Duration, Instant},
};

#[test]
#[ignore = "bounded loopback load test"]
fn concurrent_usage() -> Result<(), String> {
    if env::var_os("LYOT_LOAD_WORKER").is_none() {
        let result = Command::new("python3")
            .args(["-IB", "tests/usage_load.py", env!("CARGO_BIN_EXE_lyot")])
            .arg(env::current_exe().map_err(|e| e.to_string())?)
            .status()
            .map_err(|e| e.to_string())?;
        assert!(result.success());
        return Ok(());
    }
    let (rounds, sources) = if env::var_os("LYOT_LOAD_FULL").is_some() {
        (25_600, 1024)
    } else {
        (64, 32)
    };
    let file = env::var_os("LYOT_LOAD_WORKER").ok_or("Missing test path")?;
    let mut output_file = fs::File::create_new(file).map_err(|_| "Invalid output path")?;
    let home = env::var_os("LYOT_HOME").ok_or("Missing test home")?;
    if !std::path::Path::new(&home).join("load-fixture").is_file() {
        return Err("No disposable load fixture".into());
    }
    let db = Store::open("default")?;
    let member = db.enrollment()?.ok_or("No test enrollment")?;
    let auth = fs::read_to_string(&member.token_file).map_err(|_| "No test token")?;
    let endpoint = format!("http://127.0.0.1:{}/api/report", member.port);
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(10)))
        .build()
        .into();
    let input = include_str!("../examples/checks.json");
    let profile = engine::Profile {
        format: "table".into(),
        rows: "/checks".into(),
        keep: vec!["name".into(), "result".into()],
        ..engine::Profile::default()
    };
    let mut events = Vec::with_capacity(rounds);
    let mut posts = Vec::new();
    let mut batches = Vec::new();
    let mut batch_start = Instant::now();
    const BATCH: usize = 16;
    for n in 0..rounds {
        let start = Instant::now();
        let source = format!("ci.{:04}", n % sources);
        let output = engine::render(input, &profile)?;
        db.record(&source, input, &output, &profile, None)?;
        events.push(start.elapsed().as_micros());
        if (n + 1) % BATCH != 0 {
            continue;
        }
        let batch = db.pending_usage(&member.project_id, &member.user, "", None, false)?;
        assert_eq!(batch.rows.len(), BATCH);
        let body = serde_json::to_string(&batch).map_err(|_| "Invalid batch")?;
        let sent = Instant::now();
        let mut response = agent
            .post(&endpoint)
            .header("Authorization", format!("Bearer {}", auth.trim()))
            .header("X-Lyot-Project", &member.project)
            .header("X-Lyot-Project-Id", &member.project_id)
            .header("X-Lyot-User", &member.user)
            .header("Content-Type", "application/json")
            .send(body)
            .map_err(|e| format!("Report {n} failed: {e}"))?;
        let bytes = response
            .body_mut()
            .with_config()
            .limit(16384)
            .read_to_vec()
            .map_err(|_| "Reading acknowledgment failed")?;
        let post = sent.elapsed();
        let reply: Value = serde_json::from_slice(&bytes).map_err(|_| "Invalid response")?;
        assert_eq!(
            response.status(),
            200,
            "After {} calls: {}",
            n + 1,
            reply["error"]
        );
        assert_eq!(reply["added"], BATCH);
        assert_eq!(reply["accepted"], BATCH);
        assert_eq!(reply["ok"], true);
        db.acknowledge_usage(&batch)?;
        posts.push(post.as_micros());
        batches.push(batch_start.elapsed().as_micros());
        batch_start = Instant::now();
    }
    let totals = db.usage("default", b"{}")?;
    assert_eq!(totals["totals"]["calls"], rounds);
    assert_eq!(totals["total"], sources);
    let samples = json!({"render_record": events, "report_http": posts, "batch": batches});
    writeln!(output_file, "{samples}").map_err(|_| "Writing samples failed".into())
}
