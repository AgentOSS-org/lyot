//! `lyot wrap` stands in front of commands that somebody else chose. Nobody may notice it, unless
//! the output is large, structured and kept.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]
mod lab;
use lab::{LYOT, Lab, err, records, run_id, send, text};
use std::{
    io::Read,
    os::unix::process::ExitStatusExt,
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

/// A lab with a program that runs this script.
fn with(script: &str) -> Lab {
    let lab = Lab::new();
    lab.program("tool", script);
    lab
}

fn wrap(lab: &Lab, args: &[&str]) -> Command {
    let mut command = lab.command(LYOT);
    command.args(["wrap", "--", "tool"]).args(args);
    command
}

fn run(script: &str) -> Output {
    let lab = with(script);
    send(&mut wrap(&lab, &[]), "")
}

/// A shell script that prints this data from a file, and then goes on.
fn printing(lab: &Lab, data: &str, then: &str) -> String {
    let file = lab.write("data", data);
    format!("cat '{}'\n{then}", file.display())
}

#[test]
fn the_exit_code_is_the_one_of_the_command() {
    let large = records(60);
    for code in [0, 1, 2, 3, 77, 126, 127, 130, 255] {
        assert_eq!(run(&format!("exit {code}")).status.code(), Some(code));
        assert_eq!(
            run(&format!("echo text; exit {code}")).status.code(),
            Some(code)
        );
        let lab = Lab::new();
        let script = printing(&lab, &large, &format!("exit {code}"));
        lab.program("tool", &script);
        let out = send(&mut wrap(&lab, &[]), "");
        assert_eq!(out.status.code(), Some(code));
        // What a failing command printed is what somebody needs to see.
        assert_eq!(text(&out) == large, code != 0, "exit {code}");
    }
    // A signal, as a shell reports it.
    for (signal, code) in [("TERM", 143), ("KILL", 137), ("INT", 130)] {
        let out = run(&format!("echo before; kill -{signal} $$"));
        assert_eq!(out.status.code(), Some(code), "{signal}");
        assert_eq!(text(&out), "before\n");
    }
}

#[test]
fn a_program_that_does_not_start_is_told_as_in_a_shell() {
    let lab = Lab::new();
    let out = send(lab.command(LYOT).args(["wrap", "--", "no-such-tool"]), "");
    assert_eq!(out.status.code(), Some(127));
    assert_eq!(err(&out), "no-such-tool: command not found\n");
    let file = lab.write("plain", "text");
    let out = send(
        lab.command(LYOT)
            .args(["wrap", "--", file.to_str().unwrap()]),
        "",
    );
    assert_eq!(out.status.code(), Some(126));
    assert_eq!(text(&out), "");
}

#[test]
fn arguments_input_and_errors_go_through() {
    let lab = with("for a in \"$@\"; do echo \"<$a>\"; done; cat; echo 'a warning' >&2");
    let args = ["a b", "", "--help", "--", "-x=1", "$HOME", "ü\n"];
    let out = send(&mut wrap(&lab, &args), "from stdin");
    let mut expected: String = args.iter().map(|a| format!("<{a}>\n")).collect();
    expected.push_str("from stdin");
    assert_eq!(text(&out), expected);
    assert_eq!(err(&out), "a warning\n");
    // The options of Lyot come before the program, those of the program after it.
    let out = send(
        lab.command(LYOT)
            .args(["wrap", "--min-tokens", "100", "tool", "--min-tokens", "5"]),
        "",
    );
    assert_eq!(text(&out), "<--min-tokens>\n<5>\n");
}

#[test]
fn anything_but_large_structured_output_keeps_its_bytes() {
    let prose = "a line that is not data, however many there are of it\n".repeat(3000);
    let broken = records(60).replace("\"id\"", "id");
    let two = format!("{}\nWarning: 1 more page", records(60));
    for data in [
        "",
        "\n",
        "short",
        "{\"id\":1}",
        &records(3),
        &prose,
        &broken,
        &two,
    ] {
        let lab = Lab::new();
        let script = printing(&lab, data, "");
        lab.program("tool", &script);
        let out = send(&mut wrap(&lab, &[]), "");
        assert_eq!(text(&out), data);
        assert_eq!(err(&out), "");
        assert!(out.status.success());
    }
    // No text at all.
    let out = run(r"printf '{\377\376\000\001'; head -c 90000 /dev/zero");
    assert_eq!(out.stdout.len(), 90_005);
    assert_eq!(&out.stdout[..5], b"{\xff\xfe\x00\x01");
}

#[test]
fn large_structured_output_becomes_a_card_with_a_way_back() {
    let lab = Lab::new();
    let data = records(400);
    let script = printing(&lab, &data, "echo 'Rate limit: 7 left' >&2");
    lab.program("tool", &script);
    let out = send(&mut wrap(&lab, &[]), "");
    let card = text(&out);
    assert!(out.status.success());
    assert!(card.starts_with("[Lyot intercepted "), "{card}");
    assert!(card.contains("400 records at /runs"), "{card}");
    assert!(card.len() < 1500, "{card}");
    // Not a word of Lyot's here.
    assert_eq!(err(&out), "Rate limit: 7 left\n");
    let id = run_id(&card);
    assert_eq!(lab.ok(&["raw", &id]), data);
    assert_eq!(
        lab.ok(&["replay", &id, "--original"])
            .trim_end_matches('\n'),
        card.trim_end_matches('\n')
    );
    // An agent would have cut this by itself, so not all of it counts as saved.
    let stats = lab.json(&["stats"]);
    assert_eq!(stats["input_tokens"], 10_000, "{stats}");
}

#[test]
fn without_a_place_for_the_original_nothing_changes() {
    let lab = Lab::new();
    let data = records(60);
    let script = printing(&lab, &data, "");
    lab.program("tool", &script);
    for (name, value) in [
        ("LYOT_HOME", "/dev/null/no"),
        ("LYOT_WORKSPACE", "../x"),
        ("LYOT_DISABLED", "1"),
    ] {
        let mut command = wrap(&lab, &[]);
        command.env(name, value).env("TMPDIR", "/dev/null/no");
        let out = send(&mut command, "");
        assert_eq!(text(&out), data, "{name}={value}");
        assert_eq!(err(&out), "");
        assert!(out.status.success());
    }
    let out = send(
        lab.command(LYOT)
            .args(["wrap", "--cache-hours", "0", "--", "tool"]),
        "",
    );
    assert_eq!(text(&out), data);
}

/// As in the sandbox of Codex, which lets a command write temporary files and nothing else.
#[test]
fn a_sandbox_gets_a_card_that_works_in_there() {
    use std::os::unix::fs::PermissionsExt;
    let lab = Lab::new();
    let data = records(60);
    let script = printing(&lab, &data, "");
    lab.program("tool", &script);
    let sealed = |command: &mut Command| {
        command
            .env("LYOT_HOME", "/dev/null/no")
            .env("TMPDIR", &lab.work);
        text(&send(command, ""))
    };
    let card = sealed(&mut wrap(&lab, &[]));
    assert!(card.contains("60 records at /runs"), "{card}");
    let line = card.lines().find(|l| l.contains("--stateless")).unwrap();
    let words: Vec<&str> = line.split_whitespace().skip(1).collect();
    let kept = std::path::Path::new(words.last().unwrap());
    assert!(kept.starts_with(&lab.work), "{card}");
    assert_eq!(std::fs::read_to_string(kept).unwrap(), data);
    let mode = std::fs::metadata(kept).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    // The command on the card works in there too.
    let fields = sealed(&mut lab.lyot(&words));
    assert!(fields.contains("job-59"), "{fields}");
    assert!(!fields.contains("retry limit"), "{fields}");
}

#[test]
fn plain_output_comes_as_it_is_printed() {
    let lab = with("echo first; sleep 3; echo second");
    let start = Instant::now();
    let mut child = wrap(&lab, &[])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut first = [0; 6];
    let mut pipe = child.stdout.take().unwrap();
    pipe.read_exact(&mut first).unwrap();
    assert_eq!(&first, b"first\n");
    assert!(start.elapsed() < Duration::from_millis(2500));
    let mut rest = String::new();
    pipe.read_to_string(&mut rest).unwrap();
    assert_eq!(rest, "second\n");
    assert!(child.wait().unwrap().success());
}

#[test]
fn a_reader_that_leaves_ends_the_command_too() {
    let lab = with("i=0; while [ $i -lt 200000 ]; do echo line $i; i=$((i+1)); done; sleep 30");
    let start = Instant::now();
    let line = format!("'{LYOT}' wrap -- tool | head -n 1");
    let out = send(lab.command("/bin/sh").args(["-c", &line]), "");
    assert_eq!(text(&out), "line 0\n");
    assert!(
        start.elapsed() < Duration::from_secs(20),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn a_signal_reaches_the_command() {
    let lab = with("trap 'echo cleaned up; exit 9' TERM; echo ready; while :; do sleep 0.1; done");
    let mut child = wrap(&lab, &[])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pipe = child.stdout.take().unwrap();
    let mut ready = [0; 6];
    pipe.read_exact(&mut ready).unwrap();
    let pid = child.id().to_string();
    assert!(
        Command::new("/bin/kill")
            .args(["-TERM", &pid])
            .status()
            .unwrap()
            .success()
    );
    let mut rest = String::new();
    pipe.read_to_string(&mut rest).unwrap();
    assert_eq!(rest, "cleaned up\n");
    let status = child.wait().unwrap();
    assert_eq!((status.code(), status.signal()), (Some(9), None));
}

/// `lyot run` reports what went wrong with a filter. `wrap` must never do that.
#[test]
fn run_is_still_the_strict_one() {
    let lab = with("echo 'not data'; exit 3");
    let strict = send(
        lab.command(LYOT)
            .args(["run", "--source", "x", "--", "tool"]),
        "",
    );
    assert!(!strict.status.success());
    assert!(err(&strict).contains("E_"), "{}", err(&strict));
    let out = send(&mut wrap(&lab, &[]), "");
    assert_eq!(
        (text(&out).as_str(), out.status.code()),
        ("not data\n", Some(3))
    );
    let out = send(&mut lab.lyot(&["wrap"]), "");
    assert_eq!(out.status.code(), Some(2), "{}", err(&out));
}
