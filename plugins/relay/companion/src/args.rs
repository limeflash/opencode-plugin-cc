//! Argument handling. Slash commands pass `"$ARGUMENTS"` as ONE argv element; when the argv after the
//! subcommand is exactly one element it is split shell-style, otherwise argv is used as is.

use std::collections::BTreeMap;
use std::ffi::OsString;

/// What a subcommand accepts.
#[derive(Debug, Clone, Default)]
pub struct Spec {
    /// Long names (without `--`) that take a value, e.g. `model`.
    pub values: &'static [&'static str],
    /// Long names that may repeat and take a value, e.g. `file`, `alias`.
    pub multi: &'static [&'static str],
    /// Boolean long names, e.g. `json`, `background`.
    pub flags: &'static [&'static str],
    /// Single-letter aliases, e.g. `('m', "model")`, `('C', "cwd")`.
    pub short: &'static [(char, &'static str)],
    /// Once the first positional is seen, everything after it is positional text (prompts, focus).
    pub free_text_after_first_positional: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Parsed {
    pub values: BTreeMap<String, String>,
    pub multi: BTreeMap<String, Vec<String>>,
    pub flags: Vec<String>,
    pub positionals: Vec<String>,
}

impl Parsed {
    pub fn value(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }
    pub fn all(&self, name: &str) -> &[String] {
        self.multi.get(name).map(Vec::as_slice).unwrap_or(&[])
    }
    pub fn flag(&self, name: &str) -> bool {
        self.flags.iter().any(|f| f == name)
    }
    /// Positionals joined with single spaces (prompt / focus text).
    pub fn text(&self) -> String {
        self.positionals.join(" ")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct UsageError(pub String);

impl std::fmt::Display for UsageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for UsageError {}

/// Split one raw `$ARGUMENTS` string like a POSIX shell (quotes, backslashes). Unbalanced quotes:
/// fall back to whitespace splitting rather than failing. Empty / whitespace-only → empty vec.
pub fn split_raw(raw: &str) -> Vec<String> {
    let mut lexer = Lexer::new(raw);
    let mut out = Vec::new();
    while let Some(token) = lexer.next_token() {
        match token {
            Ok((text, _)) => out.push(text),
            Err(start) => {
                out.extend(raw[start..].split_whitespace().map(str::to_owned));
                break;
            }
        }
    }
    out
}

/// Lazy POSIX-style word splitter over one raw string that remembers where each word starts, so
/// free text can be taken verbatim from the original instead of being re-joined from tokens.
struct Lexer<'a> {
    raw: &'a str,
    pos: usize,
}

impl<'a> Lexer<'a> {
    fn new(raw: &'a str) -> Self {
        Self { raw, pos: 0 }
    }

    /// Next word and its start offset; `Err(start)` when the word has an unbalanced quote.
    fn next_token(&mut self) -> Option<Result<(String, usize), usize>> {
        let rest = &self.raw[self.pos..];
        let skipped = rest.len() - rest.trim_start().len();
        self.pos += skipped;
        if self.pos >= self.raw.len() {
            return None;
        }
        let start = self.pos;
        let mut word = String::new();
        let mut chars = self.raw[start..].char_indices().peekable();
        let mut end = self.raw.len();
        while let Some((i, c)) = chars.next() {
            match c {
                c if c.is_whitespace() => {
                    end = start + i;
                    break;
                }
                '\'' => loop {
                    match chars.next() {
                        Some((_, '\'')) => break,
                        Some((_, ch)) => word.push(ch),
                        None => return Some(Err(start)),
                    }
                },
                '"' => loop {
                    match chars.next() {
                        Some((_, '"')) => break,
                        Some((_, '\\')) => match chars.next() {
                            Some((_, ch @ ('"' | '\\' | '$' | '`'))) => word.push(ch),
                            Some((_, ch)) => {
                                word.push('\\');
                                word.push(ch);
                            }
                            None => return Some(Err(start)),
                        },
                        Some((_, ch)) => word.push(ch),
                        None => return Some(Err(start)),
                    }
                },
                // Outside quotes a backslash escapes only what the shell would treat specially;
                // before anything else it is kept, so Windows paths (`C:\\Users\\me`) survive.
                '\\' => match chars.peek().map(|&(_, ch)| ch) {
                    Some(ch) if ch.is_whitespace() || "'\"\\$`".contains(ch) => {
                        word.push(ch);
                        chars.next();
                    }
                    _ => word.push('\\'),
                },
                c => word.push(c),
            }
        }
        self.pos = end;
        Some(Ok((word, start)))
    }
}

/// Free text taken verbatim from `raw[start..]`. A remainder that is one fully quoted word
/// (`"What's up?"`) is unquoted; anything else is kept exactly as typed — apostrophes, inner quotes
/// and spacing included — because it is a prompt, not shell syntax.
fn verbatim_tail(raw: &str, start: usize) -> String {
    let tail = raw[start..].trim();
    if tail.starts_with('\'') || tail.starts_with('"') {
        let mut lexer = Lexer::new(tail);
        if let (Some(Ok((word, _))), None) = (lexer.next_token(), lexer.next_token()) {
            return word;
        }
    }
    tail.to_owned()
}

/// Normalise argv and parse it against `spec`.
///
/// One argv element is a raw `$ARGUMENTS` string: options are split shell-style, and when the spec
/// takes free text, everything from the first positional word (or after `--`) is kept VERBATIM from
/// the raw string. Several argv elements were already split by a shell and are used as they are.
/// Supports `--name value`, `--name=value`, `-m value`, `--` (rest positional), and boolean flags.
/// Unknown `--flags` before free text are a [`UsageError`] naming the flag.
pub fn parse(argv: &[OsString], spec: &Spec) -> Result<Parsed, UsageError> {
    let mut out = Parsed::default();
    if let [raw] = argv {
        let raw = raw.to_string_lossy();
        let mut lexer = Lexer::new(&raw);
        let mut pending: Option<(String, Option<String>)> = None; // option waiting for its value
        while let Some(token) = lexer.next_token() {
            let (word, start) = match token {
                Ok(t) => t,
                Err(start) => {
                    // Unbalanced quote. Free text: keep the rest verbatim. Otherwise: whitespace words.
                    if spec.free_text_after_first_positional && pending.is_none() {
                        out.positionals.push(raw[start..].trim().to_owned());
                        return finish(out, pending);
                    }
                    let mut words = raw[start..].split_whitespace().map(str::to_owned);
                    if let Some((name, _)) = pending.take() {
                        let value = words
                            .next()
                            .ok_or_else(|| UsageError(format!("missing value for --{name}")))?;
                        store_value(&mut out, spec, name, value);
                    }
                    out.positionals.extend(words);
                    return Ok(out);
                }
            };
            if let Some((name, _)) = pending.take() {
                store_value(&mut out, spec, name, word);
                continue;
            }
            if word == "--" {
                if spec.free_text_after_first_positional {
                    let text = verbatim_tail(&raw, lexer.pos);
                    if !text.is_empty() {
                        out.positionals.push(text);
                    }
                } else {
                    while let Some(Ok((w, _))) = lexer.next_token() {
                        out.positionals.push(w);
                    }
                }
                return Ok(out);
            }
            match classify(&word, spec)? {
                Some((name, inline)) => {
                    if let Some(p) = apply_option(&mut out, spec, name, inline)? {
                        pending = Some(p);
                    }
                }
                None if spec.free_text_after_first_positional => {
                    out.positionals.push(verbatim_tail(&raw, start));
                    return Ok(out);
                }
                None => out.positionals.push(word),
            }
        }
        return finish(out, pending);
    }

    let mut iter = argv.iter().map(|x| x.to_string_lossy().into_owned());
    let mut positional = false;
    while let Some(arg) = iter.next() {
        if positional {
            out.positionals.push(arg);
            continue;
        }
        if arg == "--" {
            positional = true;
            continue;
        }
        match classify(&arg, spec)? {
            Some((name, inline)) => {
                if let Some((name, _)) = apply_option(&mut out, spec, name, inline)? {
                    let value = iter
                        .next()
                        .ok_or_else(|| UsageError(format!("missing value for --{name}")))?;
                    store_value(&mut out, spec, name, value);
                }
            }
            None => {
                out.positionals.push(arg);
                positional = spec.free_text_after_first_positional;
            }
        }
    }
    Ok(out)
}

/// `Some((name, inline value))` for an option word, `None` for a positional word.
fn classify(word: &str, spec: &Spec) -> Result<Option<(String, Option<String>)>, UsageError> {
    if let Some(long) = word.strip_prefix("--") {
        if long.is_empty() {
            return Ok(None);
        }
        let (name, value) = long
            .split_once('=')
            .map_or((long, None), |(a, b)| (a, Some(b.to_owned())));
        return Ok(Some((name.to_owned(), value)));
    }
    let mut chars = word.chars();
    if let (Some('-'), Some(ch), None) = (chars.next(), chars.next(), chars.next()) {
        return spec
            .short
            .iter()
            .find(|(c, _)| *c == ch)
            .map(|(_, n)| Some(((*n).to_owned(), None)))
            .ok_or_else(|| UsageError(format!("unknown option {word}")));
    }
    Ok(None)
}

/// Record a flag or a value option. Returns the option back when its value is the next word.
fn apply_option(
    out: &mut Parsed,
    spec: &Spec,
    name: String,
    inline: Option<String>,
) -> Result<Option<(String, Option<String>)>, UsageError> {
    if spec.flags.contains(&name.as_str()) {
        if inline.is_some() {
            return Err(UsageError(format!("option --{name} does not take a value")));
        }
        if !out.flags.contains(&name) {
            out.flags.push(name);
        }
        Ok(None)
    } else if spec.values.contains(&name.as_str()) || spec.multi.contains(&name.as_str()) {
        match inline {
            Some(value) => {
                store_value(out, spec, name, value);
                Ok(None)
            }
            None => Ok(Some((name, None))),
        }
    } else {
        Err(UsageError(format!("unknown option --{name}")))
    }
}

fn store_value(out: &mut Parsed, spec: &Spec, name: String, value: String) {
    if spec.multi.contains(&name.as_str()) {
        out.multi.entry(name).or_default().push(value);
    } else {
        out.values.insert(name, value);
    }
}

fn finish(out: Parsed, pending: Option<(String, Option<String>)>) -> Result<Parsed, UsageError> {
    match pending {
        Some((name, _)) => Err(UsageError(format!("missing value for --{name}"))),
        None => Ok(out),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FREE: Spec = Spec {
        values: &["model", "prompt-file"],
        multi: &["file"],
        flags: &["json", "write"],
        short: &[('m', "model"), ('C', "cwd")],
        free_text_after_first_positional: true,
    };
    const IDS: Spec = Spec {
        values: &["timeout-ms"],
        multi: &[],
        flags: &["all", "wait"],
        short: &[],
        free_text_after_first_positional: false,
    };

    fn raw(s: &str, spec: &Spec) -> Result<Parsed, UsageError> {
        parse(&[OsString::from(s)], spec)
    }

    #[test]
    fn unquoted_windows_paths_keep_their_backslashes() {
        let p = raw(r"--prompt-file C:\Users\me\spec.md", &FREE).expect("parses");
        assert_eq!(p.value("prompt-file"), Some(r"C:\Users\me\spec.md"));
        let p = raw(r"--prompt-file my\ spec.md", &FREE).expect("parses");
        assert_eq!(p.value("prompt-file"), Some("my spec.md"));
        let p = raw(r#"--prompt-file a\"b"#, &FREE).expect("parses");
        assert_eq!(p.value("prompt-file"), Some(r#"a"b"#));
    }

    #[test]
    fn parsing() {
        let p = raw("-m x --file=a --file b hello --unknown", &FREE).expect("parses");
        assert_eq!(p.value("model"), Some("x"));
        assert_eq!(p.all("file"), ["a", "b"]);
        assert_eq!(p.text(), "hello --unknown");
        assert!(raw("--bad", &FREE).is_err());
        assert_eq!(
            raw("--model", &FREE).unwrap_err().to_string(),
            "missing value for --model"
        );
        assert_eq!(split_raw("'broken quote"), ["'broken", "quote"]);
    }

    #[test]
    fn free_text_is_kept_verbatim() {
        // Two apostrophes would "balance" in a shell and get eaten; a prompt must survive intact.
        let p = raw("--model glm What's wrong with it's code?", &FREE).expect("parses");
        assert_eq!(p.value("model"), Some("glm"));
        assert_eq!(p.text(), "What's wrong with it's code?");

        let p = raw(r#"Explain "zero-copy"  and   'borrowing'"#, &FREE).expect("parses");
        assert_eq!(p.text(), r#"Explain "zero-copy"  and   'borrowing'"#);

        let p = raw("--write Don't touch $HOME; run `ls` | wc", &FREE).expect("parses");
        assert!(p.flag("write"));
        assert_eq!(p.text(), "Don't touch $HOME; run `ls` | wc");

        // A single fully quoted prompt is unquoted.
        let p = raw(r#"-m x "What's up?""#, &FREE).expect("parses");
        assert_eq!(p.text(), "What's up?");

        // `--` ends options; what follows is text even if it looks like a flag.
        let p = raw("--json -- --model is a flag name", &FREE).expect("parses");
        assert!(p.flag("json"));
        assert_eq!(p.value("model"), None);
        assert_eq!(p.text(), "--model is a flag name");
    }

    #[test]
    fn quoted_option_values_and_unicode() {
        let p = raw(
            r#"--model "my provider/model x" --file 'a b.txt' привет мир"#,
            &FREE,
        )
        .expect("parses");
        assert_eq!(p.value("model"), Some("my provider/model x"));
        assert_eq!(p.all("file"), ["a b.txt"]);
        assert_eq!(p.text(), "привет мир");
    }

    #[test]
    fn empty_and_whitespace_input() {
        for s in ["", "   ", "\t\n"] {
            let p = raw(s, &FREE).expect("parses");
            assert!(p.positionals.is_empty() && p.flags.is_empty());
        }
        assert!(split_raw("  ").is_empty());
    }

    #[test]
    fn non_free_text_specs_split_words() {
        let p = raw("task-abc --wait --timeout-ms=500", &IDS).expect("parses");
        assert_eq!(p.positionals, ["task-abc"]);
        assert!(p.flag("wait"));
        assert_eq!(p.value("timeout-ms"), Some("500"));
        assert_eq!(
            raw("--all=yes", &IDS).unwrap_err().to_string(),
            "option --all does not take a value"
        );
        assert_eq!(
            raw("-x", &IDS).unwrap_err().to_string(),
            "unknown option -x"
        );
    }

    #[test]
    fn pre_split_argv_is_used_as_is() {
        let argv: Vec<OsString> = ["--write", "-m", "p/m", "fix", "it's", "--now"]
            .into_iter()
            .map(OsString::from)
            .collect();
        let p = parse(&argv, &FREE).expect("parses");
        assert!(p.flag("write"));
        assert_eq!(p.value("model"), Some("p/m"));
        assert_eq!(p.text(), "fix it's --now");

        let argv: Vec<OsString> = ["--prompt-file", "-"]
            .into_iter()
            .map(OsString::from)
            .collect();
        assert_eq!(
            parse(&argv, &FREE).expect("parses").value("prompt-file"),
            Some("-")
        );
    }

    #[test]
    fn unbalanced_quote_in_option_area_degrades_gracefully() {
        let p = raw("--model glm it's", &FREE).expect("parses");
        assert_eq!(p.value("model"), Some("glm"));
        assert_eq!(p.text(), "it's");
        let p = raw("job-1 'oops", &IDS).expect("parses");
        assert_eq!(p.positionals, ["job-1", "'oops"]);
    }
}
