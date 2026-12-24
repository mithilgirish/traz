//! Files that hold secrets, whose changes are not recorded.

use crate::diff::{CUT, is_cut, split};
use std::borrow::Cow;

/// What replaces the diff of a file that holds secrets.
pub const SECRETS_FILE_DIFF: &str = "[traz: changes to this secrets file are not recorded]";

/// Whether `path` is a file that holds secrets, whose changes traz does not
/// record: `.env` files (not `.env.example` and the like), private keys and
/// certificates, and credential files.
pub fn is_secrets_file(path: &str) -> bool {
    let path = path
        .trim_matches('"')
        .to_ascii_lowercase()
        .replace('\\', "/");
    let name = path.rsplit('/').next().unwrap_or_default();
    let template = ["example", "sample", "template", "dist", "default"]
        .iter()
        .any(|word| name.contains(word));
    let env = name
        .strip_prefix(".env")
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(['.', '-', '_']));
    let ssh = ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"]
        .iter()
        .any(|key| name.starts_with(key));
    const NAMES: &[&str] = &[
        ".dockercfg",
        ".envrc",
        ".git-credentials",
        ".htpasswd",
        ".my.cnf",
        ".netrc",
        ".npmrc",
        ".pgpass",
        ".pypirc",
        ".s3cfg",
        ".secrets",
        ".vault-token",
        "_netrc",
        "credentials",
        "credentials.json",
        "kubeconfig",
        "serviceaccountkey.json",
    ];
    const PATHS: &[&str] = &["/.docker/config.json", "/.kube/config"];
    const EXTENSIONS: &[&str] = &[
        "asc", "env", "jks", "kdbx", "key", "keystore", "p12", "pem", "pfx", "ppk", "tfstate",
    ];
    // `secrets.yaml`, `.secrets.toml`
    const CONFIG: &[&str] = &["ini", "json", "properties", "toml", "yaml", "yml"];
    let (stem, extension) = name.rsplit_once('.').unwrap_or((name, ""));
    ((env || (extension == "env" && !stem.is_empty())) && !template)
        || (ssh && extension != "pub")
        || NAMES.contains(&name)
        || PATHS.iter().any(|end| format!("/{path}").ends_with(end))
        || (!stem.is_empty() && EXTENSIONS.contains(&extension) && extension != "env")
        || (matches!(stem, "secrets" | ".secrets") && CONFIG.contains(&extension))
}

/// The files that a line of a patch names, if it is one of those that do.
fn names_files(line: &str) -> Option<&str> {
    const STARTS: &[&str] = &[
        "diff --git ",
        "diff --cc ",
        "diff --combined ",
        "diff ",
        "--- ",
        "+++ ",
        "rename from ",
        "rename to ",
        "copy from ",
        "copy to ",
        "Index: ",
        // Patches as Codex writes them.
        "*** Update File: ",
        "*** Add File: ",
        "*** Delete File: ",
        "*** Move to: ",
    ];
    STARTS.iter().find_map(|start| line.strip_prefix(start))
}

/// Whether `line` of a patch names a file that holds secrets.
fn names_secrets_file(line: &str) -> bool {
    // Two names in one line, and names with spaces.
    names_files(line).is_some_and(|names| names.split_whitespace().any(is_secrets_file))
}

/// The parts of `diff`, one for each file.
fn parts(diff: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    for file in split(diff) {
        let mut rest = file.patch;
        // Codex writes several files without the lines that `split` looks for.
        while let Some(at) = rest
            .match_indices("\n*** ")
            .map(|(at, _)| at + 1)
            .find(|at| rest[*at..].lines().next().is_some_and(is_codex_file))
        {
            parts.push(&rest[..at]);
            rest = &rest[at..];
        }
        parts.push(rest);
    }
    parts
}

/// Where the patch starts in one of the [`parts`]. The message of a commit or a
/// list of its files can stand above the first one.
fn start_of_patch(part: &str) -> usize {
    let mut at = 0;
    for line in part.split_inclusive('\n') {
        if names_files(line).is_some() {
            return at;
        }
        at += line.len();
    }
    0
}

fn is_codex_file(line: &str) -> bool {
    line.starts_with("*** ") && !line.starts_with("*** Move to: ") && names_files(line).is_some()
}

/// Replace the changes to secrets files in a patch with a note, and keep the
/// lines that name the file, so that it is clear that it changed.
pub fn drop_secrets_file_diffs(diff: &str) -> Cow<'_, str> {
    if !diff.lines().any(names_secrets_file) {
        return Cow::Borrowed(diff);
    }
    let mut out = String::with_capacity(diff.len());
    for part in parts(diff) {
        let (text, part) = part.split_at(start_of_patch(part));
        out.push_str(text);
        let git = part.starts_with("diff ");
        // The lines above the changes, without `new file mode …` and the like.
        let above = part
            .split_inclusive('\n')
            .take_while(|line| !line.starts_with("@@") && !is_change(line))
            .filter(|line| names_files(line).is_some());
        let above: Vec<&str> = above.collect();
        if !above.iter().any(|line| names_secrets_file(line)) {
            out.push_str(part);
            continue;
        }
        for line in above.into_iter().take(if git { 1 } else { usize::MAX }) {
            out.push_str(line);
            if !line.ends_with('\n') {
                out.push('\n');
            }
        }
        out.push_str(SECRETS_FILE_DIFF);
        out.push('\n');
        if is_cut(part) {
            out.push_str(CUT.trim_start());
        }
    }
    if out == diff {
        return Cow::Borrowed(diff);
    }
    Cow::Owned(out)
}

/// Whether `line` is one that a patch adds, removes or shows.
fn is_change(line: &str) -> bool {
    line.starts_with(['+', '-', ' ']) && !line.starts_with("+++ ") && !line.starts_with("--- ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_files_are_recognised() {
        for path in [
            ".env",
            "app/.env.production",
            ".env-prod",
            "config/production.env",
            ".envrc",
            ".npmrc",
            "deploy/server.pem",
            "certs/tls.key",
            "~/.ssh/id_ed25519",
            "id_rsa_work",
            "infra/terraform.tfstate",
            ".aws/credentials",
            ".docker/config.json",
            "/home/me/.kube/config",
            ".streamlit/secrets.toml",
            "config/secrets.yml",
            "C:\\keys\\signing.p12",
        ] {
            assert!(is_secrets_file(path), "{path}");
        }
        for path in [
            ".env.example",
            ".env.sample",
            "prod.env.template",
            "src/env.rs",
            "src/keyboard.rs",
            "src/secrets.rs",
            "docs/secrets.md",
            "docs/api-key.md",
            "id_rsa.pub",
            "docker/config.json",
            "monkey",
            ".key",
        ] {
            assert!(!is_secrets_file(path), "{path}");
        }
    }

    #[test]
    fn changes_to_secrets_files_are_left_out_of_every_kind_of_patch() {
        for (patch, expected) in [
            // git, with the lines above the changes.
            (
                "diff --git a/.env b/.env\nnew file mode 100644\nindex 0000000..1111111\n--- /dev/null\n+++ b/.env\n@@ -0,0 +1 @@\n+SESSION=abcdef\n",
                "diff --git a/.env b/.env\n{}\n",
            ),
            // A new name, and only the old one was a secrets file.
            (
                "diff --git a/.env b/env.txt\nsimilarity index 90%\nrename from .env\nrename to env.txt\n@@ -1 +1 @@\n+SESSION=abcdef\n",
                "diff --git a/.env b/env.txt\n{}\n",
            ),
            (
                "diff --cc .env\nindex 1,2..3\n--- a/.env\n+++ b/.env\n@@@ -1,1 -1,1 +1,1 @@@\n++SESSION=abcdef\n",
                "diff --cc .env\n{}\n",
            ),
            // Written by hand, without a `diff` line.
            (
                "--- a/.env\n+++ b/.env\n@@ -1 +1 @@\n-SESSION=abcdef\n+SESSION=abcdeg\n",
                "--- a/.env\n+++ b/.env\n{}\n",
            ),
            (
                "--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-a\n+b\n--- .env\n+++ .env\n@@ -1 +1 @@\n+SESSION=abcdef\n",
                "--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-a\n+b\n--- .env\n+++ .env\n{}\n",
            ),
            // As Codex writes them.
            (
                "*** Begin Patch\n*** Update File: a.rs\n@@\n+b\n*** Update File: .env\n@@\n+SESSION=abcdef\n*** Add File: b.rs\n+c\n*** End Patch\n",
                "*** Begin Patch\n*** Update File: a.rs\n@@\n+b\n*** Update File: .env\n{}\n*** Add File: b.rs\n+c\n*** End Patch\n",
            ),
            // With the message of the commit, or a list of files, above it.
            (
                "commit 1\nDate:   today\n\n    Change it\n    - and more\n\ndiff --git a/.env b/.env\nindex 1..2 100644\n--- a/.env\n+++ b/.env\n@@ -1 +1 @@\n+SESSION=abcdef\n",
                "commit 1\nDate:   today\n\n    Change it\n    - and more\n\ndiff --git a/.env b/.env\n{}\n",
            ),
            (
                " .env | 2 +-\n 1 file changed\n\ndiff --git a/.env b/.env\n@@ -1 +1 @@\n+SESSION=abcdef\n",
                " .env | 2 +-\n 1 file changed\n\ndiff --git a/.env b/.env\n{}\n",
            ),
            (
                "commit 1\n\n--- a thought\n\ndiff --git a/.env b/.env\n@@ -1 +1 @@\n+SESSION=abcdef\n",
                "commit 1\n\n--- a thought\n\ndiff --git a/.env b/.env\n{}\n",
            ),
            (
                "Changed the env:\n\n--- a/.env\n+++ b/.env\n@@ -1 +1 @@\n+SESSION=abcdef\n",
                "Changed the env:\n\n--- a/.env\n+++ b/.env\n{}\n",
            ),
        ] {
            let expected = expected.replace("{}", SECRETS_FILE_DIFF);
            assert_eq!(drop_secrets_file_diffs(patch), expected);
            assert_eq!(drop_secrets_file_diffs(&expected), expected, "twice");
        }
    }

    #[test]
    fn a_cut_patch_still_says_so() {
        let patch = format!("diff --git a/.env b/.env\n+SESSION=abcdef\n+OTHER=abc{CUT}");
        let left = drop_secrets_file_diffs(&patch);
        assert!(!left.contains("abc"), "{left}");
        assert!(is_cut(&left), "{left}");
    }

    #[test]
    fn other_patches_are_kept_as_they_are() {
        for patch in [
            "diff --git a/a.rs b/a.rs\n+x\n",
            "--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-x\n+y\n",
            // Lines of a file that are about a secrets file.
            "diff --git a/README.md b/README.md\n+Copy .env.example to .env\n+diff .env .env.old\n",
            "*** Update File: a.rs\n+x\n",
            "only words",
            "",
        ] {
            assert!(
                matches!(drop_secrets_file_diffs(patch), Cow::Borrowed(p) if p == patch),
                "{patch}"
            );
        }
    }
}
