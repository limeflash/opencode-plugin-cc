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
                if let (Some(skip), Some(v)) = (rule.skip, c.name("value")) {
                    if skip(v.as_str()) {
                        return c[0].to_string();
                    }
                }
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
    /// Values for which the match is not a secret (numbers, booleans, plain identifiers).
    skip: Option<fn(&str) -> bool>,
}

fn is_benign(v: &str) -> bool {
    matches!(
        v.to_ascii_lowercase().as_str(),
        "" | "true" | "false" | "null" | "none" | "nil" | "undefined"
    )
}

fn is_numeric(v: &str) -> bool {
    v.chars().any(|c| c.is_ascii_digit()) && v.chars().all(|c| c.is_ascii_digit() || c == '.')
}

/// `session_token`, `generated_value`: a snake_case identifier is code, not a secret.
fn is_identifier(v: &str) -> bool {
    v.contains('_')
        && v.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
        && v.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn skip_basic(v: &str) -> bool {
    is_benign(v)
}

fn skip_upper(v: &str) -> bool {
    is_benign(v) || is_numeric(v)
}

fn skip_lower(v: &str) -> bool {
    is_benign(v) || is_numeric(v) || is_identifier(v)
}

fn skip_placeholder(v: &str) -> bool {
    v.starts_with(['$', '<', '{', '[', '%'])
}

/// Compiled once. Order matters: specific token shapes run before the generic assignment rules so
/// the hit is reported under its precise kind.
fn rules() -> &'static [Rule] {
    static RULES: std::sync::LazyLock<Vec<Rule>> = std::sync::LazyLock::new(|| {
        let exact = |kind, pattern: &str| Rule {
            kind,
            re: Regex::new(pattern).expect("constant regex"),
            keep: Keep::Nothing,
            skip: None,
        };
        let around = |kind, pattern: &str| Rule {
            kind,
            re: Regex::new(pattern).expect("constant regex"),
            keep: Keep::Around,
            skip: None,
        };
        let around_if = |kind, pattern: &str, skip: fn(&str) -> bool| Rule {
            skip: Some(skip),
            ..around(kind, pattern)
        };
        vec![
            exact(
                "private-key",
                r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----.*?-----END [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----",
            ),
            // A block whose END line is missing (a cut-off diff hunk): the BEGIN line and the
            // base64-looking lines after it, each optionally carrying a diff prefix.
            exact(
                "private-key",
                r"(?m)-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----[^\n]*(?:\n[+\- ]?[A-Za-z0-9+/=]{8,}[ \t\r]*$)*",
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
            around(
                "auth-header",
                r##"(?i)(?P<pre>\bAuthorization["']?[ \t]*[:=][ \t]*["']?(?:Bearer|Basic|Token)[ \t]+)(?P<value>[A-Za-z0-9._~+/=-]{4,})(?P<post>)"##,
            ),
            around_if(
                "url-password",
                r##"(?P<pre>\b[A-Za-z][A-Za-z0-9+.-]*://[^\s:/@'"]+:)(?P<value>[^\s@/'"]+)(?P<post>@)"##,
                skip_placeholder,
            ),
            around(
                "slack-webhook",
                r"(?P<pre>https://hooks\.slack\.com/services/T[A-Z0-9]+/B[A-Z0-9]+/)(?P<value>[A-Za-z0-9]{8,})(?P<post>)",
            ),
            around_if(
                "secret-flag",
                r##"(?mi)(?P<pre>(?:^|\s)--(?:api[_-]?key|access[_-]?token|auth[_-]?token|token|password|secret)(?:=|[ \t]+)["']?)(?P<value>[^\s'"$<\[\-][^\s'"]*)(?P<post>)"##,
                skip_basic,
            ),
            // `KEY_NAME=value` in env files, shell and CI config (also on `+`/`-` diff lines).
            // `$VAR` / `${VAR}` references and numbers are not secrets and are left alone, and an
            // already redacted value (`[REDACTED:…]`) is not counted twice.
            around_if(
                "secret-assignment",
                r##"(?m)(?P<pre>^[+\- ]?\s*(?:export\s+)?[A-Z0-9_]*(?:KEY|SECRET|TOKEN|PASSWORD|PASSWD|CREDENTIALS?)[A-Z0-9_]*[ \t]*=[ \t]*)(?P<value>[^\s'"#$<\[=][^\s'"#]{3,})(?P<post>)"##,
                skip_upper,
            ),
            // The same name in the middle of a line (`deploy with TOKEN=…`, `bash: export TOKEN=…`).
            around_if(
                "secret-assignment",
                r##"(?m)(?P<pre>(?:^|[^A-Za-z0-9_])(?:[A-Z0-9]+_)*(?:[A-Z0-9]*(?:SECRET|TOKEN|PASSWORD|PASSWD|CREDENTIALS?)[A-Z0-9]*|KEYS?|AUTH|[A-Z0-9]*(?:APIKEY|ACCESSKEY|PRIVATEKEY|SECRETKEY))(?:_[A-Z0-9]+)*=)(?P<value>[^\s'"#$<\[=(){}][^\s'"#;]{3,})(?P<post>)"##,
                skip_upper,
            ),
            // The same in any case and in YAML (`api_key: …`), for unmistakable names only. A value
            // is one bare word ending the assignment: code such as `token = get_token()` or a type
            // such as `secret: Option<String>,` has brackets or punctuation and is left alone, and
            // so is a plain identifier (`token = session_token`).
            around_if(
                "secret-assignment",
                r##"(?mi)(?P<pre>^[+\- ]?\s*(?:export\s+)?[a-z0-9_.-]*(?:api[_-]?key|access[_-]?key|private[_-]?key|secret|token|credentials?)[a-z0-9_.-]*\s*[=:]\s*)(?P<value>[^\s'"#$(){}\[\]<>,;][^\s'"#(){}\[\]<>,;]{7,})(?P<post>[ \t\r]|$)"##,
                skip_lower,
            ),
            // Passwords are often short (`DB_PASSWORD=hunter2`).
            around_if(
                "secret-assignment",
                r##"(?mi)(?P<pre>^[+\- ]?\s*(?:export\s+)?[a-z0-9_.-]*passw(?:or)?d[a-z0-9_.-]*\s*[=:]\s*)(?P<value>[^\s'"#$(){}\[\]<>,;][^\s'"#(){}\[\]<>,;]{3,})(?P<post>[ \t\r]|$)"##,
                skip_basic,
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
            // Quoted literal assigned to an UPPERCASE secret name: `API_KEY="abc123"`.
            around_if(
                "secret-assignment",
                r##"(?P<pre>[A-Z0-9_]*(?:API_?KEY|SECRET|TOKEN|PASSWORD|PASSWD|CREDENTIALS?)[A-Z0-9_]*["']?[ \t]*[:=][ \t]*["'])(?P<value>[^"'\s$<\[][^"'\s]{3,})(?P<post>["'])"##,
                skip_upper,
            ),
            // Quoted literal assigned to a secret-looking name in code or config, spaces included
            // when the closing quote is on the same line: `client_secret = "correct horse …"`.
            around_if(
                "secret-assignment",
                r##"(?i)(?P<pre>(?:api[_-]?key|apikey|secret|token|credentials?)[A-Za-z0-9_-]*["']?[ \t]*[:=][ \t]*")(?P<value>[^"\n\[$<][^"\n]{7,})(?P<post>")"##,
                skip_basic,
            ),
            around_if(
                "secret-assignment",
                r##"(?i)(?P<pre>(?:api[_-]?key|apikey|secret|token|credentials?)[A-Za-z0-9_-]*["']?[ \t]*[:=][ \t]*')(?P<value>[^'\n\[$<][^'\n]{7,})(?P<post>')"##,
                skip_basic,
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

    #[test]
    fn unterminated_private_key_is_redacted() {
        let r = redact(
            "head\n-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEAabcd\nAAAA1234bbbbcccc\nnext",
        );
        assert_eq!(r.text, "head\n[REDACTED:private-key]\nnext");
        let r = redact("@@ -1 +1 @@\n+-----BEGIN OPENSSH PRIVATE KEY-----\n+b3BlbnNzaC1rZXktdjEAAAAA\n+AAAAB3NzaC1yc2EAAAAD\n context line");
        assert_eq!(
            r.text,
            "@@ -1 +1 @@\n+[REDACTED:private-key]\n context line"
        );
        assert_eq!(kinds(&r), vec!["private-key"]);
    }

    #[test]
    fn auth_url_webhook_and_flag_secrets_are_redacted() {
        for (text, want) in [
            (
                "Authorization: Bearer abc123DEF456ghi789",
                "Authorization: Bearer [REDACTED:auth-header]",
            ),
            (
                "curl -H \"Authorization: Basic dXNlcjpwYXNzd29yZA==\" https://x.io",
                "curl -H \"Authorization: Basic [REDACTED:auth-header]\" https://x.io",
            ),
            (
                "postgres://admin:s3cr3tPass@db.example.com:5432/app",
                "postgres://admin:[REDACTED:url-password]@db.example.com:5432/app",
            ),
            (
                "tool --api-key sk_abc123 --verbose",
                "tool --api-key [REDACTED:secret-flag] --verbose",
            ),
            (
                "tool --password=hunter2 run",
                "tool --password=[REDACTED:secret-flag] run",
            ),
            ("x --token abcdef1234", "x --token [REDACTED:secret-flag]"),
            ("x --secret 'p4ss'", "x --secret '[REDACTED:secret-flag]'"),
        ] {
            assert_eq!(redact(text).text, want, "{text}");
        }
        // Assembled at run time: a literal webhook URL in the source trips GitHub's secret scanning.
        let hook = [
            "https://hooks.",
            "slack.com/services/",
            "T00000000/B00000000/",
        ]
        .concat();
        assert_eq!(
            redact(&format!("{hook}{}", "X".repeat(24))).text,
            format!("{hook}[REDACTED:slack-webhook]")
        );
        for text in [
            "Authorization: Bearer <token>",
            "https://user:${PASS}@host/x",
            "run --token $TOKEN --max-tokens 100",
        ] {
            assert_eq!(redact(text).text, text);
        }
    }

    #[test]
    fn name_parts_not_substrings_decide() {
        for text in [
            "deploy AUTHOR=johnsmith now",
            "x MONKEY=bananas123 y",
            "x KEYBOARD_LAYOUT=dvorak y",
        ] {
            assert_eq!(redact(text).text, text, "{text}");
        }
        for text in [
            "deploy AUTH_TOKEN=abc123456789 now",
            "x STRIPE_KEY=abcd1234wxyz y",
            "x MY_APIKEY=abcd1234wxyz y",
            "x GITHUB_AUTH=abcd1234wxyz y",
        ] {
            assert_ne!(redact(text).text, text, "{text}");
        }
    }

    #[test]
    fn unanchored_env_assignments_are_redacted() {
        for (text, want) in [
            (
                "deploy with TOKEN=abc123456789",
                "deploy with TOKEN=[REDACTED:secret-assignment]",
            ),
            (
                "bash: export TOKEN=abc123456789 foo",
                "bash: export TOKEN=[REDACTED:secret-assignment] foo",
            ),
            ("API_KEY=abc123", "API_KEY=[REDACTED:secret-assignment]"),
            (
                "API_KEY=\"abc123\"",
                "API_KEY=\"[REDACTED:secret-assignment]\"",
            ),
        ] {
            assert_eq!(redact(text).text, want, "{text}");
        }
        for text in [
            "MAX_TOKENS=4096",
            "run with MAX_TOKENS=4096 now",
            "DEBUG_KEY=true",
            "os.environ[\"API_KEY\"]",
            "API_KEY=<your key>",
        ] {
            assert_eq!(redact(text).text, text, "{text}");
        }
    }

    #[test]
    fn quoted_secret_with_spaces_is_redacted() {
        let r = redact(r#"client_secret = "correct horse battery staple""#);
        assert_eq!(r.text, r#"client_secret = "[REDACTED:secret-assignment]""#);
        let r = redact("secret: 'correct horse battery'");
        assert_eq!(r.text, "secret: '[REDACTED:secret-assignment]'");
    }

    #[test]
    fn specific_kind_is_counted_once() {
        let r = redact(concat!(
            "GITHUB_TOKEN=gh",
            "p_aBcDeFgHiJkLmNoPqRsTuVwXyZ0123456789"
        ));
        assert_eq!(r.text, "GITHUB_TOKEN=[REDACTED:github-token]");
        assert_eq!(r.hits, vec![("github-token".to_string(), 1)]);
        assert_eq!(r.total(), 1);
    }

    #[test]
    fn identifier_values_are_not_secrets_but_mixed_values_are() {
        for text in ["token = session_token", "secret = generated_value"] {
            assert_eq!(redact(text).text, text, "{text}");
        }
        assert_eq!(
            redact("token = a8Fk29dLq0").text,
            "token = [REDACTED:secret-assignment]"
        );
    }
}
