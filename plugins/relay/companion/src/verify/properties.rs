//! Rules on random input. A failure prints the smallest input found.

use std::collections::BTreeMap;

use proptest::prelude::*;

use crate::state::{CodexPrefs, Prefs};
use crate::{args, codex, hook, process, review, secrets, state, worktree};

/// Splits a Windows command line as `CommandLineToArgvW` documents it.
fn windows_split(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = line.chars().peekable();
    loop {
        while chars.next_if(|c| [' ', '\t'].contains(c)).is_some() {}
        if chars.peek().is_none() {
            return out;
        }
        let mut arg = String::new();
        let mut quoted = false;
        loop {
            let mut backslashes = 0;
            while chars.next_if_eq(&'\\').is_some() {
                backslashes += 1;
            }
            if chars.next_if_eq(&'"').is_some() {
                arg.push_str(&"\\".repeat(backslashes / 2));
                if backslashes % 2 == 1 {
                    arg.push('"');
                } else {
                    quoted = !quoted;
                }
                continue;
            }
            arg.push_str(&"\\".repeat(backslashes));
            match chars.next() {
                None => break,
                Some(' ' | '\t') if !quoted => break,
                Some(c) => arg.push(c),
            }
        }
        out.push(arg);
    }
}

/// Text that is hard on quoting and parsing.
fn tricky() -> impl Strategy<Value = String> {
    prop_oneof![
        any::<String>(),
        r#"[ab \t\n'"\\$`%!&|;(){}*=\-яё]{0,16}"#,
        r#"[\\" ]{0,8}"#,
    ]
}

/// A key of a known kind. The letters are random.
fn planted_key() -> impl Strategy<Value = String> {
    prop_oneof![
        "AKIA[A-Z0-9]{16}",
        "ghp_[A-Za-z0-9]{36}",
        "github_pat_[A-Za-z0-9_]{50}",
        "sk-ant-[A-Za-z0-9]{40}",
        "sk-proj-[A-Za-z0-9]{40}",
        "AIza[0-9A-Za-z]{35}",
        "xoxb-[A-Za-z0-9]{20}",
        "sk_live_[A-Za-z0-9]{24}",
        r"eyJ[A-Za-z0-9]{12}\.eyJ[A-Za-z0-9]{12}\.[A-Za-z0-9]{20}",
    ]
}

/// Text around a key that ends with, or starts with, something that is not part of a word.
fn before() -> impl Strategy<Value = String> {
    (
        any::<String>(),
        prop::sample::select(vec![
            " ", "\n", "\"", "'", "=", ":", "(", "`", ",", "\n+", "\n-", "KEY=", "Bearer ", "/",
            "@", "я ",
        ]),
    )
        .prop_map(|(text, edge)| text + edge)
}

fn after() -> impl Strategy<Value = String> {
    (
        prop::sample::select(vec![
            "", " ", "\n", "\"", "'", ",", ")", ";", "`", "/", "@", "\\n", " я",
        ]),
        any::<String>(),
    )
        .prop_filter_map("a letter would continue the key", |(edge, text)| {
            (!edge.is_empty() || text.is_empty()).then(|| edge.to_owned() + &text)
        })
}

fn small_map() -> impl Strategy<Value = BTreeMap<String, String>> {
    prop::collection::btree_map("[a-d]", "[xyz]", 0..4)
}

fn prefs() -> impl Strategy<Value = Prefs> {
    let word = || prop::option::of("[xyz]");
    (
        (word(), word(), small_map()),
        (word(), word(), small_map(), prop::option::of(1..4_u64)),
    )
        .prop_map(
            |((default_model, gate_model, aliases), (model, effort, env, command_timeout))| Prefs {
                default_model,
                gate_model,
                aliases,
                models_cache: None,
                codex: CodexPrefs {
                    model,
                    effort,
                    env,
                    command_timeout,
                },
            },
        )
}

/// What must come out for one value: the writer's change, or else what is there now.
fn merged<T: PartialEq + Clone>(current: &T, before: &T, after: &T) -> T {
    if before == after { current } else { after }.clone()
}

fn merged_map(
    current: &BTreeMap<String, String>,
    before: &BTreeMap<String, String>,
    after: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    ["a", "b", "c", "d"]
        .into_iter()
        .filter_map(|name| {
            let value = merged(&current.get(name), &before.get(name), &after.get(name))?;
            Some((name.to_owned(), value.clone()))
        })
        .collect()
}

proptest! {
    #[test]
    fn windows_arguments_arrive_as_they_were(words in prop::collection::vec(tricky(), 1..5)) {
        let line: Vec<String> = words.iter().map(|w| process::windows_quote(w)).collect();
        prop_assert_eq!(windows_split(&line.join(" ")), words);
    }

    #[test]
    fn shell_words_arrive_as_they_were(words in prop::collection::vec(tricky(), 1..5)) {
        for quote in [hook::shell_quote as fn(&str) -> String, worktree::shell_quote] {
            let line: Vec<String> = words.iter().map(|w| quote(w)).collect();
            prop_assert_eq!(args::split_raw(&line.join(" ")), words.clone());
        }
    }

    #[test]
    fn a_planted_key_never_gets_through(before in before(), key in planted_key(), after in after()) {
        let out = secrets::redact(&format!("{before}{key}{after}"));
        prop_assert!(!out.text.contains(&key), "{}", out.text);
        prop_assert!(out.total() > 0);
    }

    #[test]
    fn a_change_made_meanwhile_is_not_lost(current in prefs(), before in prefs(), after in prefs()) {
        let want = Prefs {
            default_model: merged(&current.default_model, &before.default_model, &after.default_model),
            gate_model: merged(&current.gate_model, &before.gate_model, &after.gate_model),
            aliases: merged_map(&current.aliases, &before.aliases, &after.aliases),
            models_cache: None,
            codex: CodexPrefs {
                model: merged(&current.codex.model, &before.codex.model, &after.codex.model),
                effort: merged(&current.codex.effort, &before.codex.effort, &after.codex.effort),
                env: merged_map(&current.codex.env, &before.codex.env, &after.codex.env),
                command_timeout: merged(
                    &current.codex.command_timeout,
                    &before.codex.command_timeout,
                    &after.codex.command_timeout,
                ),
            },
        };
        prop_assert_eq!(state::merge_prefs(current, &before, after), want);
    }

    /// Only members of the dead worker's group that are one of our programs are ever chosen.
    #[test]
    fn a_foreign_process_is_never_chosen(
        table in prop::collection::vec(
            (5_000_000..5_000_010_u32, 5_000_000..5_000_004_u32, prop::sample::select(vec![
                ("opencode run --format json", true),
                ("/opt/bin/opencode", true),
                ("/x/relay-companion task-worker --job-id j", true),
                ("codex exec --sandbox read-only --json --skip-git-repo-check -m m -", true),
                ("codex", false),
                ("codex exec --json fix it", false),
                ("vim opencode", false),
                ("/opt/opencode-old/bin/node relay-companion", false),
                ("", false),
            ])),
            0..12,
        ),
        group in 5_000_000..5_000_004_u32,
    ) {
        let text: String = table
            .iter()
            .map(|(pid, pgid, (command, _))| format!("{pid} {pgid} {command}\n"))
            .collect();
        let want: Vec<u32> = table
            .iter()
            .filter(|(_, pgid, (_, ours))| *pgid == group && *ours)
            .map(|(pid, _, _)| *pid)
            .collect();
        prop_assert_eq!(process::group_members(&text, group), want);
    }

    /// Exactly the processes below the root, each once, even if the table has a cycle.
    #[cfg(unix)]
    #[test]
    fn a_process_tree_has_only_descendants(
        parents in prop::collection::btree_map(1..12_u32, 1..12_u32, 0..12),
        root in 1..12_u32,
    ) {
        let table: String = parents.iter().map(|(p, pp)| format!("{p} {pp}\n")).collect();
        let below = |mut pid: u32| {
            (0..12).any(|_| {
                parents.get(&pid).is_some_and(|&parent| {
                    pid = parent;
                    parent == root
                })
            })
        };
        let mut want: Vec<u32> = parents.keys().copied().filter(|&p| p != root && below(p)).collect();
        want.push(root);
        want.sort_unstable();
        let mut got = process::descendants_from_table(root, &table);
        got.sort_unstable();
        prop_assert_eq!(got, want);
    }

    /// However it is written, a variable the plugin sets itself or a credential is refused.
    #[test]
    fn reserved_and_secret_variables_are_refused(
        name in prop::sample::select(vec!["temp", "tmp", "tmpdir", "codex_home", "my_api_key", "gh_token"]),
        upper in any::<u16>(),
        value in any::<String>(),
    ) {
        let name: String = name
            .chars()
            .enumerate()
            .map(|(i, c)| if (upper >> i) & 1 == 1 { c.to_ascii_uppercase() } else { c })
            .collect();
        let text = format!("{name}={value}");
        prop_assert!(codex::parse_env(&text).is_err());
    }

    #[test]
    fn a_broken_answer_is_an_error_not_a_crash(text in tricky(), cut in any::<prop::sample::Index>()) {
        let _ = review::parse(&text);
        let whole = r#"{"verdict":"approve","summary":"ok {\"}","findings":[],"next_steps":[]}"#;
        prop_assert!(review::parse(&whole[..cut.index(whole.len())]).is_err());
    }
}
