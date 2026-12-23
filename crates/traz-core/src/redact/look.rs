//! What a value looks like: a real secret, or a word, a path or a placeholder.

use regex::Regex;
use std::sync::LazyLock;

/// The later ones are more certainly a secret, if the name of the value says
/// that it is one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Look {
    /// No secret: a placeholder, a variable, a path, a mask.
    Harmless,
    /// A number, a date, a version: `4096`, `2026-12-24`, `15m`.
    Number,
    /// Words, or a name in code: `bearer_token`, `refreshToken`.
    Words,
    /// Words with small numbers: `hunter2`, `us-east-1`.
    Numbered,
    /// Everything else.
    Random,
}

pub(super) fn look(value: &str) -> Look {
    // The start of a long one says enough.
    let value = &value[..value.floor_char_boundary(200)];
    if is_placeholder(value)
        || is_variable(value)
        || is_address(value)
        || is_pattern(value)
        || is_call(value)
    {
        return Look::Harmless;
    }
    if is_number(value) {
        return Look::Number;
    }
    // `Password*` and `Enter it here:` are labels.
    let value = value.trim_end_matches(['*', ':', '?', '!', '.', ',']);
    let name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '$');
    let symbol = |c: char| c.is_ascii_punctuation() && !"_-./:,\\'".contains(c);
    if value.contains(symbol) && !value.chars().all(name) {
        return Look::Random;
    }
    let words: Vec<Word> = words(value).filter(|word| !word.is_technical()).collect();
    let letters: usize = words.iter().map(|word| word.letters).sum();
    let digits: usize = words.iter().map(|word| word.digits).sum();
    if words.iter().any(|word| word.mixed || word.digits > 4) || is_salad(value) {
        Look::Random
    } else if letters == 0 && !value.contains(char::is_alphabetic) {
        Look::Number
    } else if digits > 0 {
        Look::Numbered
    } else {
        Look::Words
    }
}

/// Whether `value` is a name in code, `refreshToken` or `INVALID_TOKEN`, and not
/// words that somebody chose as a secret.
pub(super) fn is_name(value: &str) -> bool {
    let of_code = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '$' | ':');
    let camel = value
        .as_bytes()
        .windows(2)
        .any(|pair| pair[0].is_ascii_lowercase() && pair[1].is_ascii_uppercase());
    let constant = value.contains('_') && !value.contains(char::is_lowercase);
    // `auth.token`
    let path = value.contains('.') && !value.ends_with('.');
    value.chars().all(of_code) && (camel || constant || path)
}

/// A part of a value: letters and the digits after them.
struct Word<'a> {
    text: &'a str,
    letters: usize,
    digits: usize,
    /// Letters follow the digits: `a1b2`.
    mixed: bool,
}

impl Word<'_> {
    /// An algorithm or a type whose name has a number.
    fn is_technical(&self) -> bool {
        const WORDS: &[&str] = &[
            "aes128",
            "aes192",
            "aes256",
            "argon2",
            "argon2id",
            "arm64",
            "base32",
            "base58",
            "base62",
            "base64",
            "blake2",
            "blake3",
            "crc32",
            "curve25519",
            "ec2",
            "ed25519",
            "ed448",
            "es256",
            "es384",
            "f32",
            "f64",
            "float32",
            "float64",
            "hs256",
            "hs384",
            "hs512",
            "http2",
            "http3",
            "i128",
            "i16",
            "i32",
            "i64",
            "i8",
            "int16",
            "int32",
            "int64",
            "int8",
            "ipv4",
            "ipv6",
            "k8s",
            "md5",
            "oauth1",
            "oauth2",
            "p256",
            "p384",
            "pbkdf2",
            "pkcs1",
            "pkcs12",
            "pkcs8",
            "poly1305",
            "rs256",
            "rs512",
            "s3",
            "secp256k1",
            "secp256r1",
            "sha1",
            "sha224",
            "sha256",
            "sha3",
            "sha384",
            "sha512",
            "u128",
            "u16",
            "u32",
            "u64",
            "u8",
            "uint16",
            "uint256",
            "uint32",
            "uint64",
            "uint8",
            "utf16",
            "utf8",
            "varchar2",
            "win32",
            "x25519",
            "x509",
            "x64",
            "x86",
        ];
        self.digits > 0 && WORDS.contains(&self.text.to_ascii_lowercase().as_str())
    }
}

/// The words of `value`: `refresh_tokenV2` is `refresh`, `token` and `V2`.
fn words(value: &str) -> impl Iterator<Item = Word<'_>> {
    value
        .split(|c: char| !c.is_alphanumeric())
        .flat_map(|part| {
            let mut starts = vec![0];
            let mut before = None;
            for (at, c) in part.char_indices() {
                let next_is_small = part[at..].chars().nth(1).is_some_and(char::is_lowercase);
                let starts_word = match before {
                    Some(b) if char::is_lowercase(b) => c.is_uppercase(),
                    // `SHA256Hasher`, `APIKey`, but not `A1B2`.
                    Some(_) => c.is_uppercase() && next_is_small,
                    None => false,
                };
                if starts_word {
                    starts.push(at);
                }
                before = Some(c);
            }
            starts.push(part.len());
            starts
                .windows(2)
                .map(|at| &part[at[0]..at[1]])
                .filter(|text| !text.is_empty())
                .map(|text| {
                    let digits = text.chars().filter(char::is_ascii_digit).count();
                    let start = text.trim_end_matches(|c: char| c.is_ascii_digit());
                    Word {
                        text,
                        letters: text.chars().count() - digits,
                        digits,
                        mixed: start.contains(|c: char| c.is_ascii_digit()) && digits < text.len(),
                    }
                })
                .collect::<Vec<_>>()
        })
}

/// Whether a part of `value` changes between small letters, capital letters and
/// digits too often for words: `xKcdQwErTyUi`, `I1NiIsInR5cCI6`.
fn is_salad(value: &str) -> bool {
    value.split(|c: char| !c.is_alphanumeric()).any(|part| {
        let words: Vec<Word> = words(part).filter(|word| !word.is_technical()).collect();
        let length: usize = words.iter().map(|word| word.letters + word.digits).sum();
        let numbers = words.iter().rev().skip(1).filter(|word| word.digits > 0);
        // The words of a name are longer on average.
        let numbers = numbers.count();
        let short = words.len() * if numbers > 0 { 30 } else { 26 };
        words.len() >= 3 && (length * 10 < short || numbers >= 2)
    })
}

/// `<token>`, `your-api-key`, `xxxx`, `none`, `[REDACTED]`.
fn is_placeholder(value: &str) -> bool {
    const WORDS: &[&str] = &[
        "auto",
        "basic",
        "bearer",
        "changeme",
        "default",
        "disabled",
        "dummy",
        "enabled",
        "false",
        "hidden",
        "masked",
        "nil",
        "none",
        "null",
        "optional",
        "pass",
        "passwd",
        "password",
        "required",
        "secret",
        "string",
        "todo",
        "token",
        "true",
        "undefined",
    ];
    let lower = value.to_ascii_lowercase();
    let mut used: Vec<char> = lower.chars().filter(|c| c.is_alphanumeric()).collect();
    used.sort_unstable();
    used.dedup();
    let about_a_secret = ["key", "token", "secret", "password", "passwd", "pw", "here"]
        .iter()
        .any(|word| lower.contains(word));
    let to_replace = [
        "your", "my", "the", "some", "a", "insert", "enter", "replace", "put", "add",
    ]
    .iter()
    .any(|word| {
        lower
            .strip_prefix(word)
            .is_some_and(|rest| *word == "your" || rest.starts_with(['-', '_', ' ']))
    });
    let digits = value.contains(|c: char| c.is_ascii_digit());
    used.len() <= 2
        || WORDS.contains(&lower.as_str())
        || (about_a_secret && to_replace && (!digits || lower.starts_with("your")))
        || ["-here", "_here"].iter().any(|end| lower.ends_with(end))
        || [
            "example",
            "placeholder",
            "change-me",
            "change_me",
            "redacted",
            "...",
            "…",
        ]
        .iter()
        .any(|part| lower.contains(part))
        || (value.starts_with('<') && value.contains('>'))
        || (value.starts_with('[') && value.ends_with(']'))
}

/// `$TOKEN`, `${{ secrets.TOKEN }}`, `%TOKEN%`, `L-{token}`, `:password`, `%s`,
/// `data?.token`.
fn is_variable(value: &str) -> bool {
    let of_name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.');
    let name = |rest: &str| !rest.is_empty() && rest.chars().all(of_name);
    let words = |rest: &str| name(rest) && !rest.contains(|c: char| c.is_ascii_digit());
    // `$ummer2026` can be a password, `$DB_PASS2` and `$pw` cannot.
    let shell = |rest: &str| {
        let lower = rest.to_ascii_lowercase();
        let about_a_secret = ["pass", "pw", "secret", "token", "key"]
            .iter()
            .any(|word| lower.contains(word));
        name(rest)
            && (words(rest) || about_a_secret || !rest.contains(|c: char| c.is_ascii_lowercase()))
    };
    value.strip_prefix('$').is_some_and(shell)
        || ["${", "$(", "{{", "?."]
            .iter()
            .any(|part| value.contains(part))
        || (value.contains('{') && value.contains('}'))
        || value.strip_prefix(['&', '*']).is_some_and(name)
        || value.strip_prefix([':', '@', '#']).is_some_and(words)
        || value
            .strip_prefix('%')
            .is_some_and(|rest| rest.len() <= 2 || rest.strip_suffix('%').is_some_and(name))
}

/// A path, a file, a link or an e-mail address.
fn is_address(value: &str) -> bool {
    if value.contains("::") || value.contains("://") || value.starts_with("arn:") {
        return true;
    }
    if let Some((name, host)) = value.split_once('@') {
        let end = host.rsplit_once('.').map_or("", |(_, end)| end);
        return !name.is_empty() && end.len() >= 2 && end.bytes().all(|b| b.is_ascii_alphabetic());
    }
    if let [drive, b':', b'\\' | b'/', ..] = value.as_bytes() {
        return drive.is_ascii_alphabetic();
    }
    // Base64 has slashes as well, but its parts are not words.
    let value = value.trim_end_matches('=');
    let folders = value.contains(['/', '\\']) && !value.contains(['=', '+']);
    folders && !is_salad(value) && words(value).all(|word| !word.mixed && word.digits <= 4)
}

/// A regular expression, `acme_[a-z0-9]{32}`.
fn is_pattern(value: &str) -> bool {
    [
        "[a-", "[A-", "[0-", "[^", "\\d", "\\w", "\\s", "(?", ".*", ".+",
    ]
    .iter()
    .any(|part| value.contains(part))
}

/// `getToken()`, `traz_recent(format="dense")`.
fn is_call(value: &str) -> bool {
    let Some((name, arguments)) = value.split_once('(') else {
        return false;
    };
    let of_name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.');
    arguments.ends_with(')')
        && name.len() > 2
        && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(of_name)
        && !is_salad(name)
        && words(name).all(|word| !word.mixed && word.digits <= 4)
}

/// `4096`, `0x000C`, `^1.2.3`, `v0.1.2`, `2026-12-24T10:00:00Z`, `15m`, `10MB`.
fn is_number(value: &str) -> bool {
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
        let number = concat!(
            r"^(?:[+^~<>=-]{0,2}[0-9][0-9.,_:/-]*(?:(?i-u:[kmgt]?i?b|[mun]?s|[mhdwykx]|px|r?em|pt|min|sec|days?|st|nd|rd|th|[ap]m)|%)?",
            r"|0[xX][0-9a-fA-F_]{1,18}(?:[iu](?:8|16|32|64|128|size))?",
            r"|[vV][0-9]+(?:[.-][0-9a-zA-Z]{1,10})*",
            r"|(?:[0-9]+[dhms]){2,4}",
            r"|[0-9]{4}-[0-9]{2}-[0-9]{2}[T ][0-9:.]+(?:Z|[+-][0-9:]+)?)$",
        );
        Regex::new(number).expect("a valid pattern")
    });
    NUMBER.is_match(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_told_apart() {
        for (look_like, values) in [
            (
                Look::Harmless,
                &[
                    "changeme",
                    "your-api-key",
                    "YOUR_TOKEN",
                    "my_secret_key",
                    "xxxxxxxx",
                    "********",
                    "<token>",
                    "[REDACTED]",
                    "sk-...",
                    "example-key",
                    "none",
                    "undefined",
                    "put-token-here",
                    "$TOKEN",
                    "${TOKEN:-}",
                    "$(cat token)",
                    "{{ token }}",
                    "%TOKEN%",
                    "%s",
                    ":password",
                    "{token}",
                    "data?.token",
                    "src/token.rs",
                    "/run/secrets/db",
                    "./certs/key.pem",
                    "C:\\keys\\a.pem",
                    "https://a.example/b",
                    "me@example.com",
                    "std::string",
                    "arn:aws:iam::1:role/x",
                    "acme_[a-z0-9]{32}",
                    "getToken()",
                    "traz_recent(format=\"dense\")",
                    "crypto.randomBytes(32)",
                ] as &[&str],
            ),
            (
                Look::Number,
                &[
                    "4096",
                    "0x000C",
                    "1.2.3",
                    "^4.0.23",
                    "v0.1.2",
                    "2026-12-24",
                    "2026-12-24T10:00:00Z",
                    "15m",
                    "10MB",
                    "125%",
                    "1h30m",
                ],
            ),
            (
                Look::Words,
                &[
                    "bearer_token",
                    "refreshToken",
                    "correct-horse-battery",
                    "api",
                    "INVALID_TOKEN",
                    "sha256",
                    "JWTSecretProvider",
                    "RS256",
                ],
            ),
            (
                Look::Numbered,
                &[
                    "hunter2",
                    "us-east-1",
                    "Winter2026",
                    "tokenV2",
                    "test-token-1",
                ],
            ),
            (
                Look::Random,
                &[
                    "a8f5f167f44f4964e6c998dee827110c",
                    "Zk9fLq2mXw7RtY4u",
                    "Tr0ub4dor&3",
                    "p@ssw0rd!",
                    "xKcdQwErTyUi",
                    "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9",
                    "wJalrXUtnFEMI/K7MDENG/bPxRfiCY",
                    "x7(Kq2)",
                    "a1b2(c3d4)",
                    "blue(whale)7",
                ],
            ),
        ] {
            for value in values {
                assert_eq!(look(value), look_like, "{value}");
            }
        }
    }

    #[test]
    fn names_in_code_are_told_from_words() {
        for name in [
            "accessToken",
            "INVALID_TOKEN",
            "config.token",
            "self.api_key",
        ] {
            assert!(is_name(name), "{name}");
        }
        for value in [
            "correct-horse-battery",
            "bearer_token",
            "hunter2",
            "PASSWORD",
            "what a day",
        ] {
            assert!(!is_name(value), "{value}");
        }
    }
}
