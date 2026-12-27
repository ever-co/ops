// SPDX-License-Identifier: Apache-2.0
//! Secret patterns (connector-gateway-spec §11.1): **inbound** text is redacted before it is stored or delivered
//! (`[REDACTED:<name>]`; the original lives only in the encrypted raw payload for 72 h); an **outbound** payload that
//! matches is **blocked** — never "redact and send".

use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

/// The patterns, in order (a later pattern sees the text with the earlier ones' matches already replaced).
/// `password_assignment`, `high_entropy` and `held_secrets` are computed (below), not plain patterns.
const PATTERNS: [(&str, &str); 13] = [
    (
        "private_key",
        r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]+?-----END [A-Z ]*PRIVATE KEY-----",
    ),
    ("aws_access_key", r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b"),
    (
        "aws_secret",
        r"(?i)aws.{0,20}(?:secret|key).{0,5}[:=]\s*[A-Za-z0-9/+=]{40}",
    ),
    (
        "github_token",
        r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{36,255}\b|\bgithub_pat_[A-Za-z0-9_]{60,255}\b",
    ),
    (
        "slack_token",
        r"\bxox[abposr]-[A-Za-z0-9-]{10,}\b|\bxoxe\.xox[bp]-[A-Za-z0-9-]{10,}\b|https://hooks\.slack\.com/services/[A-Z0-9/]+",
    ),
    // Linear personal API keys and OAuth access tokens
    ("linear_token", r"\blin_(?:api|oauth)_[A-Za-z0-9]{32,}\b"),
    (
        "stripe",
        r"\b(?:sk|rk)_(?:live|test)_[A-Za-z0-9]{16,}\b|\bwhsec_[A-Za-z0-9+/=]{20,}",
    ),
    (
        "llm_keys",
        r"\bsk-ant-[A-Za-z0-9_-]{20,}|\bsk-(?:proj-)?[A-Za-z0-9_-]{32,}|\bAIza[0-9A-Za-z_-]{35}\b",
    ),
    ("telegram_bot_token", r"\b\d{8,10}:[A-Za-z0-9_-]{35}\b"),
    (
        "discord_token",
        r"\b[MN][A-Za-z\d]{23,25}\.[\w-]{6}\.[\w-]{27,38}\b",
    ),
    (
        "jwt",
        r"\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}",
    ),
    (
        "url_credentials",
        r"\b[a-z][a-z0-9+.-]*://[^\s:/@]+:[^\s@/]+@",
    ),
    (
        "our_keys",
        r"\b(?:ops_live|ops_test|ops_staff|ops_prov|et_live|et_test|ever_live|ew_live|ew_int|plane_api)_[A-Za-z0-9]{16,}",
    ),
];

/// Every pattern compiled, or the name of the first that does not compile.
fn compile(
    patterns: &[(&'static str, &str)],
) -> Result<Vec<(&'static str, Regex)>, (&'static str, regex::Error)> {
    patterns
        .iter()
        .map(|(name, re)| Regex::new(re).map(|r| (*name, r)).map_err(|e| (*name, e)))
        .collect()
}

fn compiled() -> &'static [(&'static str, Regex)] {
    static C: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    // fail closed: a pattern that does not compile stops the scan, never silently narrows it
    C.get_or_init(|| {
        compile(&PATTERNS).unwrap_or_else(|(name, e)| {
            unreachable!("the secret pattern {name} does not compile: {e}")
        })
    })
}

fn candidates() -> &'static Regex {
    static C: OnceLock<Option<Regex>> = OnceLock::new();
    C.get_or_init(|| Regex::new(r"[A-Za-z0-9+/=_\-]{32,}").ok())
        .as_ref()
        .unwrap_or_else(|| unreachable!("a fixed pattern compiles"))
}

fn near_word() -> &'static Regex {
    static C: OnceLock<Option<Regex>> = OnceLock::new();
    C.get_or_init(|| Regex::new(r"(?i)key|token|secret|bearer").ok())
        .as_ref()
        .unwrap_or_else(|| unreachable!("a fixed pattern compiles"))
}

fn assignment() -> &'static Regex {
    static C: OnceLock<Option<Regex>> = OnceLock::new();
    C.get_or_init(|| {
        Regex::new(r#"(?i)\b(?:pass(?:word)?|pwd|secret|token|api[_-]?key)\s*[:=]\s*["']?([^\s"',;)]{8,})"#).ok()
    })
    .as_ref()
    .unwrap_or_else(|| unreachable!("a fixed pattern compiles"))
}

/// The byte ranges of values assigned to a password-like name (`password: Tr0ub4dor&3`): at least 8 characters
/// mixing letters with digits or symbols — so `token: String` or `secret = config.secret` in code is not one.
fn assignment_spans(text: &str) -> Vec<(usize, usize)> {
    assignment()
        .captures_iter(text)
        .filter_map(|c| c.get(1))
        .filter(|m| {
            let v = m.as_str();
            let letters = v.chars().any(char::is_alphabetic);
            let other = v
                .chars()
                .any(|c| c.is_ascii_digit() || "!@#%^&*+=?~".contains(c));
            // an expression or a placeholder in code, not a value (`stored.clone()`, `{token}`, `$1`, `<secret>`)
            let code_like = v.contains("::") || v.chars().any(|c| "(){}[]<>$".contains(c));
            letters && other && !code_like
        })
        .map(|m| (m.start(), m.end()))
        .collect()
}

/// Shannon entropy in bits per character.
#[must_use]
pub fn entropy(s: &str) -> f64 {
    let mut counts = [0u32; 256];
    let mut n = 0u32;
    for b in s.bytes() {
        counts[usize::from(b)] += 1;
        n += 1;
    }
    if n == 0 {
        return 0.0;
    }
    let n = f64::from(n);
    counts
        .iter()
        .filter(|c| **c > 0)
        .map(|c| {
            let p = f64::from(*c) / n;
            -p * p.log2()
        })
        .sum()
}

/// The byte ranges of high-entropy tokens (≥ 32 characters mixing digits and letters, ≥ 4.0 bits per character, not a
/// path) within 20 characters of `key`, `token`, `secret` or `bearer`.
fn high_entropy_spans(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for m in candidates().find_iter(text) {
        let t = m.as_str();
        // a token mixes digits with letters; a path (`/v1/public/…`) or a NAME=words-with-dashes is not one
        let shaped = t.chars().any(|c| c.is_ascii_digit())
            && t.chars().any(|c| c.is_ascii_alphabetic())
            && !t.starts_with('/')
            && t.matches('/').count() <= 2;
        if !shaped || entropy(t) < 4.0 {
            continue;
        }
        // the 20 characters before the token: walk back from it, never from the end of the text (linear overall)
        let lo = text[..m.start()]
            .char_indices()
            .rev()
            .nth(19)
            .map_or(0, |(i, _)| i);
        let hi = text[m.end()..]
            .char_indices()
            .nth(20)
            .map_or(text.len(), |(i, _)| m.end() + i);
        let before = &text[lo..m.start()];
        let after = &text[m.end()..hi];
        if near_word().is_match(before) || near_word().is_match(after) {
            out.push((m.start(), m.end()));
        }
    }
    out
}

/// `text` with each of the ascending, disjoint byte ranges `spans` replaced by `with`, in one pass (a `replace_range`
/// per span would move the rest of the text every time).
fn replace_spans(text: &str, spans: &[(usize, usize)], with: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for &(a, b) in spans {
        out.push_str(&text[at..a]);
        out.push_str(with);
        at = b;
    }
    out.push_str(&text[at..]);
    out
}

/// The scanner, with the exact secrets this process holds (bot tokens, Postmark tokens: `held_secrets`).
#[derive(Clone, Default)]
pub struct Redactor {
    held: Vec<String>,
}

impl std::fmt::Debug for Redactor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Redactor")
            .field("held", &self.held.len())
            .finish()
    }
}

impl Redactor {
    /// The patterns only.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The patterns plus exact secrets held by this process (values shorter than 8 characters are ignored).
    #[must_use]
    pub fn with_held(held: impl IntoIterator<Item = String>) -> Self {
        Self {
            held: held.into_iter().filter(|h| h.len() >= 8).collect(),
        }
    }

    /// The text with every match replaced by `[REDACTED:<name>]`, and the names that matched (in pattern order,
    /// each once).
    #[must_use]
    pub fn redact(&self, text: &str) -> (String, Vec<&'static str>) {
        let mut out = text.to_owned();
        let mut hits = Vec::new();
        for h in &self.held {
            if out.contains(h.as_str()) {
                out = out.replace(h.as_str(), "[REDACTED:held_secrets]");
                if !hits.contains(&"held_secrets") {
                    hits.push("held_secrets");
                }
            }
        }
        for (name, re) in compiled() {
            if re.is_match(&out) {
                out = re
                    .replace_all(&out, format!("[REDACTED:{name}]").as_str())
                    .into_owned();
                hits.push(name);
            }
        }
        let spans = assignment_spans(&out);
        if !spans.is_empty() {
            out = replace_spans(&out, &spans, "[REDACTED:password_assignment]");
            hits.push("password_assignment");
        }
        let spans = high_entropy_spans(&out);
        if !spans.is_empty() {
            out = replace_spans(&out, &spans, "[REDACTED:high_entropy]");
            hits.push("high_entropy");
        }
        (out, hits)
    }

    /// The names of the patterns `text` matches (outbound: any hit blocks the action).
    #[must_use]
    pub fn scan(&self, text: &str) -> Vec<&'static str> {
        self.redact(text).1
    }

    /// Redacts every string of a JSON value in place; returns the names that matched.
    pub fn redact_json(&self, v: &mut Value) -> Vec<&'static str> {
        let mut hits = Vec::new();
        walk(v, &mut |s: &mut String| {
            let (r, h) = self.redact(s);
            if !h.is_empty() {
                *s = r;
                for n in h {
                    if !hits.contains(&n) {
                        hits.push(n);
                    }
                }
            }
        });
        hits
    }

    /// The names of the patterns any string of a JSON value matches.
    #[must_use]
    pub fn scan_json(&self, v: &Value) -> Vec<&'static str> {
        let mut copy = v.clone();
        self.redact_json(&mut copy)
    }
}

fn walk(v: &mut Value, f: &mut impl FnMut(&mut String)) {
    match v {
        Value::String(s) => f(s),
        Value::Array(a) => {
            for x in a {
                walk(x, f);
            }
        }
        Value::Object(o) => {
            for (_, x) in o.iter_mut() {
                walk(x, f);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One positive and one near miss per pattern (§11.1 "a positive and a near-miss test each").
    const CASES: [(&str, &str, &str); 15] = [
        (
            "linear_token",
            concat!(
                "key lin_",
                "api_0123456789abcdefghijABCDEFGHIJ0123456789 here"
            ),
            "the lin_api_ prefix and lin_oauth_short",
        ),
        (
            "aws_access_key",
            concat!("creds AKIA", "IOSFODNN7EXAMPLE here"),
            "AKIAIOSFODNN7EXAMPL is one short",
        ),
        (
            "aws_secret",
            "aws_secret_access_key = wJalrXUtnFEMIK7MDENGbPxRfiCYEXAMPLEKEYAB",
            "aws region = eu-central-1",
        ),
        (
            "github_token",
            concat!("token gh", "p_0123456789abcdefghijABCDEFGHIJ0123456789"),
            "the branch ghp_short is fine",
        ),
        (
            "slack_token",
            concat!("use xox", "b-1234567890-abcdefghij please"),
            "the word xoxo-hugs is not a token",
        ),
        (
            "stripe",
            concat!("sk_", "live_0123456789abcdefABCD"),
            "sk_live_short and sk_prod_0123456789abcdefABCD",
        ),
        (
            "llm_keys",
            "sk-ant-api03-abcdefghijklmnopqrstuvwx",
            "the sk-ant-short prefix",
        ),
        (
            "telegram_bot_token",
            "bot 123456789:ABCdefGHIjklMNOpqrSTUvwxYZ012345678 here",
            "ratio 123456789:1234",
        ),
        (
            "discord_token",
            "MTIzNDU2Nzg5MDEyMzQ1Njc4.GabcDE.abcdefghijklmnopqrstuvwxyz01234",
            "M.short.token",
        ),
        (
            "jwt",
            "Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U",
            "eyJ alone is not a token",
        ),
        (
            "private_key",
            concat!(
                "-----BEGIN RSA PRIVATE",
                " KEY-----\nMIIEpAIBAAKCAQEA\n-----END RSA PRIVATE KEY-----"
            ),
            "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----",
        ),
        (
            "url_credentials",
            "postgres://admin:hunter22@db.internal:5432/x",
            "https://example.com/path@v2",
        ),
        (
            "our_keys",
            "key ops_live_ABCDEFGHIJKLMNOPQRST",
            "ops_live_ is a prefix",
        ),
        (
            "password_assignment",
            "password: Tr0ub4dor&3",
            "the password field is required",
        ),
        (
            "high_entropy",
            "api token is Zq8vT3kPw1Lr9XbN4mYc7HdJ2sFg6QaE5uRt0Vi",
            "the token aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa is repetitive",
        ),
    ];

    #[test]
    fn each_pattern_hits_its_positive_and_spares_its_near_miss() {
        let r = Redactor::new();
        for (name, positive, near) in CASES {
            let (out, hits) = r.redact(positive);
            assert!(hits.contains(&name), "{name}: {hits:?} for {positive}");
            assert!(out.contains(&format!("[REDACTED:{name}]")), "{out}");
            assert!(
                r.scan(near).is_empty(),
                "{name} near miss hit {:?}: {near}",
                r.scan(near)
            );
        }
    }

    #[test]
    fn every_pattern_compiles_and_one_that_does_not_fails_closed() {
        assert!(compile(&PATTERNS).is_ok_and(|c| c.len() == PATTERNS.len()));
        assert_eq!(compiled().len(), PATTERNS.len(), "no pattern is dropped");
        // control: a broken pattern is named, never skipped
        let broken = compile(&[("fine", "a+"), ("broken", "(")]);
        assert!(matches!(broken, Err(("broken", _))), "{broken:?}");
    }

    /// The scan as it was before it walked back from each token only (quadratic): the reference for its output.
    fn high_entropy_spans_reference(text: &str) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        for m in candidates().find_iter(text) {
            let t = m.as_str();
            let shaped = t.chars().any(|c| c.is_ascii_digit())
                && t.chars().any(|c| c.is_ascii_alphabetic())
                && !t.starts_with('/')
                && t.matches('/').count() <= 2;
            if !shaped || entropy(t) < 4.0 {
                continue;
            }
            let lo = text
                .char_indices()
                .rev()
                .filter(|(i, _)| *i <= m.start())
                .nth(20)
                .map_or(0, |(i, _)| i);
            let hi = text[m.end()..]
                .char_indices()
                .nth(20)
                .map_or(text.len(), |(i, _)| m.end() + i);
            if near_word().is_match(&text[lo..m.start()])
                || near_word().is_match(&text[m.end()..hi])
            {
                out.push((m.start(), m.end()));
            }
        }
        out
    }

    fn token(i: usize) -> String {
        format!("Zq8vT3kPw1Lr9XbN4mYc7HdJ2sFg6QaE{i:08}")
    }

    #[test]
    fn the_entropy_scan_is_linear_and_finds_what_it_found_before() {
        // tokens near and far from the words, with multi-byte characters inside the 20-character windows
        let before = [
            "key: ",
            "ключ token ",
            "🔑🔑 bearer ",
            "nineteen chars key ",
            "twenty-one characters ",
            "",
            "é",
        ];
        let after = [" secret", " ok", " — 🔑 token", "", "ü"];
        let mut text = String::new();
        for i in 0..700 {
            text.push_str(before[i % before.len()]);
            text.push_str(&token(i));
            text.push_str(after[i % after.len()]);
            text.push_str(if i % 3 == 0 { " " } else { "\n" });
        }
        let spans = high_entropy_spans(&text);
        assert_eq!(spans, high_entropy_spans_reference(&text));
        assert!(
            spans.len() > 100 && spans.len() < 700,
            "{} of 700",
            spans.len()
        );
        let mut reference = text.clone();
        for (a, b) in spans.iter().rev() {
            reference.replace_range(*a..*b, "[REDACTED:high_entropy]");
        }
        assert_eq!(
            replace_spans(&text, &spans, "[REDACTED:high_entropy]"),
            reference
        );

        // a delivery at the body limit (1 MiB) made of nothing but tokens next to `key`
        let mut dense = String::with_capacity(1 << 20);
        let mut n = 0;
        while dense.len() < 1 << 20 {
            dense.push_str("key ");
            dense.push_str(&token(n));
            dense.push(' ');
            n += 1;
        }
        let started = std::time::Instant::now();
        let (out, hits) = Redactor::new().redact(&dense);
        let took = started.elapsed();
        assert_eq!(hits, ["high_entropy"]);
        assert_eq!(out.matches("[REDACTED:high_entropy]").count(), n);
        assert!(
            took < std::time::Duration::from_secs(10),
            "{n} tokens took {took:?}"
        );
    }

    #[test]
    fn held_secrets_and_json() {
        let r = Redactor::with_held(["bot-secret-123456".to_owned(), "short".to_owned()]);
        let (out, hits) = r.redact("leaked bot-secret-123456 and short");
        assert_eq!(hits, ["held_secrets"]);
        assert_eq!(out, "leaked [REDACTED:held_secrets] and short");
        let mut v = serde_json::json!({ "body": concat!("here gh", "p_0123456789abcdefghijABCDEFGHIJ0123456789"), "n": 3,
                                         "list": ["fine", concat!("AKIA", "IOSFODNN7EXAMPLE")] });
        let mut hits = r.redact_json(&mut v);
        hits.sort_unstable();
        assert_eq!(hits, ["aws_access_key", "github_token"]);
        assert!(!v.to_string().contains("ghp_0123"));
        assert!(
            r.scan_json(&serde_json::json!({ "body": "all clear" }))
                .is_empty()
        );
    }

    #[test]
    fn ordinary_code_and_chat_raise_nothing() {
        // §11.1: a corpus of ordinary messages and code with zero false positives — this repository's own sources
        // (Rust, SQL, TypeScript), skipping the files that carry deliberate test secrets
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let mut lines = 0usize;
        let mut hits = Vec::new();
        let r = Redactor::new();
        for dir in [
            "crates/api/src/routes",
            "crates/domain/approvals/src",
            "crates/db/migrations",
            "docs",
        ] {
            let Ok(entries) = std::fs::read_dir(root.join(dir)) else {
                continue;
            };
            for e in entries.flatten() {
                let path = e.path();
                let Ok(text) = std::fs::read_to_string(&path) else {
                    continue;
                };
                for line in text.lines() {
                    lines += 1;
                    let found = r.scan(line);
                    if !found.is_empty() {
                        hits.push(format!("{}: {found:?}: {line}", path.display()));
                    }
                }
            }
        }
        let chat = [
            "Can you look at the flaky checkout test? It fails on CI about once a day.",
            "Merged, thanks! Please deploy to staging when you have a minute.",
            "The token refresh job runs every 30 minutes; see docs/runbooks/tokens.md",
            "SELECT id, org_id FROM engagements WHERE provider_id = $1",
            "export const secretKeyLength = 32; // bytes",
            "https://github.com/acme/web/pull/77#discussion_r1234567890",
        ];
        for line in chat {
            lines += 1;
            let found = r.scan(line);
            if !found.is_empty() {
                hits.push(format!("chat: {found:?}: {line}"));
            }
        }
        assert!(lines >= 1_000, "the corpus has {lines} lines");
        assert!(hits.is_empty(), "false positives:\n{}", hits.join("\n"));
    }
}
