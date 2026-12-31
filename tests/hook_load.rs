//! Many agents at once, each with a large result, in one workspace.
#![allow(clippy::unwrap_used)]
mod lab;
use lab::{Lab, records, run_id};
use serde_json::{Value, json};
use std::{
    sync::Barrier,
    time::{Duration, Instant},
};

fn event(data: &str) -> Value {
    json!({"hook_event_name": "PostToolUse", "tool_name": "Bash", "tool_input": {"command": "gh api x"},
        "tool_response": {"stdout": data, "stderr": "", "interrupted": false, "isImage": false}})
}

fn card(answer: &Value) -> &str {
    answer["hookSpecificOutput"]["updatedToolOutput"]["stdout"]
        .as_str()
        .unwrap()
}

#[test]
fn many_large_results_at_once_all_get_a_card() {
    const AGENTS: usize = 12;
    const EACH: usize = 3;
    let lab = Lab::new();
    let data = records(2500);
    assert!(data.len() > 500_000, "{}", data.len());
    // A result of its own for each, so that a mix-up shows.
    let mark = |agent: usize, turn: usize| {
        data.replacen(
            "\"total_count\":2500",
            &format!("\"total_count\":1{agent}{turn}"),
            1,
        )
    };
    let start = Barrier::new(AGENTS + 1);
    let slowest = std::thread::scope(|all| {
        let agents: Vec<_> = (0..AGENTS)
            .map(|agent| {
                let (lab, start, mark) = (&lab, &start, &mark);
                all.spawn(move || {
                    start.wait();
                    let mut slowest = Duration::ZERO;
                    for turn in 0..EACH {
                        let data = mark(agent, turn);
                        let begin = Instant::now();
                        let answer = lab
                            .hook(&["hook", "claude"], &event(&data))
                            .unwrap_or_else(|| panic!("agent {agent} got no card"));
                        slowest = slowest.max(begin.elapsed());
                        assert_eq!(lab.ok(&["raw", &run_id(card(&answer))]), data);
                    }
                    slowest
                })
            })
            .collect();
        // Somebody works in the same workspace meanwhile.
        start.wait();
        for _ in 0..5 {
            lab.ok(&["stats"]);
            lab.ok(&["history"]);
        }
        agents.into_iter().map(|a| a.join().unwrap()).max().unwrap()
    });
    // The agents stop waiting after ten seconds.
    assert!(slowest < Duration::from_secs(8), "{slowest:?}");
    let stats = lab.json(&["stats"]);
    assert_eq!(stats["runs"], AGENTS * EACH, "{stats}");
}

/// The first hooks of a new user can all come at once, before there is a database.
#[test]
fn the_first_results_ever_all_get_a_card() {
    let lab = Lab::new();
    let data = records(60);
    let start = Barrier::new(10);
    std::thread::scope(|all| {
        for _ in 0..10 {
            all.spawn(|| {
                start.wait();
                assert!(lab.hook(&["hook", "claude"], &event(&data)).is_some());
            });
        }
    });
    assert_eq!(lab.json(&["stats"])["runs"], 10);
}

/// Somebody else holds the workspace for longer than a hook can wait.
#[test]
fn a_workspace_that_stays_busy_costs_a_card_and_little_time() {
    let lab = Lab::new();
    let data = records(60);
    assert!(lab.hook(&["hook", "claude"], &event(&data)).is_some());
    let db = rusqlite::Connection::open(lab.state.join("default.sqlite3")).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    let begin = Instant::now();
    assert_eq!(lab.hook(&["hook", "claude"], &event(&data)), None);
    assert!(
        begin.elapsed() < Duration::from_secs(6),
        "{:?}",
        begin.elapsed()
    );
    db.execute_batch("ROLLBACK").unwrap();
    assert!(lab.hook(&["hook", "claude"], &event(&data)).is_some());
}
