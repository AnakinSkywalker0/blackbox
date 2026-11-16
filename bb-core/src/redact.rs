//! Removes secrets from command lines and command output before they are stored or shown.
//!
//! Failed commands are kept in the local database and can be handed to an MCP client (an
//! AI model, often a remote service) or posted as a pull-request comment by the GitHub
//! Action. A token typed as an argument or printed by a tool must not travel with them.
//!
//! This is pattern based, so it errs towards removing too much: a value next to a name
//! that sounds secret is removed even when it wasn't one. It can't catch a secret with no
//! recognisable name or shape, which is why the README still says to treat the database
//! as sensitive.

/// What a removed secret is replaced with.
pub const MASK: &str = "[REDACTED]";

/// Parts of a name that mark its value as secret: `--password x`, `API_KEY=x`, `token: x`.
const SECRET_NAMES: &[&str] = &[
    "password", "passwd", "passphrase", "secret", "token", "apikey", "api_key", "api-key", "accesskey", "access_key",
    "access-key", "privatekey", "private_key", "private-key", "credential", "authorization", "cookie",
    "connectionstring", "connection_string",
];

/// Names that are secret only when they are the whole name (`pwd=x`, `--auth x`), because
/// as parts of a name they are too common ("author", "pwd" the command).
const SECRET_EXACT: &[&str] = &["pwd", "pass", "auth", "key", "pat", "sig", "sas"];

/// Token shapes that are secret wherever they appear: (prefix, minimum length after it).
const TOKEN_PREFIXES: &[(&str, usize)] = &[
    ("ghp_", 20),
    ("gho_", 20),
    ("ghu_", 20),
    ("ghs_", 20),
    ("ghr_", 20),
    ("github_pat_", 20),
    ("glpat-", 16),
    ("xoxb-", 10),
    ("xoxp-", 10),
    ("xoxa-", 10),
    ("xoxr-", 10),
    ("xoxs-", 10),
    ("sk-ant-", 16),
    ("sk-proj-", 16),
    ("sk-", 20),
    ("sk_live_", 16),
    ("sk_test_", 16),
    ("rk_live_", 16),
    ("npm_", 30),
    ("pypi-", 30),
    ("AKIA", 16),
    ("ASIA", 16),
    ("AIza", 30),
    ("hf_", 30),
    ("dop_v1_", 30),
    ("SG.", 30),
];

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+' | '/' | '=')
}

fn normalise_name(name: &str) -> String {
    let n = name.trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '-' | '$' | '{' | '(' | '[' | ' ' | ':' | '=' | ',' | ';'));
    let n = n.rsplit(':').next().unwrap_or(n); // $env:GITHUB_TOKEN -> GITHUB_TOKEN
    n.to_ascii_lowercase()
}

/// Whether a name (an option, a variable, a header, a JSON key) holds a secret.
pub fn is_secret_name(name: &str) -> bool {
    let n = normalise_name(name);
    if n.is_empty() {
        return false;
    }
    SECRET_EXACT.contains(&n.as_str()) || SECRET_NAMES.iter().any(|s| n.contains(s))
}

/// Replaces known token shapes (GitHub, GitLab, Slack, OpenAI, Anthropic, Stripe, npm,
/// PyPI, AWS, Google, Hugging Face, JWTs) anywhere in `s`.
fn mask_token_shapes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let bytes = s.as_bytes();
    while i < s.len() {
        // A token starts at the beginning or after a character that can't be part of one.
        let at_start = i == 0 || !s[..i].chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        if at_start && bytes[i].is_ascii() {
            let rest = &s[i..];
            let run = rest.find(|c: char| !is_token_char(c)).unwrap_or(rest.len());
            let word = &rest[..run];
            let hit = TOKEN_PREFIXES.iter().any(|(p, min)| {
                word.starts_with(p) && word.len() - p.len() >= *min && word[p.len()..].chars().any(|c| c.is_ascii_digit())
            }) || is_jwt(word);
            if hit {
                out.push_str(MASK);
                i += run;
                continue;
            }
        }
        let c = s[i..].chars().next().unwrap();
        out.push(c);
        i += c.len_utf8();
    }
    out
}

fn is_jwt(word: &str) -> bool {
    let parts: Vec<&str> = word.trim_end_matches('.').split('.').collect();
    parts.len() == 3 && parts[0].starts_with("eyJ") && parts[1].starts_with("eyJ") && parts.iter().all(|p| p.len() >= 8)
}

/// `scheme://user:password@host` -> `scheme://[REDACTED]@host`.
fn mask_url_credentials(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find("://") {
        let (head, tail) = rest.split_at(pos + 3);
        out.push_str(head);
        let end = tail.find(|c: char| c.is_whitespace() || matches!(c, '/' | '"' | '\'' | '`' | '<' | '>')).unwrap_or(tail.len());
        match tail[..end].rfind('@') {
            Some(at) if at > 0 => {
                out.push_str(MASK);
                rest = &tail[at..];
            }
            _ => rest = tail,
        }
    }
    out.push_str(rest);
    out
}

/// PEM private keys, from the BEGIN line to the END line (or the end of the text).
fn mask_private_keys(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find("-----BEGIN ") {
        let header_end = rest[start..].find('\n').map_or(rest.len(), |n| start + n);
        if !rest[start..header_end].contains("PRIVATE KEY") {
            out.push_str(&rest[..header_end]);
            rest = &rest[header_end..];
            continue;
        }
        out.push_str(&rest[..start]);
        out.push_str("[REDACTED PRIVATE KEY]");
        rest = match rest[start..].find("-----END ") {
            Some(e) => {
                let after = &rest[start + e + 9..];
                match after.find("-----") {
                    Some(f) => &after[f + 5..],
                    None => "",
                }
            }
            None => "",
        };
    }
    out.push_str(rest);
    out
}

/// One whitespace-separated piece of a line, with where it starts.
struct Piece<'a> {
    start: usize,
    text: &'a str,
}

fn pieces(line: &str) -> Vec<Piece<'_>> {
    let mut v = Vec::new();
    let mut start = None;
    for (i, c) in line.char_indices() {
        match (c.is_whitespace(), start) {
            (true, Some(s)) => {
                v.push(Piece { start: s, text: &line[s..i] });
                start = None;
            }
            (false, None) => start = Some(i),
            _ => {}
        }
    }
    if let Some(s) = start {
        v.push(Piece { start: s, text: &line[s..] });
    }
    v
}

/// The byte range of the value that starts at piece `k`: one piece, or through the piece
/// that closes a quote the value opens.
fn value_span(ps: &[Piece], k: usize) -> (usize, usize, usize) {
    let first = &ps[k];
    let q = first.text.chars().next().filter(|c| matches!(c, '"' | '\''));
    let mut last = k;
    if let Some(q) = q {
        let closes = |t: &str, own: bool| if own { t.len() > 1 && t.ends_with(q) } else { t.ends_with(q) };
        while last < ps.len() && !closes(ps[last].text.trim_end_matches([',', ';']), last == k) {
            last += 1;
        }
        last = last.min(ps.len() - 1);
    }
    (first.start, ps[last].start + ps[last].text.len(), last)
}

/// Masks the value of `name=value` / `name:value` inside one piece, keeping the name.
/// Connection strings (`Server=x;Password=y;`) are handled part by part.
fn mask_assignments(piece: &str) -> String {
    let mut out = String::new();
    for (n, part) in piece.split(';').enumerate() {
        if n > 0 {
            out.push(';');
        }
        // `name=value` (also `--name=value`), or a quoted JSON-style `"name":"value"`.
        let split = part.find('=').or_else(|| {
            let c = part.find(':')?;
            // A Windows path (C:\x) or a URL (https://) is not an assignment.
            (!part[c + 1..].starts_with(['\\', '/'])).then_some(c)
        });
        match split {
            Some(i) if i > 0 && is_secret_name(&part[..i]) && i + 1 < part.len() => {
                let value = &part[i + 1..];
                let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''));
                out.push_str(&part[..=i]);
                match quote {
                    Some(q) => {
                        out.push(q);
                        out.push_str(MASK);
                        if value.len() > 1 && value.ends_with(q) {
                            out.push(q);
                        }
                    }
                    None => out.push_str(MASK),
                }
            }
            _ => out.push_str(part),
        }
    }
    out
}

/// Redacts one line: assignments, a secret-named option or header followed by its value,
/// `Bearer`/`Basic` credentials, and `-u user:password`.
fn redact_line(line: &str) -> String {
    let ps = pieces(line);
    let mut out = String::with_capacity(line.len());
    let mut cursor = 0;
    let mut k = 0;
    while k < ps.len() {
        let p = &ps[k];
        out.push_str(&line[cursor..p.start]);
        let low = p.text.to_ascii_lowercase();
        let bare = low.trim_matches(|c: char| matches!(c, '"' | '\'' | ':' | ','));
        // Does this piece announce that the next one is a secret?
        let names_next = if k + 1 >= ps.len() {
            false
        } else if bare == "bearer" {
            true
        } else if p.text.starts_with('-') && !p.text.contains('=') && is_secret_name(p.text) {
            !ps[k + 1].text.starts_with('-')
        } else if p.text.ends_with(':') && is_secret_name(p.text) {
            true // `Authorization: Bearer x`, `"token": "x"`, `password: x`
        } else {
            is_secret_name(p.text) && ps[k + 1].text == "=" && k + 2 < ps.len() // $env:TOKEN = "x"
        };
        let user_pass = matches!(p.text, "-u" | "--user") && k + 1 < ps.len() && ps[k + 1].text.contains(':');
        out.push_str(&mask_assignments(p.text));
        cursor = p.start + p.text.len();
        if names_next || user_pass {
            let mut j = k + 1;
            if ps[j].text == "=" {
                out.push_str(&line[cursor..ps[j].start + 1]);
                cursor = ps[j].start + 1;
                j += 1;
            }
            // `Authorization: Bearer x`: keep the scheme word, mask what follows it.
            let scheme = ps[j].text.to_ascii_lowercase();
            if (scheme == "bearer" || scheme == "basic") && j + 1 < ps.len() {
                out.push_str(&line[cursor..ps[j].start + ps[j].text.len()]);
                cursor = ps[j].start + ps[j].text.len();
                j += 1;
            }
            let (from, to, last) = value_span(&ps, j);
            out.push_str(&line[cursor..from]);
            let value = &line[from..to];
            if user_pass {
                let c = value.find(':').unwrap();
                out.push_str(&value[..=c]);
                out.push_str(MASK);
            } else {
                let q = value.chars().next().filter(|c| matches!(c, '"' | '\''));
                match q {
                    Some(q) => {
                        out.push(q);
                        out.push_str(MASK);
                        let trimmed = value.trim_end_matches([',', ';']);
                        if trimmed.len() > 1 && trimmed.ends_with(q) {
                            out.push(q);
                            out.push_str(&value[trimmed.len()..]);
                        }
                    }
                    None => {
                        // Keep a closing quote or bracket that belongs to the text around it.
                        let core = value.trim_end_matches(['"', '\'', '`', ',', ';', ')']);
                        out.push_str(MASK);
                        out.push_str(&value[core.len()..]);
                    }
                }
            }
            cursor = to;
            k = last + 1;
            continue;
        }
        k += 1;
    }
    out.push_str(&line[cursor..]);
    out
}

/// `s` with every secret it recognises replaced by `[REDACTED]`. Line structure is kept.
pub fn redact(s: &str) -> String {
    let s = mask_private_keys(s);
    let s = mask_url_credentials(&s);
    let s = mask_token_shapes(&s);
    s.split_inclusive('\n')
        .map(|l| {
            let body = l.trim_end_matches(['\n', '\r']);
            format!("{}{}", redact_line(body), &l[body.len()..])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gone(input: &str, secret: &str) {
        let out = redact(input);
        assert!(!out.contains(secret), "{secret:?} survived in {out:?}");
        assert!(out.contains(MASK), "{out:?}");
    }

    #[test]
    fn options_and_assignments_named_like_secrets_lose_their_values() {
        gone("mysql --password hunter2 -h db", "hunter2");
        gone("mysql --password=hunter2 -h db", "hunter2");
        gone("deploy -Password 'p@ss w0rd' -Force", "w0rd");
        gone("export GITHUB_TOKEN=abc123def", "abc123def");
        gone("$env:OPENAI_API_KEY = \"zzz-not-a-shape\"", "zzz-not-a-shape");
        gone("set AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMI", "wJalrXUtnFEMI");
        gone("az storage --sas-token \"sv=2020&sig=abc\"", "sig=abc");
        gone("app --client-secret s3cr3t", "s3cr3t");
        gone("Server=db;User Id=sa;Password=Pa55word;Encrypt=true", "Pa55word");
    }

    #[test]
    fn headers_bearer_and_basic_credentials_are_removed() {
        assert_eq!(redact("curl -H \"Authorization: Bearer abc.def.ghi\" https://x"), "curl -H \"Authorization: Bearer [REDACTED]\" https://x");
        gone("Authorization: Basic dXNlcjpwYXNz", "dXNlcjpwYXNz");
        gone("curl -H 'Cookie: session=deadbeef' x", "deadbeef");
        gone("curl -u alice:wonderland https://x", "wonderland");
        let out = redact("curl -u alice:wonderland https://x");
        assert!(out.contains("alice:"), "the user name is kept: {out}");
    }

    #[test]
    fn credentials_in_urls_are_removed_but_the_host_stays() {
        let out = redact("git clone https://bob:ghsecret@github.com/o/r.git");
        assert_eq!(out, "git clone https://[REDACTED]@github.com/o/r.git");
        gone("fatal: unable to access 'https://oauth2:tok123@gitlab.com/x/'", "tok123");
        assert_eq!(redact("see https://github.com/o/r and user@example.com"), "see https://github.com/o/r and user@example.com");
    }

    #[test]
    fn known_token_shapes_are_removed_anywhere() {
        for t in [
            "ghp_16C7e42F292c6912E7710c838347Ae178B4a",
            "github_pat_11ABCDEFG0123456789_abcdefghijklmnop",
            "glpat-xxxxxxxx1234567890",
            "xoxb-123456789012-abcdef",
            "sk-ant-api03-abcdefghij1234567890",
            "sk-proj-abcdefghij1234567890",
            "AKIAIOSFODNN7EXAMPLE1",
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U",
            "npm_abcdefghijklmnopqrstuvwxyz0123456789",
        ] {
            gone(&format!("error: request failed with {t} (401)"), t);
            gone(t, t);
        }
    }

    #[test]
    fn private_keys_are_removed_whole() {
        let pem = "before\n-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXk\nAAAA\n-----END OPENSSH PRIVATE KEY-----\nafter\n";
        let out = redact(pem);
        assert_eq!(out, "before\n[REDACTED PRIVATE KEY]\nafter\n");
        assert!(redact("-----BEGIN CERTIFICATE-----\nMIIB\n").contains("MIIB"), "certificates are public");
    }

    #[test]
    fn ordinary_commands_and_errors_are_left_exactly_alone() {
        for s in [
            "cargo build --release",
            "git commit -m \"fix the token parser\" --amend",
            "npm ERR! EACCES: permission denied, open 'C:\\Users\\me\\x'",
            "error: linker `link.exe` not found",
            "cd C:\\src\\proj && pwd",
            "author: Jane <jane@example.com>",
            "Compiling sk-learn v0.1.0",
            "test result: FAILED. 3 passed; 1 failed",
            "",
            "line one\r\nline two\r\n",
            "unicode é ü 日本 -- fine",
            "error BC30451: Visual Basic compiler failed",
            "Kansas=1 sassy",
        ] {
            assert_eq!(redact(s), s);
        }
    }

    #[test]
    fn line_endings_and_surrounding_text_survive() {
        assert_eq!(redact("a\r\n--token x\r\nb\n"), "a\r\n--token [REDACTED]\r\nb\n");
        assert_eq!(redact("x --token"), "x --token", "a flag with nothing after it");
    }

    #[test]
    fn secret_names() {
        for n in ["--password", "-Password", "API_KEY", "$env:GITHUB_TOKEN", "\"access_token\":", "pwd", "--auth"] {
            assert!(is_secret_name(n), "{n}");
        }
        for n in ["--author", "--release", "PATH", "keyboard", "-m", "--passive"] {
            assert!(!is_secret_name(n), "{n}");
        }
    }
}
