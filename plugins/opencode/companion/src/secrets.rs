//! Redaction of credentials before any text is sent to a model.
use regex::{Captures, Regex};
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Redacted {
    pub text: String,
    pub hits: Vec<(String, usize)>,
}
impl Redacted {
    pub fn total(&self) -> usize {
        self.hits.iter().map(|(_, n)| n).sum()
    }
    pub fn notice(&self) -> Option<String> {
        let n = self.total();
        (n > 0).then(|| {
            format!(
                "{} secret{} redacted before sending ({})",
                n,
                if n == 1 { "" } else { "s" },
                self.hits
                    .iter()
                    .map(|(k, _)| k.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
    }
}
pub fn redact(text: &str) -> Redacted {
    let mut out = Redacted {
        text: text.into(),
        hits: vec![],
    };
    for rule in rules() {
        let mut count = 0;
        out.text = rule
            .re
            .replace_all(&out.text, |c: &Captures<'_>| {
                count += 1;
                match rule.keep {
                    // Keep the key and the quotes around the value; replace only the value.
                    Keep::Around => format!(
                        "{}[REDACTED:{}]{}",
                        c.name("pre").map_or("", |m| m.as_str()),
                        rule.kind,
                        c.name("post").map_or("", |m| m.as_str())
                    ),
                    Keep::Nothing => format!("[REDACTED:{}]", rule.kind),
                }
            })
            .into_owned();
        if count > 0 {
            match out.hits.iter_mut().find(|(k, _)| k == rule.kind) {
                Some((_, n)) => *n += count,
                None => out.hits.push((rule.kind.into(), count)),
            }
        }
    }
    out
}

enum Keep {
    Nothing,
    Around,
}

struct Rule {
    kind: &'static str,
    re: Regex,
    keep: Keep,
}

/// Compiled once. Order matters: specific token shapes run before the generic assignment rules so
/// the hit is reported under its precise kind.
fn rules() -> &'static [Rule] {
    static RULES: std::sync::LazyLock<Vec<Rule>> = std::sync::LazyLock::new(|| {
        let exact = |kind, pattern: &str| Rule {
            kind,
            re: Regex::new(pattern).expect("constant regex"),
            keep: Keep::Nothing,
        };
        let around = |kind, pattern: &str| Rule {
            kind,
            re: Regex::new(pattern).expect("constant regex"),
            keep: Keep::Around,
        };
        vec![
            exact(
                "private-key",
                r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----.*?-----END [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----",
            ),
            exact("aws-access-key", r"\b(?:AKIA|ASIA)[A-Z0-9]{16}\b"),
            exact(
                "github-token",
                r"\b(?:gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{40,})",
            ),
            exact("anthropic-key", r"\bsk-ant-[A-Za-z0-9_-]{20,}"),
            exact("openai-key", r"\bsk-(?:proj-|svcacct-)?[A-Za-z0-9_-]{20,}"),
            exact("google-api-key", r"\bAIza[0-9A-Za-z_-]{35,}"),
            exact("slack-token", r"\bxox[abposr]-[A-Za-z0-9-]{10,}"),
            exact("stripe-key", r"\b[sr]k_(?:live|test)_[A-Za-z0-9]{16,}"),
            exact(
                "jwt",
                r"\beyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}",
            ),
            // `KEY_NAME=value` in env files, shell and CI config (also on `+`/`-` diff lines).
            // `$VAR` / `${VAR}` references are not secrets and are left alone.
            around(
                "secret-assignment",
                r##"(?m)(?P<pre>^[+\- ]?\s*(?:export\s+)?[A-Z0-9_]*(?:KEY|SECRET|TOKEN|PASSWORD|PASSWD|CREDENTIALS?)[A-Z0-9_]*\s*=\s*)(?P<value>[^\s'"#$][^\s'"#]{7,})(?P<post>)"##,
            ),
            // The same in any case and in YAML (`api_key: …`), for unmistakable names only. A value
            // is one bare word ending the assignment: code such as `token = get_token()` or a type
            // such as `secret: Option<String>,` has brackets or punctuation and is left alone.
            around(
                "secret-assignment",
                r##"(?mi)(?P<pre>^[+\- ]?\s*(?:export\s+)?[a-z0-9_.-]*(?:api[_-]?key|access[_-]?key|private[_-]?key|secret|token|credentials?)[a-z0-9_.-]*\s*[=:]\s*)(?P<value>[^\s'"#$(){}\[\]<>,;][^\s'"#(){}\[\]<>,;]{7,})(?P<post>[ \t\r]|$)"##,
            ),
            // Passwords are often short (`DB_PASSWORD=hunter2`).
            around(
                "secret-assignment",
                r##"(?mi)(?P<pre>^[+\- ]?\s*(?:export\s+)?[a-z0-9_.-]*passw(?:or)?d[a-z0-9_.-]*\s*[=:]\s*)(?P<value>[^\s'"#$(){}\[\]<>,;][^\s'"#(){}\[\]<>,;]{3,})(?P<post>[ \t\r]|$)"##,
            ),
            // A quoted password or passphrase, spaces included.
            around(
                "secret-assignment",
                r##"(?i)(?P<pre>(?:passw(?:or)?d|passphrase)[A-Za-z0-9_-]*["']?\s*[:=]\s*")(?P<value>[^"\n\[][^"\n]{3,})(?P<post>")"##,
            ),
            around(
                "secret-assignment",
                r##"(?i)(?P<pre>(?:passw(?:or)?d|passphrase)[A-Za-z0-9_-]*["']?\s*[:=]\s*')(?P<value>[^'\n\[][^'\n]{3,})(?P<post>')"##,
            ),
            // Quoted literal assigned to a secret-looking name in code or config:
            // `password = "…"`, `"apiKey": "…"`, `client_secret: '…'`.
            around(
                "secret-assignment",
                r##"(?i)(?P<pre>(?:api[_-]?key|apikey|secret|token|passw(?:or)?d|credentials?)[A-Za-z0-9_-]*["']?\s*[:=]\s*["'])(?P<value>[^"'\s\[][^"'\s]{7,})(?P<post>["'])"##,
            ),
        ]
    });
    &RULES
}
#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(r: &Redacted) -> Vec<&str> {
        r.hits.iter().map(|(k, _)| k.as_str()).collect()
    }

    #[test]
    fn token_shapes_are_redacted() {
        let cases = [
            (concat!("AK", "IAABCDEFGHIJKLMNOP"), "aws-access-key"),
            (
                concat!("gh", "p_aBcDeFgHiJkLmNoPqRsTuVwXyZ0123456789"),
                "github-token",
            ),
            (
                concat!("github", "_pat_11ABCDEFG0123456789_abcdefghijklmnopqrstuvwxyz0123456789ABCD"),
                "github-token",
            ),
            (concat!("sk-", "ant-api03-abcdefghijklmnopqrstuvwxyz"), "anthropic-key"),
            (concat!("sk-", "proj-abcdefghijklmnopqrstuvwxyz012345"), "openai-key"),
            (concat!("AI", "zaSyA-abcdefghijklmnopqrstuvwxyz012345"), "google-api-key"),
            (concat!("xo", "xb-1234567890-abcdefghij"), "slack-token"),
            (concat!("sk", "_live_abcdefghijklmnop1234"), "stripe-key"),
            (
                "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U",
                "jwt",
            ),
        ];
        for (secret, kind) in cases {
            let r = redact(&format!("value: {secret} end"));
            assert_eq!(kinds(&r), vec![kind], "{secret}");
            assert!(!r.text.contains(secret), "{secret} leaked");
            assert_eq!(r.text, format!("value: [REDACTED:{kind}] end"));
        }
    }

    #[test]
    fn private_key_block_is_removed_whole() {
        let text = "a\n-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\nAAAA\n-----END OPENSSH PRIVATE KEY-----\nz";
        let r = redact(text);
        assert_eq!(r.text, "a\n[REDACTED:private-key]\nz");
    }

    #[test]
    fn env_and_quoted_assignments_keep_the_key() {
        let r = redact("AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY\n");
        assert_eq!(
            r.text,
            "AWS_SECRET_ACCESS_KEY=[REDACTED:secret-assignment]\n"
        );

        let r = redact("+export DB_PASSWORD=hunter2hunter2hunter2\n");
        assert_eq!(r.text, "+export DB_PASSWORD=[REDACTED:secret-assignment]\n");

        let r = redact(r#"  "apiKey": "abcd1234efgh5678ijkl","#);
        assert_eq!(r.text, r#"  "apiKey": "[REDACTED:secret-assignment]","#);

        let r = redact("password = 'correct-horse-battery'");
        assert_eq!(r.text, "password = '[REDACTED:secret-assignment]'");

        for (text, want) in [
            (
                "api_key=abcd1234efgh5678",
                "api_key=[REDACTED:secret-assignment]",
            ),
            (
                "  api_key: abcd1234efgh5678",
                "  api_key: [REDACTED:secret-assignment]",
            ),
            (
                "DB_PASSWORD=hunter2",
                "DB_PASSWORD=[REDACTED:secret-assignment]",
            ),
            // CRLF files.
            (
                "api_key: abcdefghij\r\ndb_password: hunter2\r\n",
                "api_key: [REDACTED:secret-assignment]\r\ndb_password: [REDACTED:secret-assignment]\r\n",
            ),
            (
                r#"password = "correct horse battery staple""#,
                r#"password = "[REDACTED:secret-assignment]""#,
            ),
        ] {
            assert_eq!(redact(text).text, want, "{text}");
        }
    }

    #[test]
    fn ordinary_code_is_untouched() {
        for text in [
            "let token = get_token();",
            "password: String,",
            "let password = hash_password_with_salt(input, salt);",
            "GITHUB_TOKEN=${{ secrets.GITHUB_TOKEN }}",
            "export API_KEY=$API_KEY",
            "token = 'short'",
            "fn secret_santa() {}",
            "password = hash_password_with_salt(input, salt)",
            "    password: String,",
            "    token: Option<String>,",
            "api_key = os.environ[\"API_KEY\"]",
            "secret: config.get(name)",
            "skip-ahead and sk-short",
        ] {
            let r = redact(text);
            assert_eq!(r.text, text);
            assert_eq!(r.total(), 0, "{text}");
            assert_eq!(r.notice(), None);
        }
    }

    #[test]
    fn notice_counts_every_hit() {
        let r = redact(concat!(
            "AK",
            "IAABCDEFGHIJKLMNOP AK",
            "IAZZZZZZZZZZZZZZZZ password = \"abcdefghijklmnop\""
        ));
        assert_eq!(r.total(), 3, "{:?} {}", r.hits, r.text);
        assert_eq!(
            r.notice().as_deref(),
            Some("3 secrets redacted before sending (aws-access-key, secret-assignment)")
        );
    }
}
