//! Keys and tokens that can be told by their shape alone.

use super::Found;
use super::look::{self, Look};
use regex::Regex;
use std::sync::LazyLock;

/// What a key is, and its pattern. The lengths are the shortest ones in use, so
/// that nothing is left of a longer key.
#[rustfmt::skip]
const FORMATS: &[(&str, &str)] = &[
    // AI providers. Many use the format of OpenAI's old keys, `sk-…`.
    ("Anthropic key", r"sk-ant-[A-Za-z0-9_-]{20,}"),
    ("OpenRouter key", r"sk-or-[A-Za-z0-9_-]{32,}"),
    ("Langfuse key", r"sk-lf-[a-f0-9-]{36}"),
    ("OpenAI key", r"sk-(?:proj|svcacct|admin)-[A-Za-z0-9_-]{20,}"),
    ("API key (sk-…)", r"sk-[A-Za-z0-9_-]{32,}"),
    ("Google API key", r"AIza[A-Za-z0-9_-]{35,}"),
    ("Hugging Face token", r"(?:hf|api_org)_[A-Za-z0-9]{34,}"),
    ("Groq key", r"gsk_[A-Za-z0-9]{40,}"),
    ("xAI key", r"xai-[A-Za-z0-9]{40,}"),
    ("Perplexity key", r"pplx-[A-Za-z0-9]{40,}"),
    ("Replicate token", r"r8_[A-Za-z0-9]{37,}"),
    ("ElevenLabs key", r"sk_[a-f0-9]{48,}"),
    ("NVIDIA key", r"nvapi-[A-Za-z0-9_-]{40,}"),
    ("LangSmith key", r"lsv2_(?:pt|sk)_[a-f0-9]{32}_[a-f0-9]{10}"),
    ("Pinecone key", r"pcsk_[A-Za-z0-9]{5,6}_[A-Za-z0-9]{40,}"),
    ("Tavily key", r"tvly-[A-Za-z0-9_-]{24,}"),
    ("Firecrawl key", r"fc-[a-f0-9]{32,}"),
    // Code hosting, packages and CI.
    ("GitHub token", r"ghs_[A-Za-z0-9_-]{16,}(?:\.[A-Za-z0-9_-]{16,}){2}"),
    ("GitHub token", r"gh[pousr]_[A-Za-z0-9]{36,}"),
    ("GitHub token", r"github_pat_[A-Za-z0-9_]{22,}"),
    ("GitLab token", r"gl(?:pat|dt|rt|rtr|ft|soat|ffct|cbt|ptt|imt|agent|oas)-[A-Za-z0-9_-]{20,}(?:\.[a-z0-9]{2}\.?[a-z0-9]{7,})?"),
    ("GitLab token", r"GR1348941[A-Za-z0-9_-]{20,}"),
    ("Bitbucket password", r"ATBB[A-Za-z0-9]{32,}"),
    ("Atlassian token", r"AT(?:ATT|CTT)3[A-Za-z0-9_=-]{40,}"),
    ("npm token", r"npm_[A-Za-z0-9]{36,}"),
    ("PyPI token", r"pypi-AgE[A-Za-z0-9_-]{40,}"),
    ("RubyGems key", r"rubygems_[a-f0-9]{48}"),
    ("crates.io token", r"cio(?:_tp_)?[A-Za-z0-9]{32}(?-u:\b)"),
    ("NuGet key", r"oy2[a-z0-9]{43}(?-u:\b)"),
    ("Docker Hub token", r"dckr_(?:pat|oat)_[A-Za-z0-9_-]{27,}"),
    ("JFrog token", r"(?:AKCp[A-Za-z0-9]{69,}|cmVmd[A-Za-z0-9]{59,})"),
    ("CircleCI token", r"CCIP(?:AT|RJ)_[A-Za-z0-9_]{40,}"),
    ("Buildkite token", r"bkua_[a-z0-9]{40}"),
    ("Postman key", r"PMAK-[a-f0-9]{24}-[a-f0-9]{34}"),
    ("Sourcegraph token", r"sgp_(?:[a-f0-9]{16}_|local_)?[a-f0-9]{40}"),
    // Cloud and hosting.
    ("AWS key", r"(?:AKIA|ASIA|ABIA|ACCA)[A-Z0-9]{16,}"),
    ("AWS key", r"ABSK[A-Za-z0-9+/]{40,}={0,2}"),
    ("Google token", r"ya29\.[A-Za-z0-9_-]{20,}"),
    ("Google client secret", r"GOCSPX-[A-Za-z0-9_-]{20,}"),
    ("DigitalOcean token", r"do[oprs]_v1_[a-f0-9]{40,}"),
    ("Vercel token", r"vc[aikpr]_[A-Za-z0-9]{24,}"),
    ("Netlify token", r"nfp_[A-Za-z0-9]{36,}"),
    ("Heroku key", r"HRKU-[A-Za-z0-9_-]{36,}"),
    ("Fly.io token", r"(?:fo1_[A-Za-z0-9_-]{40,}|fm[12][ar]?_[A-Za-z0-9+/_=,-]{40,})"),
    ("Cloudflare key", r"v1\.0-[a-f0-9]{24}-[a-f0-9]{40,}"),
    ("Tailscale key", r"tskey-[a-z]+-[A-Za-z0-9-]{20,}"),
    ("Databricks token", r"dapi[a-f0-9]{32}(?:-[0-9])?"),
    ("Pulumi token", r"pul-[a-f0-9]{40}"),
    ("Prefect key", r"pnu_[A-Za-z0-9]{36,}"),
    ("Doppler token", r"dp\.(?:ct|pt|st|sa|said|scim|audit)\.(?:[a-z0-9_-]{2,35}\.)?[A-Za-z0-9]{40,}"),
    ("Vault token", r"hv[brs]\.[A-Za-z0-9_-]{24,}"),
    ("1Password token", r"ops_eyJ[A-Za-z0-9+/=_-]{40,}"),
    ("1Password key", r"A3-[A-Z0-9]{6}-[A-Z0-9]{6}-?[A-Z0-9]{5}-[A-Z0-9]{5}-[A-Z0-9]{5}-[A-Z0-9]{5}"),
    ("age key", r"AGE-SECRET-KEY-1[A-Z0-9]{58}"),
    // Databases.
    ("Supabase key", r"(?:sbp_[a-z0-9]{40}|sb_secret_[A-Za-z0-9_-]{20,})"),
    ("PlanetScale token", r"pscale_(?:tkn|pw|oauth)_[A-Za-z0-9=._-]{32,}"),
    ("Airtable token", r"pat[A-Za-z0-9]{14}\.[a-f0-9]{40,}"),
    // Messages and e-mail.
    ("Slack token", r"(?:xoxe\.)?xox[a-z]-[A-Za-z0-9-]{10,}"),
    ("Slack token", r"xapp-[0-9]-[A-Za-z0-9-]{10,}"),
    ("Slack webhook", r"https://hooks\.slack\.com/(?:services|workflows|triggers)/[A-Za-z0-9/_-]+"),
    ("Discord webhook", r"https://(?:[a-z]+\.)?discord(?:app)?\.com/api/webhooks/[0-9]{17,20}/[A-Za-z0-9_-]{40,}"),
    ("SendGrid key", r"SG\.[A-Za-z0-9_-]{20,}\.[A-Za-z0-9_-]{39,}"),
    ("Mailgun key", r"key-[a-f0-9]{32}(?-u:\b)"),
    ("Resend key", r"re_[A-Za-z0-9]{8}_[A-Za-z0-9]{24}(?-u:\b)"),
    // Payments and shops.
    ("Stripe key", r"[rs]k_(?:live|test|prod)_[A-Za-z0-9]{16,}"),
    ("webhook secret", r"whsec_[A-Za-z0-9+/=_-]{24,}"),
    ("Shopify token", r"shp(?:at|ca|pa|ss)_[A-Fa-f0-9]{32}"),
    // Work and monitoring.
    ("Linear key", r"lin_(?:api|oauth)_[A-Za-z0-9]{40,}"),
    ("Notion token", r"(?:ntn_[A-Za-z0-9]{40,}|secret_[A-Za-z0-9]{43}(?-u:\b))"),
    ("Figma token", r"fig[a-z]{1,2}_[A-Za-z0-9_-]{40,}"),
    ("Contentful token", r"CFPAT-[A-Za-z0-9_-]{43,}"),
    ("PostHog key", r"phx_[A-Za-z0-9]{40,}"),
    ("Sentry token", r"sntry[su]_[A-Za-z0-9+/=_-]{40,}"),
    ("Grafana token", r"gl(?:c|sa)_[A-Za-z0-9+/_]{32,}={0,2}"),
    ("New Relic key", r"NRAK-[A-Z0-9]{27}"),
    ("Dynatrace token", r"dt0[a-z]01\.[A-Z0-9]{24}\.[A-Z0-9]{40,}"),
    // Everywhere.
    ("JSON web token", r"eyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}"),
];

/// Those that do not start with something of their own.
#[rustfmt::skip]
const OTHER_FORMATS: &[(&str, &str)] = &[
    ("Telegram bot token", r"[0-9]{8,10}:AA[A-Za-z0-9_-]{32,}"),
    ("Terraform token", r"[A-Za-z0-9]{14}\.atlasv1\.[A-Za-z0-9_=-]{40,}"),
    ("Azure client secret", r"[A-Za-z0-9_~.-]{3}[0-9]Q~[A-Za-z0-9_~.-]{31,}"),
    ("Discord bot token", r"[MNO][A-Za-z0-9_-]{23,27}\.[A-Za-z0-9_-]{6}\.[A-Za-z0-9_-]{27,}"),
];

/// One pattern for all `formats`, each a group of its own. They have to start a
/// word: `my_ghp_…` is no GitHub token. In code and JSON, the letter before one
/// can belong to an escape, as in `"\nghp_…"`, and in an address to an encoded
/// character, as in `%3Dghp_…`.
fn any_of(formats: &[(&str, &str)]) -> Regex {
    let groups: Vec<_> = formats.iter().map(|(_, p)| format!("({p})")).collect();
    let groups = groups.join("|");
    Regex::new(&format!(
        r"(?:(?-u:\b)|\\[nrt]|%[0-9A-Fa-f]{{2}})(?:{groups})"
    ))
    .expect("key formats are valid patterns")
}

/// Find keys and tokens in `text`.
pub(super) fn find(text: &str, found: &mut Vec<Found>) {
    static WITH_PREFIX: LazyLock<Regex> = LazyLock::new(|| any_of(FORMATS));
    static OTHERS: LazyLock<Regex> = LazyLock::new(|| any_of(OTHER_FORMATS));
    for (formats, pattern) in [(FORMATS, &WITH_PREFIX), (OTHER_FORMATS, &OTHERS)] {
        for groups in pattern.captures_iter(text) {
            let key = (0..formats.len()).find_map(|i| Some((formats[i].0, groups.get(i + 1)?)));
            let (kind, key) = key.expect("one group matched");
            if !is_slug(key.as_str()) {
                found.push(Found {
                    range: key.range(),
                    kind,
                });
            }
        }
    }
}

/// Whether what looks like a key is only words, `sk-learn-contrib-…`.
fn is_slug(key: &str) -> bool {
    key.contains(['-', '_'])
        && key.matches(['-', '_']).count() > 2
        && key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || matches!(b, b'-' | b'_'))
}

const BEGIN: &str = "-----BEGIN";
const END: &str = "-----END";

/// Find private keys, `-----BEGIN PRIVATE KEY-----` and the lines that follow.
/// The end can be missing, because long texts are cut.
pub(super) fn find_private(text: &str, found: &mut Vec<Found>) {
    let mut from = 0;
    while let Some(start) = text[from..].find(BEGIN).map(|at| from + at) {
        from = start + BEGIN.len();
        // `-----BEGIN OPENSSH PRIVATE KEY-----`
        let Some(name) = text[from..].split_once("-----").map(|(name, _)| name) else {
            break;
        };
        let private = name.ends_with("PRIVATE KEY") || name.ends_with("PRIVATE KEY BLOCK");
        if !private || name.len() > 50 {
            continue;
        }
        let body = from + name.len() + "-----".len();
        if let Some(end) = end_of_key(text, body) {
            found.push(Found {
                range: start..end,
                kind: super::PRIVATE_KEY,
            });
            from = end;
        }
    }
}

/// Where the private key ends whose lines start at `body`. `None` if no key
/// follows, as in code that looks for the first line of one.
fn end_of_key(text: &str, body: usize) -> Option<usize> {
    static BASE64: LazyLock<Regex> =
        LazyLock::new(|| Regex::new("[A-Za-z0-9+/=]{4,}").expect("a valid pattern"));
    // `DEK-Info: AES-128-CBC,…`. In a string, `\n` ends a line as well.
    static HEADERS: LazyLock<Regex> = LazyLock::new(|| {
        let headers = concat!(
            r#"^(?:(?:[\s0-9"'`,+|>:-]|\\+[nr])*[A-Z][A-Za-z]+(?:-[A-Za-z]+)*: "#,
            r"[^\n\\]{0,80}(?:\n|(?:\\+r)?\\+n))+",
        );
        Regex::new(headers).expect("a valid pattern")
    });
    // Between the lines: in a patch, in quotes, or in one line with `\n`.
    let between = |c: char| c.is_whitespace() || r#"\"'`,+-|>"#.contains(c);
    let mixed = |run: &str| {
        run.bytes().any(|b| b.is_ascii_uppercase()) && run.bytes().any(|b| !b.is_ascii_uppercase())
    };

    // With its last line, most of the text up to there is the key.
    let rest = &text[body..];
    let rest = &rest[..rest.find(BEGIN).unwrap_or(rest.len())];
    if let Some(end) = rest.find(END) {
        let all = rest[..end].chars().filter(|c| !between(*c)).count();
        let key: usize = BASE64
            .find_iter(&rest[..end])
            .filter(|run| run.len() >= 40 || (run.len() >= 16 && mixed(run.as_str())))
            .map(|run| run.len())
            .sum();
        if key * 2 > all {
            let name = end + END.len();
            // `-----END OPENSSH PRIVATE KEY-----`
            let dashes = rest[name..].find("-----").filter(|len| *len <= 50);
            return Some(body + name + dashes.map_or(0, |len| len + "-----".len()));
        }
    }

    // Cut off. After the headers of an encrypted key, take all full lines and
    // the shorter one at the end. Numbers of lines, quotes and `\r\n` can stand
    // between them, but no words.
    let digits = |run: &str| run.bytes().any(|b| b.is_ascii_digit());
    let at = body + HEADERS.find(rest).map_or(0, |headers| headers.end());
    let mut end = None;
    for run in BASE64.find_iter(&rest[at - body..]) {
        let stop = at + run.end();
        let line = run.as_str();
        if line.len() >= 40 && (end.is_some() || (mixed(line) && digits(line))) {
            end = Some(stop);
            continue;
        }
        if line.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let after = text[stop..].trim_start();
        let cut = after.is_empty() || after.starts_with(crate::diff::CUT.trim_start());
        let random = mixed(line) || digits(line) || line.contains(['=', '+', '/']);
        if (end.is_some() && (random || cut)) || (cut && line.len() >= 8 && mixed(line)) {
            end = Some(stop);
        }
        break;
    }
    end
}

/// The password of `mysql -phunter2`, which other programs could read as something
/// else.
const MYSQL: &str = "MySQL password";

/// Whether `value` in `docker run --name mysql -p3306:3306` or `go test mysql
/// -parallel 4` belongs to another option. `command` is what stands before it.
fn is_of_another_option(command: &str, value: &str) -> bool {
    static PORTS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[0-9.]+:[0-9]").expect("a valid pattern"));
    let to_a_server = [" -u", " --user", " -h", " --host"]
        .iter()
        .any(|option| command.contains(option));
    let long_number = value.len() >= 6 && value.bytes().all(|b| b.is_ascii_digit());
    PORTS.is_match(value) || !(to_a_server || long_number || look::look(value) >= Look::Numbered)
}

/// Find `Authorization` headers, `curl -u name:password`, and links that hold
/// their own signature.
pub(super) fn find_in_requests(text: &str, found: &mut Vec<Found>) {
    #[rustfmt::skip]
    const FORMATS: &[(&str, &str)] = &[
        ("bearer token", r"(?i-u:\bbearer[ \t]+([a-z0-9][a-z0-9._~+/-]{15,}=*))"),
        ("authorization header", r#"(?i-u:\bauthorization(?:["'\\]*[ \t]*[:=][ \t]*["'\\]*|["'][ \t]*,[ \t]*["'])(?:basic|token|apikey)[ \t]+([a-z0-9._~+/-]{8,}=*))"#),
        ("signed link", r"(?i-u:[?&](?:(?:x-amz-|x-goog-)?signature|sig)=([a-z0-9%+/_=-]{16,}))"),
        ("password", r#"curl[^\n|;]*?[ \t](?:-u|--user|--proxy-user)[ \t=]*["']?[^\s:"']+:([^\s"']{4,})"#),
        (MYSQL, r#"\b(?:mysql|mariadb)(?:-?[a-z]+)?(?:\.exe)?(?:[ \t][^\n|;]*?)?[ \t]-p["']?([^\s"']{4,})"#),
        ("password", r#"sshpass[ \t]+-p[ \t]*["']?([^\s"']{4,})"#),
        ("password", r#"docker[ \t]+login[^\n|;]*?[ \t]-p[ \t]+["']?([^\s"']{4,})"#),
        ("password", r#"redis-cli[^\n|;]*?[ \t](?:-a|--pass)[ \t]+["']?([^\s"']{4,})"#),
    ];
    static ANY: LazyLock<Regex> = LazyLock::new(|| {
        let groups: Vec<_> = FORMATS.iter().map(|(_, pattern)| *pattern).collect();
        Regex::new(&groups.join("|")).expect("request formats are valid patterns")
    });
    for groups in ANY.captures_iter(text) {
        let value = (0..FORMATS.len()).find_map(|i| Some((i, groups.get(i + 1)?)));
        let (format, value) = value.expect("one group matched");
        let kind = FORMATS[format].0;
        let command = &text[groups.get(0).map_or(0, |all| all.start())..value.start()];
        let look = look::look(value.as_str());
        let secret = match kind {
            "password" => look != Look::Harmless,
            MYSQL => look != Look::Harmless && !is_of_another_option(command, value.as_str()),
            _ => {
                let number = value.as_str().bytes().all(|b| b.is_ascii_digit());
                let several = value.len() >= 20 || value.as_str().contains(['-', '_']);
                look >= Look::Numbered || number || (look == Look::Words && several)
            }
        };
        if secret {
            found.push(Found {
                range: value.range(),
                kind,
            });
        }
    }
}

/// Find passwords in addresses, `scheme://user:password@host`. The user goes
/// with it, because some services take the token as the user.
pub(super) fn find_in_urls(text: &str, found: &mut Vec<Found>) {
    for (at, _) in text.match_indices("://") {
        let scheme = text[..at].bytes().next_back();
        if !scheme.is_some_and(|b| b.is_ascii_alphanumeric()) {
            continue;
        }
        let start = at + "://".len();
        let end = text[start..]
            .find(|c: char| c.is_whitespace() || matches!(c, '/' | '"' | '\'' | '`'))
            .map_or(text.len(), |len| start + len);
        let Some(user) = text[start..end].rfind('@') else {
            continue;
        };
        let user = &text[start..start + user];
        if user
            .split_once(':')
            .is_some_and(|(name, password)| is_password_in_url(name, password))
        {
            found.push(Found {
                range: start..start + user.len(),
                kind: "password in an address",
            });
        }
    }
}

/// Whether `password` is one and no placeholder, as in `user:password@host`. Here,
/// `secret` or `my_db_password` can be a real one.
fn is_password_in_url(name: &str, password: &str) -> bool {
    let placeholder = ["password", "passwd", "pass", "pwd", "pw", "p", "b"].contains(&password)
        || password.strip_prefix(':').is_some_and(look::is_plain)
        // `scheme://[user[:password]@]host`, or a pattern that looks for this.
        || (name.contains('[') && look::is_plain(password))
        || look::is_pattern(password);
    !password.is_empty() && !placeholder && !look::is_left_open(password)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::redact::{REDACTED, redact};

    /// One key for each format. `{36}` stands for as many letters and digits,
    /// `{x32}` for the digits of a hash, `{A16}` for capitals and digits, `{a45}`
    /// for small letters and digits, `{d10}` for digits. Written out, GitHub
    /// takes them for real ones.
    #[rustfmt::skip]
    const SAMPLES: &[(&str, &str)] = &[
        ("Anthropic key", "sk-ant-api03-{40}-{40}AA"),
        ("OpenRouter key", "sk-or-v1-{x64}"),
        ("Langfuse key", "sk-lf-{x8}-{x4}-{x4}-{x4}-{x12}"),
        ("OpenAI key", "sk-proj-{40}_{40}-{30}"),
        ("API key (sk-…)", "sk-{48}"),
        ("Google API key", "AIza{35}"),
        ("Hugging Face token", "hf_{34}"),
        ("Groq key", "gsk_{52}"),
        ("xAI key", "xai-{80}"),
        ("Perplexity key", "pplx-{48}"),
        ("Replicate token", "r8_{37}"),
        ("ElevenLabs key", "sk_{x48}"),
        ("NVIDIA key", "nvapi-{64}"),
        ("LangSmith key", "lsv2_pt_{x32}_{x10}"),
        ("Pinecone key", "pcsk_{6}_{63}"),
        ("Tavily key", "tvly-dev-{32}"),
        ("Firecrawl key", "fc-{x32}"),
        ("GitHub token", "ghp_{36}"),
        ("GitHub token", "ghs_{d8}_{36}.{80}.{86}"),
        ("GitHub token", "github_pat_{22}_{59}"),
        ("GitLab token", "glpat-{20}"),
        ("GitLab token", "glpat-{27}.01.{a9}"),
        ("GitLab token", "GR1348941{20}"),
        ("Bitbucket password", "ATBB{32}"),
        ("Atlassian token", "ATATT3{180}={x8}"),
        ("npm token", "npm_{36}"),
        ("PyPI token", "pypi-AgEIcHlwaS5vcmc{100}"),
        ("RubyGems key", "rubygems_{x48}"),
        ("crates.io token", "cio{32}"),
        ("crates.io token", "cio_tp_{32}"),
        ("NuGet key", "oy2{a43}"),
        ("Docker Hub token", "dckr_pat_{27}"),
        ("JFrog token", "AKCp{69}"),
        ("CircleCI token", "CCIPAT_{22}_{x40}"),
        ("Buildkite token", "bkua_{x40}"),
        ("Postman key", "PMAK-{x24}-{x34}"),
        ("Sourcegraph token", "sgp_{x16}_{x40}"),
        ("AWS key", "AKIA{A16}"),
        ("AWS key", "ABSK{124}="),
        ("Google token", "ya29.{100}"),
        ("Google client secret", "GOCSPX-{28}"),
        ("DigitalOcean token", "dop_v1_{x64}"),
        ("Vercel token", "vcp_{24}"),
        ("Netlify token", "nfp_{40}"),
        ("Heroku key", "HRKU-AA{58}"),
        ("Fly.io token", "fo1_{43}"),
        ("Fly.io token", "fm2_{200}"),
        ("Cloudflare key", "v1.0-{x24}-{x146}"),
        ("Tailscale key", "tskey-auth-{17}-{32}"),
        ("Databricks token", "dapi{x32}-2"),
        ("Pulumi token", "pul-{x40}"),
        ("Prefect key", "pnu_{36}"),
        ("Doppler token", "dp.pt.{43}"),
        ("Vault token", "hvs.{90}"),
        ("1Password token", "ops_eyJ{200}"),
        ("1Password key", "A3-{A6}-{A6}-{A5}-{A5}-{A5}-{A5}"),
        ("age key", "AGE-SECRET-KEY-1{A58}"),
        ("Supabase key", "sb_secret_{22}_{8}"),
        ("Supabase key", "sbp_{x40}"),
        ("PlanetScale token", "pscale_tkn_{43}"),
        ("Airtable token", "pat{14}.{x64}"),
        ("Slack token", "xoxb-{d12}-{d13}-{24}"),
        ("Slack token", "xapp-1-{A11}-{d13}-{x64}"),
        ("Slack webhook", "https://hooks.slack.com/services/T{A8}/B{A8}/{24}"),
        ("Discord webhook", "https://discord.com/api/webhooks/{d18}/{68}"),
        ("SendGrid key", "SG.{22}.{43}"),
        ("Mailgun key", "key-{x32}"),
        ("Resend key", "re_{8}_{24}"),
        ("Stripe key", "sk_live_{24}"),
        ("webhook secret", "whsec_{32}"),
        ("Shopify token", "shpat_{x32}"),
        ("Linear key", "lin_api_{40}"),
        ("Notion token", "ntn_{46}"),
        ("Notion token", "secret_{43}"),
        ("Figma token", "figd_{40}"),
        ("Contentful token", "CFPAT-{43}"),
        ("PostHog key", "phx_{43}"),
        ("Sentry token", "sntrys_{100}"),
        ("Grafana token", "glsa_{32}_{x8}"),
        ("New Relic key", "NRAK-{A27}"),
        ("Dynatrace token", "dt0c01.{A24}.{A64}"),
        ("JSON web token", "eyJ{17}.eyJ{40}.{43}"),
        ("Telegram bot token", "{d10}:AA{33}"),
        ("Terraform token", "{14}.atlasv1.{67}"),
        ("Azure client secret", "{3}8Q~{34}"),
        ("Discord bot token", "M{25}.{6}.{38}"),
    ];

    /// The key that `template` describes.
    fn key(template: &str) -> String {
        let mut out = String::new();
        // Any fixed sequence without a pattern will do.
        let mut state = 7_usize;
        let mut rest = template;
        while let Some((before, after)) = rest.split_once('{') {
            let (size, end) = after.split_once('}').unwrap();
            let characters = match size.as_bytes()[0] {
                b'x' => "0123456789abcdef",
                b'A' => "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789",
                b'a' => "abcdefghijklmnopqrstuvwxyz0123456789",
                b'd' => "0123456789",
                _ => "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
            };
            let count: usize = size
                .trim_start_matches(char::is_alphabetic)
                .parse()
                .unwrap();
            out.push_str(before);
            out.extend((0..count).map(|_| {
                state = (state * 1_103_515 + 12_345) % 2_147_483_647;
                char::from(characters.as_bytes()[state % characters.len()])
            }));
            rest = end;
        }
        out + rest
    }

    fn kinds(text: &str) -> Vec<&'static str> {
        crate::redact::find(text)
            .into_iter()
            .map(|found| found.kind)
            .collect()
    }

    #[test]
    fn keys_are_recognised_by_their_format() {
        for (kind, template) in SAMPLES {
            let key = key(template);
            for text in [
                format!("my key is {key} ok"),
                key.clone(),
                format!("({key})"),
                format!("key={key};"),
                format!("print(\"\\n{key}\\n\")"),
            ] {
                let expected = text.replace(&key, REDACTED);
                assert_eq!(redact(&text), expected, "{kind}: {text}");
            }
            assert_eq!(kinds(&format!("see {key}")), [*kind], "{key}");
        }
    }

    #[test]
    fn every_format_has_a_sample() {
        for (kind, pattern) in FORMATS.iter().chain(OTHER_FORMATS) {
            let format = Regex::new(&format!("^(?:{pattern})$")).unwrap();
            let sampled = SAMPLES
                .iter()
                .any(|(name, template)| name == kind && format.is_match(&key(template)));
            assert!(sampled, "{kind}: {pattern}");
        }
    }

    #[test]
    fn a_key_starts_a_word() {
        let key = key("ghp_{36}");
        assert_eq!(
            kinds(&format!("https://a.example/?q%3D{key}")),
            ["GitHub token"]
        );
        for text in [
            format!("my_{key}"),
            format!("x{key}"),
            // Too short for a real one, or only words.
            "ghp_example".to_owned(),
            "sk-learn is a library".to_owned(),
            "sk-learn-contrib-with-a-very-long-package-name".to_owned(),
            "sk-short".to_owned(),
            "AKIA is what they start with".to_owned(),
            "eyJhbGciOiJIUzI1NiJ9".to_owned(),
            "task-1234567890123456789012345678901234567890".to_owned(),
        ] {
            assert_eq!(redact(&text), text);
        }
    }

    #[test]
    fn private_keys_are_hidden_with_all_their_lines() {
        let line = key("{64}");
        let last = key("{30}==");
        let hidden = format!("{REDACTED} (private key)");
        for name in [
            "PRIVATE KEY",
            "RSA PRIVATE KEY",
            "OPENSSH PRIVATE KEY",
            "PGP PRIVATE KEY BLOCK",
        ] {
            let (begin, end) = (
                format!("-----BEGIN {name}-----"),
                format!("-----END {name}-----"),
            );
            for (key, before, after) in [
                (
                    format!("{begin}\n{line}\n{line}\n{last}\n{end}"),
                    "key:\n",
                    "\nnext",
                ),
                // In a patch, in JSON, and as an indented text.
                (format!("{begin}\n+{line}\n+{last}\n+{end}"), "+", "\n+next"),
                (
                    format!("{begin}\\n{line}\\n{last}\\n{end}"),
                    "{\"key\": \"",
                    "\\n\", \"a\": 1}",
                ),
                (
                    format!("{begin}\n    {line}\n    {last}\n    {end}"),
                    "key: |\n    ",
                    "\nnext: 1",
                ),
                // The end was cut off.
                (format!("{begin}\n{line}\n{last}"), "", ""),
                (
                    format!("{begin}\n+{line}\n+{}", &line[..20]),
                    "+",
                    crate::diff::CUT,
                ),
                (
                    format!(
                        "{begin}\nProc-Type: 4,ENCRYPTED\nDEK-Info: AES-128-CBC,00\n\n{line}\n{last}"
                    ),
                    "",
                    "",
                ),
                (
                    format!(
                        "{begin}\\nProc-Type: 4,ENCRYPTED\\nDEK-Info: AES-128-CBC,00\\n\\n{line}\\n{last}"
                    ),
                    "\"",
                    "",
                ),
                // As tools show a file, and with the ends of lines of Windows.
                (
                    format!("{begin}\n2\t{line}\n3\t{line}\n4\t{last}"),
                    "1\t",
                    "",
                ),
                (format!("{begin}\n     2\t{line}"), "     1\t", "\n     3\t"),
                (
                    format!("{begin}\n1001: {line}\n1002: {line}"),
                    "1000: ",
                    "\n",
                ),
                (format!("{begin}\\r\\n{line}\\r\\n{last}"), "", ""),
                // Then something else.
                (
                    format!("{begin}\n{line}\n{line}"),
                    "",
                    "\nand then more words",
                ),
            ] {
                let text = format!("{before}{key}{after}");
                assert_eq!(redact(&text), format!("{before}{hidden}{after}"), "{text}");
            }
        }
    }

    #[test]
    fn code_that_mentions_private_keys_stays() {
        for text in [
            "if text.contains(\"-----BEGIN PRIVATE KEY-----\") {\n    return Err(Error::Secret);\n}\n",
            "/// Starts with `-----BEGIN RSA PRIVATE KEY-----`.\nfn parse(text: &str) {}\n",
            "const BEGIN: &str = \"-----BEGIN PRIVATE KEY-----\";\nconst END: &str = \"-----END PRIVATE KEY-----\";\n",
            "-----BEGIN PRIVATE KEY-----\n...\n-----END PRIVATE KEY-----",
            "find(\"-----BEGIN PRIVATE KEY-----\");\nlet hash = \"n4bQgYhMfWWaL+qgxVrQFaO/TxsrC4Is0V1sFbDwCgg=\";\n",
            "-----BEGIN CERTIFICATE-----\nMIIDXTCCAkWgAwIBAgIJAKL0UG+mRkSvMA0GCSqGSIb3DQEBCwUAMEUxCzAJBgNV\n-----END CERTIFICATE-----",
            "-----BEGIN PUBLIC KEY-----\nMIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAu1SU1LfVLPHCozMxH2Mo\n-----END PUBLIC KEY-----",
        ] {
            assert_eq!(redact(text), text);
        }
    }

    #[test]
    fn secrets_in_requests_and_commands_are_hidden() {
        let token = key("{x40}");
        for (before, secret, after) in [
            (
                "curl -H 'Authorization: Bearer ",
                &*token,
                "' https://a.example",
            ),
            ("Authorization: Basic ", "YWRtaW46aHVudGVyMg==", ""),
            ("{\"Authorization\": \"token ", &token, "\"}"),
            (
                "headers.set(\"Authorization\", \"Basic ",
                "YWRtaW46aHVudGVyMg==",
                "\")",
            ),
            ("BEARER ", &token, "\n"),
            ("Bearer ", "12345678901234567890", ""),
            ("Bearer ", "HWSDANMRBVAHXHPK", ""),
            ("\"Bearer ", "old-login-of-shop", "\""),
            ("https://a.example/file?X-Amz-Signature=", &token, "&x=1"),
            (
                "https://a.example/file?sv=2026&sig=",
                "a1B2c3D4e5F6g7H8%2Fi9%3D",
                "",
            ),
            ("curl -u admin:", "hunter2", " https://a.example"),
            ("curl --user \"admin:", "hunter2", "\" https://a.example"),
            ("mysql -u root -p", "hunter2", " app"),
            ("mysql -uroot -p", "letmein", " app"),
            ("mysqldump -p", "hunter2", " app > app.sql"),
            ("docker exec -it mysql mysql -p", "123456", ""),
            ("sshpass -p '", "hunter2", "' ssh me@host"),
            ("docker login -u me -p ", "hunter2", " registry.example"),
            ("redis-cli -h host -a ", "hunter2", " ping"),
        ] {
            let text = format!("{before}{secret}{after}");
            assert_eq!(redact(&text), format!("{before}{REDACTED}{after}"));
        }
        for text in [
            "Authorization: Bearer <token>",
            "Authorization: Bearer $GITHUB_TOKEN",
            "Authorization: Bearer YOUR_ACCESS_TOKEN_HERE",
            "`Bearer ${session.accessToken}`",
            "bearer authentication and basic authentication",
            "Bearer of bad news",
            "curl -u \"$USER:$PASSWORD\" https://a.example",
            "docker run -p 8080:8080 app",
            "docker run --name mysql -p3306:3306 mysql",
            "docker run -u me --name mysql -p127.0.0.1:3306:3306/tcp mysql",
            "go test ./mysql/... -parallel 4",
            "go test mysql -parallel 4",
            "mkdir -p some/folder && mysql -u root app",
        ] {
            assert_eq!(redact(text), text);
        }
    }

    #[test]
    fn passwords_in_addresses_are_hidden_with_the_user() {
        for (address, hidden) in [
            (
                "postgres://admin:s3cret-pw@db.internal:5432/app",
                "postgres://{}@db.internal:5432/app",
            ),
            ("redis://:hunter2@cache:6379/0", "redis://{}@cache:6379/0"),
            (
                "mongodb+srv://app:p%40ss@cluster.example/db",
                "mongodb+srv://{}@cluster.example/db",
            ),
            // GitHub takes the token as the user.
            (
                "https://abcdef123456:x-oauth-basic@github.com/a/b",
                "https://{}@github.com/a/b",
            ),
            ("https://me:pa@ss-word@host/x", "https://{}@host/x"),
            ("postgres://admin:secret@db/x", "postgres://{}@db/x"),
            ("postgres://app:my_db_password@db/x", "postgres://{}@db/x"),
            ("https://user:p{a}ss9@host", "https://{}@host"),
            ("https://${USER}:hunter2@host", "https://{}@host"),
            (
                "https://x-access-token:x7Kq2mXw9vT4@github.com/a/b.git",
                "https://{}@github.com/a/b.git",
            ),
        ] {
            assert_eq!(redact(address), hidden.replace("{}", REDACTED));
        }
        for text in [
            "https://user:password@example.com/path",
            "https://user:pass@example.com/path",
            "postgres://${DB_USER}:${DB_PASSWORD}@${DB_HOST}/app",
            "postgres://user:<password>@host/db",
            "postgres://{}:{}@{}/app",
            "postgres://{user}:{password}@host/app",
            "https://git:$GITHUB_TOKEN@github.com/a/b",
            "https://user:********@host",
            "postgres://[user[:password]@]host",
            "https://[^:]+:[^@]+@host",
            "https://user@example.com/path",
            "git@github.com:mithilgirish/traz.git",
            "ssh://git@github.com:22/mithilgirish/traz.git",
            "see http://localhost:4000/events and mail me@example.com",
        ] {
            assert_eq!(redact(text), text);
        }
    }
}
