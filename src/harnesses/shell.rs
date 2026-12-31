//! Read a shell command well enough to know what runs, and to put `lyot wrap` before one program.
//!
//! This is no shell. Whatever it does not know for sure, it leaves alone.
use std::path::Path;

/// One word, with its quotes taken off.
#[derive(Debug)]
struct Word {
    /// Where it begins in the command.
    start: usize,
    text: String,
    /// The shell takes it as it is here. No variable, pattern or odd escape.
    plain: bool,
}

#[derive(Debug)]
enum Token {
    Word(Word),
    Pipe,
    /// `;`, `&&`, `||` and whatever else begins a new command.
    Next,
    /// `<`, whose file follows.
    Input,
}

/// A command in parts.
#[derive(Debug, Default)]
struct Line {
    tokens: Vec<Token>,
    /// What stands in `$(...)` and backticks.
    inside: Vec<String>,
    /// Something is in there that this file does not read, or that sends the output elsewhere.
    odd: bool,
}

/// A program by its name alone, whatever its folder.
pub fn base(program: &str) -> &str {
    program.rsplit(['/', '\\']).next().unwrap_or(program)
}

fn is_lyot(word: &str) -> bool {
    let name = base(word);
    name.eq_ignore_ascii_case("lyot") || name.eq_ignore_ascii_case("lyot.exe")
}

/// `NAME=value` before a program.
fn assigns(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    })
}

/// Where the bracket closes that opened before `from`.
fn closing(text: &str, from: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let (mut at, mut depth) = (from, 1_usize);
    let mut quote = None;
    while let Some(&b) = bytes.get(at) {
        match (quote, b) {
            (Some(b'"') | None, b'\\') => at += 1,
            (Some(q), b) if q == b => quote = None,
            (Some(_), _) => (),
            (None, b'\'' | b'"') => quote = Some(b),
            (None, b'(') => depth += 1,
            (None, b')') => {
                depth -= 1;
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => (),
        }
        at += 1;
    }
    None
}

impl Line {
    fn read(command: &str) -> Self {
        let mut line = Self::default();
        let text = command.trim_end();
        let mut at = 0;
        while let Some(c) = text[at..].chars().next() {
            let rest = &text[at..];
            let follows = |s: &str| rest[1..].starts_with(s);
            match c {
                ' ' | '\t' | '\r' => at += 1,
                '\\' if follows("\n") => at += 2,
                '\\' if follows("\r\n") => at += 3,
                '\n' | '(' | ')' => {
                    line.odd = true;
                    line.tokens.push(Token::Next);
                    at += 1;
                }
                '#' => {
                    line.odd = true;
                    at += rest.find('\n').unwrap_or(rest.len());
                }
                '|' if follows("|") => {
                    line.tokens.push(Token::Next);
                    at += 2;
                }
                '|' => {
                    line.odd |= follows("&");
                    line.tokens.push(Token::Pipe);
                    at += if follows("&") { 2 } else { 1 };
                }
                '&' if follows("&") => {
                    line.tokens.push(Token::Next);
                    at += 2;
                }
                '&' => {
                    line.odd = true;
                    line.tokens.push(Token::Next);
                    at += 1;
                }
                ';' => {
                    line.odd |= follows(";");
                    line.tokens.push(Token::Next);
                    at += 1;
                }
                '<' if !follows("<") && !follows("(") && !follows("&") && !follows(">") => {
                    line.tokens.push(Token::Input);
                    at += 1;
                }
                '<' => {
                    line.odd = true;
                    at += 2;
                }
                '>' => at += line.output(rest),
                _ => at = line.word(text, at),
            }
        }
        line
    }

    /// Silencing errors is the one redirect that leaves the output where it was.
    fn output(&mut self, rest: &str) -> usize {
        let target = rest[1..].trim_start_matches([' ', '\t']);
        let silent = target
            .strip_prefix("/dev/null")
            .is_some_and(|r| r.is_empty() || r.starts_with([' ', '\t', ';', '|', '&']));
        let errors = matches!(self.tokens.last(), Some(Token::Word(w)) if w.text == "2");
        if silent && errors {
            self.tokens.pop();
            return rest.len() - target.len() + "/dev/null".len();
        }
        self.odd = true;
        1
    }

    /// Read one word and say where it ends.
    fn word(&mut self, text: &str, start: usize) -> usize {
        let mut word = Word {
            start,
            text: String::new(),
            plain: true,
        };
        let mut at = start;
        let mut quoted = false;
        while let Some(c) = text[at..].chars().next() {
            let next = text[at + c.len_utf8()..].chars().next();
            match c {
                '"' => {
                    quoted = !quoted;
                    at += 1;
                }
                '\'' if !quoted => {
                    let rest = &text[at + 1..];
                    let end = rest.find('\'').unwrap_or_else(|| {
                        self.odd = true;
                        rest.len()
                    });
                    word.text.push_str(&rest[..end]);
                    at = (at + end + 2).min(text.len());
                }
                '\\' => match next {
                    Some('\n') => at += 2,
                    Some(n)
                        if (quoted && !"\"\\$`".contains(n)) || n.is_alphanumeric() || n == '.' =>
                    {
                        // As in C:\Users\me\.local, which is no escape on Windows.
                        word.text.push(c);
                        word.plain &= quoted;
                        at += 1;
                    }
                    Some(n) => {
                        word.text.push(n);
                        at += 1 + n.len_utf8();
                    }
                    None => {
                        self.odd = true;
                        at += 1;
                    }
                },
                '$' if next == Some('(') => {
                    self.odd = true;
                    word.plain = false;
                    let end = closing(text, at + 2).unwrap_or(text.len());
                    self.inside.push(text[at + 2..end].to_owned());
                    at = (end + 1).min(text.len());
                }
                '`' => {
                    self.odd = true;
                    word.plain = false;
                    let rest = &text[at + 1..];
                    let end = rest.find('`').unwrap_or(rest.len());
                    self.inside.push(rest[..end].to_owned());
                    at = (at + end + 2).min(text.len());
                }
                '$' => {
                    self.odd |= !quoted && matches!(next, Some('\'' | '"'));
                    word.plain = false;
                    word.text.push(c);
                    at += 1;
                }
                ' ' | '\t' | '\r' | '\n' | '|' | '&' | ';' | '(' | ')' | '<' | '>' if !quoted => {
                    break;
                }
                _ => {
                    word.plain &= quoted || !"*?[]{}!".contains(c);
                    word.text.push(c);
                    at += c.len_utf8();
                }
            }
        }
        self.odd |= quoted || word.text == "!";
        self.tokens.push(Token::Word(word));
        at
    }

    /// Each program with its arguments, and whether a pipe leads into the next one.
    fn commands(&self) -> Vec<(Vec<&Word>, bool)> {
        let mut all = vec![(Vec::new(), false)];
        let mut file = false;
        for token in &self.tokens {
            match token {
                Token::Word(_) if file => file = false,
                Token::Word(word) => {
                    if let Some((words, _)) = all.last_mut() {
                        words.push(word);
                    }
                }
                Token::Input => file = true,
                Token::Pipe | Token::Next => {
                    file = false;
                    if let Some((_, piped)) = all.last_mut() {
                        *piped = matches!(token, Token::Pipe);
                    }
                    all.push((Vec::new(), false));
                }
            }
        }
        all.retain(|(words, piped)| !words.is_empty() || *piped);
        all
    }
}

/// The words of a command that is only one program with its arguments.
pub fn words(command: &str) -> Option<Vec<String>> {
    let line = Line::read(command);
    if line.odd {
        return None;
    }
    line.tokens
        .into_iter()
        .map(|token| match token {
            Token::Word(word) => Some(word.text),
            _ => None,
        })
        .collect()
}

/// Programs that start the one named in their arguments.
const STARTERS: [&str; 13] = [
    "sudo",
    "doas",
    "env",
    "time",
    "nohup",
    "command",
    "exec",
    "nice",
    "timeout",
    "xargs",
    "stdbuf",
    "caffeinate",
    "rtk",
];
const SHELLS: [&str; 5] = ["sh", "bash", "zsh", "dash", "fish"];
/// Words of the shell that a program can follow.
const KEYWORDS: [&str; 7] = ["then", "do", "else", "if", "while", "{", "!"];

/// Whether this command already goes through Lyot. Its answer is what somebody asked for, even if
/// it is long.
pub fn runs_lyot(command: &str) -> bool {
    runs_lyot_at(command, 0)
}

fn runs_lyot_at(command: &str, depth: usize) -> bool {
    if depth > 4 || !command.to_ascii_lowercase().contains("lyot") {
        return false;
    }
    let line = Line::read(command);
    line.inside.iter().any(|c| runs_lyot_at(c, depth + 1))
        || line.commands().iter().any(|(words, _)| {
            let mut words = words
                .iter()
                .map(|w| w.text.as_str())
                .skip_while(|w| assigns(w) || KEYWORDS.contains(w));
            let Some(program) = words.next() else {
                return false;
            };
            let name = base(program);
            is_lyot(program)
                || STARTERS.contains(&name) && words.clone().any(is_lyot)
                || SHELLS.contains(&name) && words.any(|w| runs_lyot_at(w, depth + 1))
        })
}

/// The first program, for a label. Arguments can hold secrets, so nothing else is taken.
pub fn first_program(command: &str) -> Option<String> {
    let line = Line::read(command);
    let commands = line.commands();
    let (words, _) = commands.first()?;
    let word = words.iter().find(|w| !assigns(&w.text))?;
    Some(base(&word.text).to_owned())
}

/// The same command with its last program behind `wrapper`, and the name of that program.
/// Nothing if the command does not read structured data, or if any part of it is unclear.
pub fn wrapped(command: &str, wrapper: &str) -> Option<(String, String)> {
    let line = Line::read(command);
    if line.odd || runs_lyot(command) {
        return None;
    }
    let commands = line.commands();
    let (last, piped) = commands.last()?;
    if *piped
        || commands
            .iter()
            .any(|(words, _)| words.first().is_some_and(|w| base(&w.text) == "rtk"))
    {
        return None;
    }
    let assigned = last.iter().take_while(|w| assigns(&w.text)).count();
    if last[..assigned].iter().any(|w| w.text == "LYOT_DISABLED=1") {
        return None;
    }
    let (program, args) = last[assigned..].split_first()?;
    // An option that the shell still changes could be any option.
    if !program.plain
        || args
            .iter()
            .any(|w| w.text.starts_with('-') && !w.plain && !w.text.contains('='))
    {
        return None;
    }
    let name = base(&program.text);
    let args: Vec<&str> = args.iter().map(|w| w.text.as_str()).collect();
    reads(name, &args).then(|| {
        let (before, after) = command.split_at(program.start);
        (format!("{before}{wrapper} -- {after}"), name.to_owned())
    })
}

/// The value of an option, as in `-o json`, `-ojson`, `-o=json` and `--output=json`.
fn option<'a>(args: &[&'a str], names: &[&str]) -> Option<&'a str> {
    args.iter().enumerate().find_map(|(at, arg)| {
        names.iter().find_map(|name| {
            let rest = arg.strip_prefix(name)?;
            if rest.is_empty() {
                return args.get(at + 1).copied();
            }
            match rest.strip_prefix('=') {
                Some(value) => Some(value),
                None => (!name.starts_with("--") && name.len() == 2).then_some(rest),
            }
        })
    })
}

fn has(args: &[&str], names: &[&str]) -> bool {
    args.iter().any(|a| names.contains(a))
}

/// The words that are no options. A value of an option can be among them.
fn plain<'a>(args: &'a [&'a str]) -> impl Iterator<Item = &'a str> + Clone {
    args.iter().copied().filter(|a| !a.starts_with('-'))
}

/// Whether this program with these arguments only reads, and prints structured data.
///
/// `lyot wrap` would be harmless around others too. But some agents ask for approval only when
/// they do not know a command, so Lyot never touches one that changes something.
fn reads(program: &str, args: &[&str]) -> bool {
    let verbs = |known: &[&str]| plain(args).take(3).any(|a| known.contains(&a));
    let first = plain(args).next().unwrap_or_default();
    let structured = |value: Option<&str>| {
        value.is_some_and(|v| {
            matches!(
                v.trim_matches('"'),
                "json" | "yaml" | "{{json .}}" | "{{ json . }}"
            )
        })
    };
    match program {
        "gh" if first == "api" => only_gets(args),
        "gh" => {
            option(args, &["--json"]).is_some()
                && verbs(&[
                    "list", "view", "status", "checks", "search", "issues", "prs", "repos", "code",
                    "commits",
                ])
        }
        "glab" if first == "api" => only_gets(args),
        "glab" => {
            structured(option(args, &["--output", "-F"]))
                && verbs(&["list", "view", "get", "status"])
        }
        "curl" => fetches(args),
        "kubectl" | "oc" => {
            structured(option(args, &["-o", "--output"]))
                && verbs(&["get", "view", "version", "events", "api-resources"])
                && !has(args, &["-w", "--watch", "--watch-only"])
        }
        "helm" => match first {
            "get" | "show" | "template" => !has(args, &["--output-dir"]),
            "list" | "ls" | "status" | "search" | "history" | "repo" => {
                structured(option(args, &["-o", "--output"]))
                    && !verbs(&["add", "update", "remove", "index"])
            }
            _ => false,
        },
        "aws" => {
            let reading = [
                "describe-",
                "list-",
                "get-",
                "batch-get-",
                "lookup-",
                "search-",
            ];
            !matches!(
                option(args, &["--output"]),
                Some("text" | "table" | "yaml-stream")
            ) && plain(args)
                .skip(1)
                .any(|a| reading.iter().any(|r| a.starts_with(r)) || matches!(a, "scan" | "query"))
        }
        "gcloud" => {
            structured(option(args, &["--format"]))
                && plain(args).any(|a| {
                    matches!(a, "list" | "describe" | "read" | "info") || a.starts_with("get-")
                })
        }
        "az" => {
            !matches!(
                option(args, &["-o", "--output"]),
                Some("table" | "tsv" | "none")
            ) && plain(args).any(|a| {
                matches!(a, "list" | "show" | "query")
                    || a.starts_with("list-")
                    || a.starts_with("show-")
            })
        }
        "terraform" | "tofu" => {
            matches!(first, "show" | "output" | "providers" | "version")
                && has(args, &["-json", "--json"])
        }
        "docker" | "podman" | "nerdctl" => {
            if verbs(&["exec", "run", "rm", "create", "start", "stop"]) {
                return false;
            }
            let compose = first == "compose" || first == "stack";
            plain(args).take(2).any(|a| a == "inspect")
                || compose && verbs(&["config"]) && !has(args, &["-o", "--output", "-q", "--quiet"])
                || structured(option(args, &["--format"]))
                    && verbs(&[
                        "ps", "images", "ls", "list", "info", "version", "history", "search",
                    ])
        }
        "jq" | "xmllint" => !has(args, &["--output", "-o", "--shell"]),
        "yq" => !args.iter().any(|a| {
            a.starts_with("--in")
                || a.starts_with("--split")
                || a.starts_with('-') && !a.starts_with("--") && a.contains(['i', 's'])
        }),
        "npm" | "pnpm" | "yarn" => {
            has(args, &["--json"])
                && matches!(
                    first,
                    "ls" | "list"
                        | "view"
                        | "info"
                        | "show"
                        | "audit"
                        | "outdated"
                        | "why"
                        | "explain"
                        | "query"
                        | "search"
                )
                && !verbs(&["fix"])
        }
        "cargo" => first == "metadata",
        "go" => first == "list" && has(args, &["-json"]),
        "pip" | "pip3" => {
            first == "inspect" || first == "list" && structured(option(args, &["--format"]))
        }
        "cat" => {
            !args.is_empty()
                && args.iter().all(|a| {
                    let end = Path::new(a)
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or_default();
                    !a.starts_with('-')
                        && matches!(
                            end,
                            "json"
                                | "jsonl"
                                | "ndjson"
                                | "yaml"
                                | "yml"
                                | "xml"
                                | "toml"
                                | "csv"
                                | "tsv"
                        )
                })
        }
        _ => false,
    }
}

/// `gh api` and `glab api` send a GET unless they get a field or another method.
fn only_gets(args: &[&str]) -> bool {
    let method = option(args, &["-X", "--method"]);
    let sends = args.iter().any(|a| {
        a.starts_with("-f")
            || a.starts_with("-F")
            || ["--field", "--raw-field", "--input", "--form"]
                .iter()
                .any(|f| a.starts_with(f))
    });
    match method {
        Some(method) => method.eq_ignore_ascii_case("GET"),
        None => !sends,
    }
}

/// A `curl` that sends nothing and writes no file.
fn fetches(args: &[&str]) -> bool {
    const LONG: [&str; 15] = [
        "--output",
        "--remote-name",
        "--head",
        "--data",
        "--form",
        "--upload-file",
        "--config",
        "--no-buffer",
        "--cookie-jar",
        "--dump-header",
        "--json",
        "--quote",
        "--trace",
        "--create-dirs",
        "--mail-",
    ];
    if option(args, &["-X", "--request"]).is_some_and(|m| m != "GET") {
        return false;
    }
    args.iter().all(|arg| {
        if arg.starts_with("--") {
            return !LONG.iter().any(|l| arg.starts_with(l));
        }
        let Some(short) = arg.strip_prefix('-') else {
            return true;
        };
        for c in short.chars() {
            if "oOIdFTKNcDQ".contains(c) {
                return false;
            }
            // The rest of the word is the value of this one.
            if "HuAbemxXrwyYCEhPtUz".contains(c) {
                break;
            }
        }
        true
    }) && args.iter().any(|a| !a.starts_with('-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lyot(command: &str) -> Option<String> {
        wrapped(command, "lyot wrap").map(|(command, _)| command)
    }

    #[test]
    fn a_command_that_uses_lyot_is_known() {
        for yes in [
            "lyot replay abc123 --keep id",
            "/home/user/.local/bin/lyot show abc123 /0/id",
            "'/home/some one/bin/lyot' raw abc",
            "\"C:\\Program Files\\lyot.exe\" raw abc",
            "C:\\Users\\me\\.local\\lyot.exe raw abc",
            "& \"C:\\lyot.exe\" raw abc",
            "LYOT_WORKSPACE=test lyot try data.json",
            "gh api repos/o/r | lyot --keep id,name",
            "gh api repos/o/r |& lyot --keep id,name",
            "cd /tmp && lyot stats",
            "cd /tmp\nlyot stats",
            "sudo -u me lyot raw abc",
            "env A=1 lyot raw abc",
            "timeout 5 lyot raw abc",
            "x=$(lyot raw abc); echo $x",
            "echo \"$(lyot raw abc)\"",
            "echo `lyot raw abc`",
            "echo $(echo $(lyot raw abc))",
            "(cd x; lyot raw abc)",
            "for i in 1 2; do lyot raw $i; done",
            "if true; then lyot raw abc; fi",
            "bash -lc 'cd x && lyot raw abc'",
        ] {
            assert!(runs_lyot(yes), "{yes}");
        }
        for no in [
            "gh api repos/AgentOSS-org/lyot/actions/runs",
            "cat lyot.json",
            "cat lyot",
            "echo '| lyot'; gh api x",
            "echo \"| lyot\"",
            "grep lyot README.md",
            "cd ~/src/lyot && gh api x",
            "kubectl get pods -o json",
            "analyot raw",
            "",
        ] {
            assert!(!runs_lyot(no), "{no}");
        }
    }

    #[test]
    fn only_the_last_program_goes_behind_the_wrapper() {
        for (from, to) in [
            (
                "gh api repos/o/r/runs",
                "lyot wrap -- gh api repos/o/r/runs",
            ),
            (
                "kubectl get po -o json | jq .",
                "kubectl get po -o json | lyot wrap -- jq .",
            ),
            (
                "cd /x && A=1 B='2 3' gh api y",
                "cd /x && A=1 B='2 3' lyot wrap -- gh api y",
            ),
            (
                "curl -sS https://x.example/a.json 2>/dev/null",
                "lyot wrap -- curl -sS https://x.example/a.json 2>/dev/null",
            ),
            (
                "jq '.a | .b' < \"$F\"",
                "lyot wrap -- jq '.a | .b' < \"$F\"",
            ),
            ("gh api x;", "lyot wrap -- gh api x;"),
            (
                "/usr/bin/gh api \\\n  x",
                "lyot wrap -- /usr/bin/gh api \\\n  x",
            ),
            (
                "cat \"$DIR\"/a.json b.yaml",
                "lyot wrap -- cat \"$DIR\"/a.json b.yaml",
            ),
        ] {
            assert_eq!(lyot(from).as_deref(), Some(to));
        }
        assert_eq!(
            wrapped("a | /usr/bin/jq .", "l").map(|w| w.1).as_deref(),
            Some("jq")
        );
    }

    #[test]
    fn whatever_is_unclear_or_goes_elsewhere_stays_as_it_is() {
        for command in [
            "",
            "   ",
            "ls",
            "gh api x > out.json",
            "gh api x >> out.json",
            "gh api x 2>&1",
            "gh api x 2>err.txt",
            "gh api x &> out",
            "gh api x | tee out.json",
            "gh api x &",
            "gh api $(cat path)",
            "gh api `cat path`",
            "gh api \"$(cat path)\"",
            "cat <<EOF\n{}\nEOF",
            "jq . <<< '{}'",
            "jq . <(gh api x)",
            "(gh api x)",
            "{ gh api x; }",
            "! gh api x",
            "for i in a b; do gh api $i; done",
            "gh api x\ngh api y",
            "gh api 'x",
            "gh api \"x",
            "gh api x |",
            "gh api x # comment",
            "gh api $'x'",
            "sudo gh api x",
            "$CMD api x",
            "g* api x",
            "eval 'gh api x'",
            "lyot wrap -- gh api x",
            "gh api x | lyot --keep a",
            "lyot raw 1 | jq .",
            "rtk gh api x",
            "rtk gh api x | jq .",
            "LYOT_DISABLED=1 gh api x",
            "export A=1",
            "alias gh=x",
        ] {
            assert_eq!(lyot(command), None, "{command}");
        }
    }

    #[test]
    fn only_commands_that_read_are_wrapped() {
        for yes in [
            "gh api -X GET search/issues -f q=x",
            "gh api --paginate repos/o/r/issues",
            "gh pr list --json number,title",
            "gh search prs --json title foo",
            "glab api projects/1",
            "curl -fsSL -H 'Accept: application/json' https://x.example",
            "curl -X GET https://x.example",
            "kubectl -n x get pods -ojson",
            "kubectl get deploy a --output=yaml",
            "helm get values x",
            "helm list -o json",
            "aws ec2 describe-instances --region eu-west-1",
            "aws --profile p dynamodb scan --table-name t",
            "gcloud compute instances list --format=json",
            "az vm list",
            "terraform show -json plan.out",
            "docker inspect web",
            "docker container inspect web",
            "docker ps --format json",
            "docker ps --format '{{json .}}'",
            "docker compose config",
            "yq . a.yaml",
            "npm view react --json",
            "npm audit --json",
            "cargo metadata --format-version 1",
            "go list -json ./...",
            "cat a.json",
        ] {
            assert!(lyot(yes).is_some(), "{yes}");
        }
        for no in [
            "gh api x -f a=b",
            "gh api -XDELETE x",
            "gh api --method POST x",
            "gh api x --input body.json",
            "gh pr list",
            "gh pr create --json x",
            "curl -o out https://x.example",
            "curl -sSLo out https://x.example",
            "curl -O https://x.example/a.json",
            "curl -d '{}' https://x.example",
            "curl --data-raw '{}' https://x.example",
            "curl -XPOST https://x.example",
            "curl --request DELETE https://x.example",
            "curl -N https://x.example/stream",
            "curl -I https://x.example",
            "curl $\"x\" https://x.example",
            "kubectl get pods",
            "kubectl get pods -o wide",
            "kubectl delete pod x -o json",
            "kubectl get pods -o json -w",
            "aws ec2 terminate-instances --instance-ids i",
            "aws ec2 describe-instances --output text",
            "az vm delete",
            "az vm list -o table",
            "terraform apply -json",
            "docker run x inspect --format json",
            "yq -i '.a=1' a.yaml",
            "npm audit fix --json",
            "npm install --json",
            "cargo build",
            "cat a.txt",
            "cat -A a.json",
            "cat",
        ] {
            assert!(lyot(no).is_none(), "{no}");
        }
    }

    #[test]
    fn labels_never_hold_arguments() {
        let first = |c| first_program(c);
        assert_eq!(
            first("TOKEN=secret curl -H 'Authorization: x' https://y").as_deref(),
            Some("curl")
        );
        assert_eq!(first("'/opt/my tools/gh' api x").as_deref(), Some("gh"));
        assert_eq!(first("TOKEN='a b' gh api x").as_deref(), Some("gh"));
        assert_eq!(first(""), None);
    }

    #[test]
    fn words_of_one_program_only() {
        assert_eq!(
            words("'/a b/lyot' hook claude --min-tokens 5").unwrap(),
            ["/a b/lyot", "hook", "claude", "--min-tokens", "5"]
        );
        for no in [
            "a | b", "a; b", "a && b", "a > b", "a < b", "a $(b)", "a &", "a # b",
        ] {
            assert!(words(no).is_none(), "{no}");
        }
    }

    /// Any text at all, cut at any place, gets an answer.
    #[test]
    fn nothing_makes_it_panic() {
        let text = "é='x\\ \"$(a `b` ${c}) <&|;\n# é\\é 2>/dev/null \" gh api \u{1f600}\\";
        for (from, _) in text.char_indices() {
            for (to, _) in text.char_indices().filter(|(to, _)| *to >= from) {
                let part = &text[from..to];
                let _ = (
                    runs_lyot(part),
                    wrapped(part, "l"),
                    first_program(part),
                    words(part),
                );
            }
        }
    }
}
