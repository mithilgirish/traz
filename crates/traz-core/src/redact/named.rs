//! Values whose name says that they are secret: `DB_PASSWORD=…`,
//! `"apiKey": "…"`, `--token …`, "the password is …".

use super::Found;
use super::look::{self, Look};
use regex::Regex;
use std::ops::Range;
use std::sync::LazyLock;

/// What a name stands for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Meaning {
    /// Chosen by people, so short and simple values count as well.
    Password,
    /// `pass` and `pw`, which often mean something else.
    Pass,
    PasswordHash,
    Secret,
    Token,
    Key,
    /// `session_key` and the like, which are often only names.
    OtherKey,
    Credentials,
}

impl Meaning {
    fn kind(self) -> &'static str {
        match self {
            Meaning::Password | Meaning::Pass => "password",
            Meaning::PasswordHash => "password hash",
            Meaning::Secret => "secret",
            Meaning::Token => "token",
            Meaning::Key | Meaning::OtherKey => "key",
            Meaning::Credentials => "credentials",
        }
    }
}

/// Where a value stands, which says how certain it is that it is one, and not
/// code or a word of a sentence.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// In quotes, or after an option: `password = "…"`, `--password …`.
    Quoted,
    /// `DB_PASSWORD=…` at the start of a line, as in an `.env` file.
    Setting,
    /// `DB_PASSWORD = …` at the start of a line. This can be code, too.
    Constant,
    /// `password=…`, alone in its line.
    Env,
    /// `password=…` inside of a line.
    Assigned,
    /// To the end of the line: `password: …`.
    Line,
    /// `Password=…;` in a connection string. It can have spaces.
    Connection,
    /// Anywhere else: "the password is … on staging".
    Text,
}

/// Find the values of names such as `DB_PASSWORD`.
pub(super) fn find(text: &str, found: &mut Vec<Found>) {
    static WORD: LazyLock<Regex> = LazyLock::new(|| {
        let words = concat!(
            r"(?i-u:pass|pwd|pw\b|secret|token|credential|authorization|identified by",
            r"|(?:access|account|admin|api|auth|deploy|encryption|hmac|jwt|license|master",
            r"|private|service|session|shared|signing|storage|webhook)[ _-]?key)",
        );
        Regex::new(words).expect("a valid pattern")
    });
    let mut from = 0;
    let mut text = Reader { text, run: 0..0 };
    for word in WORD.find_iter(text.text) {
        if word.start() < from {
            continue;
        }
        let name = whole_name(text.text, word.range());
        from = name.end;
        let Some((value, place)) = text.value_after(&name) else {
            continue;
        };
        let text = text.text;
        let Some((meaning, _)) = meaning(&text[name.clone()]) else {
            continue;
        };
        if is_secret(text, &text[name], meaning, value.clone(), place) {
            from = value.end;
            found.push(Found {
                range: value,
                kind: meaning.kind(),
            });
        }
    }
}

/// What `value` is, if its `name` says that it is a secret.
pub(super) fn kind_of(name: &str, value: &str) -> Option<&'static str> {
    let (meaning, _) = meaning(name)?;
    is_secret(value, name, meaning, 0..value.len(), Place::Quoted).then(|| meaning.kind())
}

/// The name that has the word at `word` in it: `--db-password`, `config.apiKey`.
fn whole_name(text: &str, word: Range<usize>) -> Range<usize> {
    let of_name = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'$');
    let bytes = text.as_bytes();
    let before = bytes[..word.start].iter().rev().take_while(|b| of_name(b));
    let after = bytes[word.end..].iter().take_while(|b| of_name(b));
    let (start, mut end) = (word.start - before.count(), word.end + after.count());
    // The end of a sentence, or an arrow: `token->…`.
    while end > word.end && matches!(bytes[end - 1], b'.' | b'-') {
        end -= 1;
    }
    start..end
}

/// What can stand between a name and its value.
static LINK: LazyLock<Regex> = LazyLock::new(|| {
    let link = concat!(
        // The end of the name: `"password"`, `**Password**`.
        r#"^(?:\\*["'`])?\*{0,2}(?:"#,
        r"(=)",
        // `password: `, `password := `, `config["password"] = `, `${PASSWORD:-…}`.
        r"|([ \t]*(?:\][ \t]*=|:=|:-|=>|->|→|=|:)\*{0,2}[ \t]*)",
        r"|([ \t]+(?:is|was|to)(?:[ \t]+(?:now|set[ \t]+to))?:?[ \t]+)",
        // `my password for the server is `
        r"|([ \t]+(?:for|of|on)[ \t][ -~&&[^.,;:=]]{1,40}?(?:[ \t]is|:|[ \t]=)[ \t]+)",
        r")",
    );
    Regex::new(link).expect("a valid pattern")
});

/// The same if the value is in quotes.
static LINK_TO_QUOTE: LazyLock<Regex> = LazyLock::new(|| {
    let link = concat!(
        r#"^(?:\\*["'`])?(?:"#,
        // With a type: `password: &str = `.
        r#"[ \t]*:[ \t]*[A-Za-z_&][ -~&&[^=;,(){}"'`]]{0,40}=[ \t]*"#,
        r"|[ \t]*(?:[!=]==?|\?\?=?|\|\|)[ \t]*",
        // `password("…")`
        r"|(\()",
        // `("password", "…")`
        r"|([ \t]*,[ \t]*)",
        // `name="password" value="…"`
        r"|[ \t]+value=",
        // `PASSWORD '…'` in SQL
        r"|([ \t]+))",
    );
    Regex::new(link).expect("a valid pattern")
});

/// Quotes, and what can stand before them: `Some(String::from("…"))`, `b"…"`.
static QUOTE: LazyLock<Regex> = LazyLock::new(|| {
    let quote = concat!(
        r"^(?:(?:[A-Za-z_]+(?:::|\.)){0,4}(?i:from|new|some|ok|of|str|string|secretstr",
        r#"|secretstring|bytes|ref|b64decode)\(){0,3}[A-Za-z&@$]{0,2}(\\*["'`]{1,3})"#,
    );
    Regex::new(quote).expect("a valid pattern")
});

/// Finds the values in a text.
struct Reader<'a> {
    text: &'a str,
    /// The last text without spaces that was read. It is not read again for
    /// every name in it.
    run: Range<usize>,
}

/// Enough of a value to tell what it is.
fn start_of(value: &str) -> &str {
    &value[..value.floor_char_boundary(1000)]
}

impl Reader<'_> {
    /// The value that follows a name.
    fn value_after(&mut self, name: &Range<usize>) -> Option<(Range<usize>, Place)> {
        let text = self.text;
        let (before, own_name, after) =
            (&text[..name.start], &text[name.clone()], &text[name.end..]);
        // `<password>…</password>`
        if after.starts_with('>') && before.ends_with('<') {
            let start = name.end + 1;
            let end = start + start_of(&text[start..]).find(['<', '\n'])?;
            return Some((start..end, Place::Quoted));
        }
        // `--password …`, `-Password …`. A removed line starts with one `-`.
        let option = own_name.starts_with("--")
            || (own_name.starts_with('-') && before.ends_with([' ', '\t']));
        if option && after.starts_with([' ', '\t']) {
            let start = name.end + after.len() - after.trim_start_matches([' ', '\t']).len();
            let value = match QUOTE.captures(&text[start..]) {
                Some(quote) => self.in_quotes(start + quote.get(1)?.start())?,
                None => self.bare(start),
            };
            return Some((value, Place::Quoted));
        }
        // `| password | … |` in a table, `ENV PASSWORD …` in a Dockerfile.
        if after.starts_with(' ') {
            let line = end_of_line(before, 200).trim();
            let cell = after.trim_start().strip_prefix('|').map(str::trim_start);
            let value = match cell {
                Some(cell) if line.starts_with('|') => Some(cell),
                None if line == "ENV" => Some(after.trim_start()),
                _ => None,
            };
            if let Some(value) = value {
                let value = self.bare(text.len() - value.len());
                return Some((value, Place::Line));
            }
        }
        // Most names have no value. This is quicker than the patterns.
        if !after.starts_with([
            '=', ':', ' ', '\t', '"', '\'', '`', '\\', '*', '-', '→', '!', '?', ',', '(', '|',
        ]) {
            return None;
        }
        let Some(link) = LINK.captures(after) else {
            return self.in_quotes_after(name);
        };
        let start = name.end + link.get(0)?.end();
        let assigned = link.get(1).is_some();
        if let Some(quote) = QUOTE.captures(&text[start..]) {
            let quote = quote.get(1)?;
            // `"TOKEN=" + token`: these quotes close the ones before the name.
            let after = text[start + quote.end()..].chars().next();
            let closes = !after.is_some_and(char::is_alphanumeric);
            if assigned && closes && quote.start() == 0 && before.ends_with(quote.as_str()) {
                return None;
            }
            // "values to pass to `…`"
            let place = match link.get(3).or(link.get(4)) {
                Some(_) => Place::Text,
                None => setting(before, own_name, link.get(0)?.as_str()).unwrap_or(Place::Quoted),
            };
            return Some((self.in_quotes(start + quote.start())?, place));
        }
        self.in_quotes_after(name).or_else(|| {
            let link = link.get(0).map_or("", |link| link.as_str());
            self.unquoted(name, start, link)
        })
    }

    /// The value in quotes that follows a name in other ways than an unquoted
    /// one.
    fn in_quotes_after(&mut self, name: &Range<usize>) -> Option<(Range<usize>, Place)> {
        let text = self.text;
        let (before, own_name) = (&text[..name.start], &text[name.clone()]);
        let link = LINK_TO_QUOTE.captures(&text[name.end..])?;
        let start = name.end + link.get(0)?.end();
        let quote = QUOTE.captures(&text[start..])?.get(1)?;
        let (meaning, last) = meaning(own_name)?;
        let value = self.in_quotes(start + quote.start())?;
        let quotes = ['\\', '"', '\'', '`'];
        let possible = if link.get(1).is_some() {
            // `with_password("…")`, but not `hash_token("…")`.
            let function = own_name.rsplit('.').next().unwrap_or(own_name);
            let words = words(function);
            let sets = ["set", "with", "and"].contains(&words[0].as_str());
            last && (sets || words.len() == 1)
        } else if link.get(2).is_some() {
            // `set("password", "…")`, but not a list of words.
            let call = before.trim_end_matches(quotes).ends_with('(');
            let end = text[value.end..].trim_start_matches(quotes);
            last && call && end.starts_with([')', ','])
        } else if link.get(3).is_some() {
            last && quote.as_str() == "'" && meaning == Meaning::Password
        } else {
            true
        };
        possible.then_some((value, Place::Quoted))
    }

    /// The value without quotes that starts at `start`, after `link`.
    fn unquoted(
        &mut self,
        name: &Range<usize>,
        start: usize,
        link: &str,
    ) -> Option<(Range<usize>, Place)> {
        let text = self.text;
        let (before, own_name) = (&text[..name.start], &text[name.clone()]);
        if link == "=" && in_connection_string(before) {
            // These end at a semicolon and can have spaces.
            let rest = &text[start..];
            let end = start_of(rest).find([';', '"', '\'', '`', '\n']);
            let end = start + end.unwrap_or_else(|| start_of(rest).len());
            return Some((start..end, Place::Connection));
        }
        let mut value = self.bare(start);
        let part = start_of(&text[value.clone()]);
        // `https://x-access-token:…@host` is found as an address.
        if link == ":" && before.ends_with("://") && part.contains('@') {
            return None;
        }
        let goes_on = text[value.end..].starts_with([' ', '\t', '"', '\'', '`']);
        let is_call = is_call(part, goes_on);
        let setting = setting(before, own_name, link);
        if setting == Some(Place::Setting) {
            return (!is_call).then_some((value, Place::Setting));
        }
        let end = if link.trim() == ":-" {
            // `${PASSWORD:-…}`
            part.find('}')
        } else if before.ends_with(['?', '&']) {
            // `?token=…&page=2`
            text[value.clone()].find(['&', '#'])
        } else {
            NEXT.find(part).map(|next| next.start())
        };
        value.end = end.map_or(value.end, |end| start + end);
        let whole = value.end;
        while text[value.clone()].ends_with([',', ';', ')', ']', '}', ':'])
            || (text[value.clone()].ends_with('.') && !text[value.clone()].ends_with(".."))
        {
            value.end -= 1;
        }
        let part = start_of(&text[value.clone()]);
        // `token: Vec<u8>`, `password=get(…)`, `key: |x| …`, `secret: !Ref Name`
        let code = part.contains(['(', ')', '[', ']', '{', '}', '<', '>'])
            || part.trim_end_matches('=').contains('=') && link != "="
            || part.starts_with(['|', '+', '?', ',', ';', ')'])
            || (part.starts_with(['!', '&', '*', '-', '>', ':', '=']) && link != "=");
        let rest = text[whole..].trim_start_matches([' ', '\t']);
        let ends_the_line = value.end == whole
            && (rest.is_empty() || rest.starts_with(['\n', '\r', '"', '\'', '`', '#', '\\']));
        // `x7}Kq2mXw9vT` is not, if it cannot be anything but the value.
        let alone = link == "=" || setting.is_some() || (link == ": " && ends_the_line);
        if code && (is_call || !alone || look::is_plain(part)) {
            return None;
        }
        // `password: Type = …`
        if link.trim() == ":" && rest.starts_with('=') {
            return None;
        }
        // `password=default)` and `config.token=value;` are code.
        let argument = own_name.contains('.') || text[value.end..].starts_with([',', ')']);
        let of_code = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.');
        // `API_TOKEN = access_token`
        let is_name = part.chars().all(of_code)
            && (look::is_name(part) || !part.contains(|c: char| c.is_ascii_digit()));
        let place = match link {
            "=" if starts_a_line(before) && ends_the_line => Place::Env,
            "=" if !argument => Place::Assigned,
            _ if setting.is_some() && ends_the_line && !is_name => Place::Constant,
            // `token = other_token` is code, `token: my_secret_phrase` is not.
            _ if link.trim_end().ends_with('=') && part.chars().all(of_code) => Place::Text,
            _ if ends_the_line => Place::Line,
            _ => Place::Text,
        };
        Some((value, place))
    }

    /// The text in the quotes at `at`. If they do not close in this line, up to
    /// the next space.
    fn in_quotes(&mut self, at: usize) -> Option<Range<usize>> {
        let text = self.text;
        let escapes = text[at..].len() - text[at..].trim_start_matches('\\').len();
        let quote = text[at + escapes..].chars().next()?;
        let same = text[at + escapes..].chars().take_while(|c| *c == quote);
        let count = same.take(3).count();
        // `""` is an empty text, `"""` opens a long one.
        if count == 2 {
            return None;
        }
        let quotes = &text[at..at + escapes + count];
        let start = at + quotes.len();
        let mut escaped = 0;
        for (at, c) in text[start..].char_indices() {
            // The longest secrets, files in base64, have some thousand characters.
            if c == '\n' || at > 50_000 {
                break;
            }
            // `"a\"b"`
            if (c == quote || (c == '\\' && escapes > 0))
                && escaped % 2 == 0
                && text[start + at..].starts_with(quotes)
            {
                return Some(start..start + at);
            }
            escaped = if c == '\\' { escaped + 1 } else { 0 };
        }
        Some(self.bare(start))
    }

    /// The text from `start` to the next space or quote. In code, `\n` in a text
    /// is one as well.
    fn bare(&mut self, start: usize) -> Range<usize> {
        if !self.run.contains(&start) {
            let mut before = ' ';
            let end = self.text[start..].char_indices().find(|(at, c)| {
                let next = &self.text[start + at + c.len_utf8()..];
                let escape = *c == '\\' && before != '\\' && next.starts_with(['n', 'r', 't']);
                before = *c;
                c.is_whitespace() || matches!(c, '"' | '\'' | '`') || escape
            });
            self.run = start..end.map_or(self.text.len(), |(at, _)| start + at);
        }
        start..self.run.end
    }
}

/// The start of the next value: `password=…&page=2`, `password=…;database=…`.
static NEXT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[&;][A-Za-z][A-Za-z0-9_. -]{0,30}=").expect("a valid pattern"));

/// The end of `text`, at most `length` bytes of its last line.
fn end_of_line(text: &str, length: usize) -> &str {
    let from = text.floor_char_boundary(text.len().saturating_sub(length));
    text[from..].rsplit('\n').next().unwrap_or_default()
}

/// Whether nothing else is before a name in its line: `+export `, `- "`.
fn starts_a_line(before: &str) -> bool {
    let line = end_of_line(before, 40).trim_start_matches(['+', '-', ' ', '\t', '"', '\'', '`']);
    ["", "export", "set", "ENV", "ARG", "-e", "env"].contains(&line.trim_end())
}

/// The place of a value that follows a constant at the start of a line, if `link`
/// sets it.
fn setting(before: &str, name: &str, link: &str) -> Option<Place> {
    let constant = !name.contains(|c: char| c.is_ascii_lowercase());
    if !constant || link.trim_matches([' ', '\t']) != "=" || !starts_a_line(before) {
        return None;
    }
    Some(match link {
        "=" => Place::Setting,
        _ => Place::Constant,
    })
}

/// Whether `text` can be nothing but names and what stands between them in code:
/// `+token+`, `), name]`.
fn is_only_code(text: &str) -> bool {
    let of_code = |c: char| c.is_alphanumeric() || " _.()[]{}+,;=-".contains(c);
    text.chars().all(of_code) && look::is_plain(text)
}

/// Whether `value` is code: `get(…)`, `os.environ[…]`, `(a b)` in a shell. If it
/// `goes_on` after a space or a quote, the end is not there.
fn is_call(value: &str, goes_on: bool) -> bool {
    static CALL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:[A-Za-z_][A-Za-z0-9_.:]*)?[(\[]").expect("a valid pattern")
    });
    let closed = value.trim_end_matches([';', ',']).ends_with([')', ']']);
    // `A==b`, `A=>b`
    let operator = value.strip_prefix(['=', '>']);
    operator.is_some_and(is_only_code)
        || CALL
            .find(value)
            .is_some_and(|call| look::is_plain(call.as_str()) && (goes_on || closed))
}

/// Whether `before` is the start of one: `Server=db;User Id=sa;`.
fn in_connection_string(before: &str) -> bool {
    static PARTS: LazyLock<Regex> = LazyLock::new(|| {
        let parts = concat!(
            r"(?i)(?:server|data source|database|initial catalog|user id|uid|host|provider",
            r"|driver|endpoint|accountname)=[^;]*;(?:[^;]*;)*[ \t]*$",
        );
        Regex::new(parts).expect("a valid pattern")
    });
    before.trim_end_matches([' ', '\t']).ends_with(';') && PARTS.is_match(end_of_line(before, 300))
}

/// What a name stands for, and whether it ends with the word that says so.
/// `None` if its value is no secret, as with `tokenizer`, `token_type` and
/// `password_hint`.
#[rustfmt::skip]
fn meaning(name: &str) -> Option<(Meaning, bool)> {
    /// What follows in the names of harmless values.
    const HARMLESS: &[&str] = &[
        "action", "age", "alg", "algo", "algorithm", "alias", "arn", "at", "attempts", "audience",
        "auth", "aware", "based", "bound", "budget", "button", "class", "color", "column", "command",
        "component", "cost", "count", "created", "date", "days", "description", "digest", "dir", "directory",
        "driven", "efficient", "email", "enabled", "encoding", "endpoint", "env", "error", "errors",
        "estimate", "event", "exp", "expiration", "expire", "expires", "expiry",
        "field", "file", "filename", "fingerprint", "form", "format", "group", "header", "help",
        "hint", "hook",
        "host", "hours", "icon", "id", "ids", "index", "input", "interval", "issuer", "kind", "label", "len", "length",
        "less", "lifetime", "limit", "line", "location", "manager", "max", "message", "method", "mgr",
        "min", "minutes", "mode", "model", "ms", "name", "names", "offset", "optimised", "optimized", "owner", "page", "param", "parameter",
        "path", "pattern", "permissions", "placeholder", "policy", "pos", "position", "prefix",
        "prompt", "provider", "realm", "ref", "reference", "regex", "region", "required",
        "requirements", "role", "rule", "rules", "saving", "savings", "scope", "scopes", "screen", "seconds", "server", "size",
        "source", "start", "state", "status", "store", "strategy", "strength", "style", "suffix",
        "table", "text", "time", "timeout", "title", "ttl", "type", "types", "uri", "url",
        "usage", "user", "username", "valid", "validation", "validator", "var", "variable",
        "version", "view",
    ];
    /// What comes before in the names of tokens that are no secrets.
    const NO_SECRET: &[&str] = &[
        "bos", "cancel", "cancellation", "cls", "continuation", "cursor", "design", "eos", "mask",
        "max", "next", "num", "pad", "page", "prev", "previous", "public", "sep", "special",
        "stop", "sync", "unk",
    ];
    const OF_KEYS: &[&str] = &[
        "access", "api", "auth", "deploy", "encryption", "hmac", "jwt", "license", "master",
        "private", "secret", "signing", "webhook",
    ];
    const OF_OTHER_KEYS: &[&str] = &["account", "admin", "service", "session", "shared", "storage"];
    let words = words(name);
    // `password2`
    let word = |at: usize| words.get(at).map(|w| w.trim_end_matches(|c: char| c.is_ascii_digit()));
    let before = |at: usize| at.checked_sub(1).and_then(word).unwrap_or_default();
    let last = |at: usize| at + 1 == words.len();
    let meaning_of = |at: usize| {
        let word = word(at)?;
        // `PGPASSWORD`, `authtoken`
        let ends = |ends: &[&str]| ends.iter().any(|end| word.ends_with(end));
        let key = matches!(word, "key" | "keys");
        if ends(&["password", "passwords", "passwd", "passphrase", "passcode", "pwd"])
            || (word == "by" && before(at) == "identified")
        {
            Some(Meaning::Password)
        } else if matches!(word, "pass" | "pw") && last(at) {
            Some(if at == 0 { Meaning::Pass } else { Meaning::Password })
        } else if ends(&["secret", "secrets"]) {
            Some(Meaning::Secret)
        } else if ends(&["token"]) || word == "authorization" {
            (!NO_SECRET.contains(&before(at))).then_some(Meaning::Token)
        } else if word == "tokens" {
            ["access", "api", "auth", "bearer", "refresh"]
                .contains(&before(at))
                .then_some(Meaning::Token)
        } else if ends(&["credential", "credentials"]) {
            // `Access-Control-Allow-Credentials: true`
            (before(at) != "allow").then_some(Meaning::Credentials)
        } else if ends(&["apikey", "apikeys", "accesskey", "accountkey", "privatekey", "secretkey"])
            || (key && OF_KEYS.contains(&before(at)))
        {
            Some(Meaning::Key)
        } else if key && OF_OTHER_KEYS.contains(&before(at)) {
            Some(Meaning::OtherKey)
        } else {
            None
        }
    };
    let (at, meaning) = (0..words.len())
        .rev()
        .find_map(|at| Some((at, meaning_of(at)?)))?;
    let hashed = (at + 1..words.len()).filter_map(word).any(|word| word == "hash");
    let harmless = (at + 1..words.len())
        .filter_map(word)
        .any(|word| HARMLESS.contains(&word))
        || (hashed && meaning != Meaning::Password)
        || (words.iter().any(|word| word == "public") && meaning != Meaning::Password);
    let meaning = if hashed { Meaning::PasswordHash } else { meaning };
    (!harmless).then_some((meaning, last(at)))
}

/// The words of a name in small letters: `dbPassword` is `db` and `password`.
fn words(name: &str) -> Vec<String> {
    let mut words = Vec::new();
    for part in name.split(|c: char| !c.is_ascii_alphanumeric()) {
        let bytes = part.as_bytes();
        let mut start = 0;
        for at in 1..bytes.len() {
            // `apiKey`, `JWTSecret`
            let small = |at: usize| bytes.get(at).is_some_and(u8::is_ascii_lowercase);
            if bytes[at].is_ascii_uppercase() && (small(at - 1) || small(at + 1)) {
                words.push(part[start..at].to_ascii_lowercase());
                start = at;
            }
        }
        if start < part.len() {
            words.push(part[start..].to_ascii_lowercase());
        }
    }
    words
}

/// Whether what the constant `name` is set to is a secret. Nearly everything is, as
/// long as it is no blank and no variable.
fn is_secret_setting(name: &str, meaning: Meaning, value: &str, place: Place) -> bool {
    /// In the names of messages: `INVALID_TOKEN = "…"`.
    const OF_MESSAGES: &[&str] = &[
        "bad",
        "blank",
        "change",
        "confirm",
        "empty",
        "enter",
        "err",
        "error",
        "expired",
        "forgot",
        "incorrect",
        "invalid",
        "message",
        "missing",
        "msg",
        "no",
        "reset",
        "short",
        "show",
        "unknown",
        "weak",
        "wrong",
    ];
    /// What says nothing about a value.
    const OF_NAMES: &[&str] = &[
        "access",
        "api",
        "auth",
        "authorization",
        "bearer",
        "cookie",
        "header",
        "id",
        "key",
        "name",
        "password",
        "secret",
        "token",
        "x",
    ];
    let password = meaning == Meaning::Password;
    let length = value.chars().count();
    if length < if password { 4 } else { 6 } || look::stands_for_another(value) {
        return false;
    }
    let look = look::look(value);
    // `30days`, `v1.2.3`
    let number = look == Look::Number && !value.bytes().all(|b| b.is_ascii_digit());
    if number && !password {
        return false;
    }
    let last = self::meaning(name).is_some_and(|(_, last)| last);
    let phrase = value.contains(char::is_whitespace);
    if place == Place::Setting {
        return last || !phrase;
    }
    // In code, constants are also messages, and names of fields and cookies.
    let (of_name, of_value) = (words(name), words(value));
    let of_message = of_name.iter().any(|w| OF_MESSAGES.contains(&w.as_str()));
    let known = |w: &String| of_name.contains(w) || OF_NAMES.contains(&w.as_str());
    if phrase {
        let about_secrets = of_value.iter().any(|w| OF_NAMES.contains(&w.as_str()));
        return last && !of_message && !about_secrets && !value.ends_with(['.', ':', '?']);
    }
    look == Look::Random || !(of_message || of_value.iter().all(known))
}

/// Whether the value at `range` is a secret, and not a word, a name in code or a
/// placeholder.
fn is_secret(text: &str, name: &str, meaning: Meaning, range: Range<usize>, place: Place) -> bool {
    let mut value = &text[range.clone()];
    // In single quotes, `$` starts no variable.
    if let Some(rest) = value.strip_prefix('$')
        && text[..range.start].ends_with('\'')
    {
        value = rest;
    }
    // The start of one, `Xk3R9pLm2QwZ8vTn5Yb7...`, but not `sk-...`.
    let value = value.trim_end_matches("...").trim_end_matches('…');
    let place = match (meaning, place) {
        // These names often mean something else.
        (Meaning::Pass | Meaning::PasswordHash | Meaning::OtherKey, Place::Setting) => Place::Env,
        (Meaning::Pass | Meaning::PasswordHash | Meaning::OtherKey, Place::Constant) => {
            Place::Quoted
        }
        (_, Place::Setting | Place::Constant) => {
            return is_secret_setting(name, meaning, value, place);
        }
        _ => place,
    };
    let length = value.chars().count();
    // `"--token"`, or the end of a text: `"Bearer " + token + "…"`.
    let of_code = value.starts_with("--")
        || (place == Place::Quoted && value.starts_with(['+', ')', ',', ']', '}', ';']));
    if length < 4 || (of_code && is_only_code(value)) {
        return false;
    }
    let look = look::look(value);
    if value.contains(char::is_whitespace) && place != Place::Connection {
        // `Tr0ub4dor&3 horse`, but not `Enter your password`.
        let random = |word: &str| look::look(word) == Look::Random && !look::is_plain(word);
        return place == Place::Quoted
            && matches!(meaning, Meaning::Password | Meaning::Secret)
            && look > Look::Harmless
            && value.split_whitespace().any(random);
    }
    // `accessTokenFromHeader` is code.
    let words = matches!(look, Look::Words | Look::Numbered) && !look::is_name(value);
    let long = look == Look::Random || (words && length >= 20);
    // `letmein2026`, but not `test-token-1`.
    let one_word = words && !value.contains(['-', '_', '.', '/', ':']);
    let number = value.bytes().all(|b| b.is_ascii_digit());
    match (meaning, place) {
        (Meaning::Password, Place::Quoted | Place::Line) => {
            look >= Look::Numbered || number || long
        }
        (_, Place::Connection) => look > Look::Harmless,
        (Meaning::Password, Place::Env | Place::Assigned) => look > Look::Harmless,
        (Meaning::Password, Place::Text) => {
            length >= 6 && (look >= Look::Numbered || number) || look == Look::Random
        }
        // `pass: hunter2`, but not `PASS: test_login2`.
        (Meaning::Pass, Place::Line) => {
            name == "pass" && (look == Look::Random || (look == Look::Numbered && one_word))
        }
        (Meaning::Pass, Place::Text) => false,
        (Meaning::Pass, _) => look >= Look::Numbered,
        (Meaning::PasswordHash, _) => length >= 20 && look == Look::Random,
        (Meaning::OtherKey, Place::Text) => false,
        (Meaning::OtherKey, _) => length >= 12 && look == Look::Random,
        (_, Place::Text) => length >= 8 && look == Look::Random,
        _ => length >= 8 && (long || (look == Look::Numbered && one_word)),
    }
}

#[cfg(test)]
mod tests {
    use crate::redact::{REDACTED, find, redact};
    use std::borrow::Cow;

    #[test]
    fn values_with_a_name_that_says_so_are_hidden() {
        // The secret stands between the marks.
        for text in [
            // Settings and code.
            "password=«hunter2»",
            "password = \"«hunter2»\"",
            "password: «hunter2»",
            "+  password: «hunter2»\n+  user: me",
            "Password: «Tr0ub4dor&3»",
            "**Password:** «hunter2»",
            "passwd = '«qwerty123456»'",
            "pass: «hunter2»",
            "export DB_PASSWORD=«correct-horse»",
            "DB_PASS=«hunter2»\nDB_HOST=localhost",
            "PGPASSWORD=«hunter2» psql -h db",
            "$env:DB_PASSWORD = \"«hunter2»\"",
            "ENV DB_PASSWORD «hunter2»",
            "spring.datasource.password=«hunter2»",
            "\"DB_PASSWORD=«hunter2»\\nDB_HOST=localhost\"",
            "{\"db\": {\"password\": \"«hunter2»\", \"port\": 5432}}",
            "{\\\"password\\\":\\\"«hunter2»\\\"}",
            "password => '«hunter2»',",
            "os.environ[\"DB_PASSWORD\"] = \"«hunter2»\"",
            "config.set(\"password\", \"«hunter2»\")",
            "std::env::set_var(\"API_KEY\", \"«Zk9fLq2mXw7RtY4u»\")",
            "Client::new().with_password(\"«hunter2»\")",
            "password: str = \"«hunter2»\"",
            "const password: string = \"«hunter2»\";",
            "password: Some(String::from(\"«hunter2»\")),",
            "if password == \"«hunter2»\" {",
            "${DB_PASSWORD:-«hunter2»}",
            "<password>«hunter2»</password>",
            "<add key=\"password\" value=\"«hunter2»\" />",
            "API_KEY=«Zk9fLq2mXw7RtY4u»",
            "\"apiKey\": \"«Zk9fLq2mXw7RtY4u»\",",
            "client_secret = '«b7f3c1d9e8a24f60»'",
            "JWT_SECRET=«my-very-long-signing-phrase»",
            "token = \"«a8f5f167f44f4964e6c998dee827110c»\"",
            "auth_token: «a8f5f167f44f4964e6c998dee827110c»",
            "aws_secret_access_key = «abcdEFGHijklMNOPqrstUVWXyz0123456789+/ab»",
            // Commands, addresses and connection strings.
            "app --password «hunter2» --verbose",
            "app --token=«a8f5f167f44f4964e6c998dee827110c»",
            "https://a.example/?access_token=«a8f5f167f44f4964e6c998dee827110c»&page=2",
            "Server=db;User Id=sa;Password=«correct horse battery»;Database=app",
            "CREATE USER app WITH PASSWORD '«hunter2»';",
            "CREATE USER 'app'@'%' IDENTIFIED BY '«hunter2»';",
            // Sentences and tables.
            "my password is «hunter2»",
            "The password for the staging server is «Winter2026!»",
            "changed the password to «Tr0ub4dor&3» today",
            "the new password: \"«hunter2»\"",
            "| user | me |\n| password | «hunter2» |",
            // In `.env` files, everything is a value.
            "DB_PASSWORD=«x7}Kq2mXw9vT»",
            "DB_PASSWORD=«aB3<kd9f!Lq»",
            "DB_PASSWORD=«x7Kq2)mXw9vT»\nA=1",
            "DB_PASSWORD=«x7Kq2(mXw9vT»",
            "DB_PASSWORD=«+x7Kq2mXw9»",
            "+DB_PASSWORD=«|x7Kq2mXw9,»",
            "DB_PASSWORD=«abc/def/ghi»",
            "DB_PASSWORD=«secret»",
            "DB_PASSWORD=«#Winterfell»",
            "JWT_SECRET=«superSecretJwtSigningKey»",
            "export JWT_SECRET=«my_secret_key» # for tests",
            "API_TOKEN=«123456789012»",
            "DB_PASSWORD=\"«correct horse battery»\"",
            "JWT_SECRET='«my secret phrase»'",
            "DB_PASSWORD = «x7}Kq2mXw9vT»",
            "SECRET_KEY = «my-own-phrase-2026»",
            "SECRET_KEY = '«mySuperSecretValue2026»'",
            "SECRET_KEY = \"«the quick brown fox»\"",
            // What only looks like something else.
            "password = \"«P@ssw0rd.abc»\"",
            "password = \"«&Xk3R9pLm2QwZ8vTn»\"",
            "password = \"«aB3?.xYz9!k»\"",
            "password = \"«x{7Kq2}mXw9»\"",
            "password = \"«)x7Kq2mXw9»\"",
            "password = \"«--x7Kq2mXw9»\"",
            "password = \"«Tr0ub4dor&3 horse»\"",
            "password=«x7}Kq2mXw9vT»",
            "r#\"password=\"«hunter2»\"\"#",
        ] {
            let before = text.replace(['«', '»'], "");
            let start = text.find('«').unwrap();
            let end = text.find('»').unwrap();
            let after = format!(
                "{}{REDACTED}{}",
                &text[..start],
                &text[end + '»'.len_utf8()..]
            );
            assert_eq!(redact(&before), after);
        }
    }

    #[test]
    fn code_settings_and_sentences_stay() {
        for text in [
            // Code that works with secrets.
            "password = os.environ[\"DB_PASSWORD\"]",
            "password = getpass()",
            "let token = next_token(input);",
            "token = other_token",
            "self.token = token;",
            "const token = await getToken();",
            "password: &str = args.password;",
            "password: String,",
            "  api_key: Option<String>,",
            "if token.is_empty() {",
            "assert_eq!(token, \"abc\");",
            "password_hash = hash(password)",
            "fn refresh_token(&self) -> Result<Token> {",
            "headers[\"Authorization\"] = \"Bearer \" + token + \" \"",
            "url = \"https://a.example/?token=\" + token",
            "localStorage.getItem(\"access_token\")",
            "const TOKEN_KEY = \"auth_token\"",
            "CSRF_TOKEN_HEADER = \"X-CSRF-Token\"",
            "IMAGE_REL_ARM64_TOKEN = 0x000C,",
            "TOKENS=(a b)",
            "API_TOKEN=get_token(name)",
            "API_TOKEN = access_token",
            "API_TOKEN = accessToken",
            "API_TOKEN = shop_login",
            "API_TOKEN = load(\"token\")",
            "SESSION_TOKEN = \"session_token\"",
            "AUTH_TOKEN = \"X-Auth-Token\"",
            "INVALID_TOKEN = \"This link does not work any more\"",
            "WRONG_PASSWORD = \"auth/wrong-password\"",
            "ADMIN_PASSWORD = \"Password of the admin\"",
            "\"?token=\"+token+\"&page=2\"",
            "token.trim_start_matches(token, \"--protocol=\")",
            "token = `)${expression})`",
            "token is \"<prefix>_<secret>\"",
            // Names of other things.
            "tokenizer = \"cl100k_base\"",
            "max_tokens=8192",
            "token_type: \"Bearer\"",
            "next_page_token: \"page-2-opaque-marker\"",
            "password_hint = \"Use your work email\"",
            "secret_name: my-app-secret",
            "secretKeyRef: my-app-secret",
            "private_key_path = \"/etc/ssl/private/key.pem\"",
            "ACCESS_TOKEN_EXPIRE_MINUTES = 30",
            "token_expiry: 2026-12-24T10:00:00Z",
            "public_key: \"a8f5f167f44f4964e6c998dee827110c\"",
            "Access-Control-Allow-Credentials: a1b2c3d4e5",
            "\"@inquirer/password\": \"^4.0.23\",",
            "pass_through = true",
            "PASS: test_login2 (12 ms)",
            "bypass = \"route53\"",
            "compass: north1",
            "TOKEN_EXPIRE_SECONDS=604800",
            "REFRESH_TOKEN_DAYS = 30",
            "API_KEY=v1.2.3-beta",
            // Placeholders and references.
            "DB_PASSWORD=${DB_PASSWORD}",
            "DB_PASSWORD=\"$DB_PASSWORD\"",
            "AUTHORIZATION=\"Bearer $TOKEN\"",
            "DB_PASSWORD=/run/secrets/db_password",
            "DB_PASSWORD=your-password",
            "API_KEY={{api_key}}",
            "password: \"\"",
            "password: null",
            "password=********",
            "API_KEY=<your key>",
            "API_KEY=xxxxxxxxxxxx",
            "api_key = \"your-api-key\"",
            "api_key = \"$API_KEY\"",
            "api_key: ${{ secrets.API_KEY }}",
            "SECRET_KEY = \"${SECRET_KEY}\"",
            "token: !Ref AccessToken",
            "db_password: /run/secrets/db_password",
            // Forms and sentences.
            "<input type=\"password\" name=\"password\" placeholder=\"Password\">",
            "\"password\": \"Enter your password\"",
            "the password is required",
            "password must be at least 8 characters",
            "values to pass to `W3CTriples.parse`",
            "- Token-optimized: `traz_recent(format=\"dense\")` -> ~950 tokens",
            "Token-based: `Zk9fLq2mXw7RtY4u`",
            "password: \"md5(password)\"",
            "Token budget: 24000 of 200000",
            "total tokens: 53099 to 1699",
            "Merge branch 'feature/token-refresh'",
            "refactor(auth): split token refresh into its own module",
            "primary key (id), foreign key (user_id)",
            "a8f5f167f44f4964e6c998dee827110c",
        ] {
            assert_eq!(redact(text), text);
            assert!(matches!(redact(text), Cow::Borrowed(_)), "{text}");
        }
    }

    #[test]
    fn the_kind_says_what_the_name_says() {
        for (text, kind) in [
            ("DB_PASSWORD=hunter2", "password"),
            (
                "password_hash: \"$argon2id$v=19$m=65536$c29tZXNhbHQ$Zk9fLq2mXw7RtY4u\"",
                "password hash",
            ),
            ("client_secret=b7f3c1d9e8a24f60", "secret"),
            ("auth_token=b7f3c1d9e8a24f60", "token"),
            ("API_KEY=b7f3c1d9e8a24f60", "key"),
            ("credentials: b7f3c1d9e8a24f60", "credentials"),
        ] {
            let kinds: Vec<_> = find(text).into_iter().map(|found| found.kind).collect();
            assert_eq!(kinds, [kind], "{text}");
        }
    }
}
