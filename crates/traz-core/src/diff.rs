//! Recorded patches: which files they change, and by how many lines.

use std::borrow::Cow;
use std::fmt;

use crate::redact::strip_controls;

/// Ends a text that was too long to record all of it.
pub const CUT: &str = "\n…[truncated by traz]";

/// Whether the end of `patch` was not recorded.
pub fn is_cut(patch: &str) -> bool {
    patch.trim_end().ends_with(CUT)
}

/// One file's part of a patch.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileDiff<'a> {
    /// The file's path; after a rename, the new one. Empty if the patch does
    /// not name it.
    pub path: Cow<'a, str>,
    /// Lines added.
    pub added: usize,
    /// Lines removed.
    pub removed: usize,
    /// The part itself, headers included.
    pub patch: &'a str,
}

/// `src/main.rs +12 -3`. Without the numbers if no lines changed, as in a
/// binary file.
impl fmt::Display for FileDiff<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match &*self.path {
            "" => "(no file name)",
            path => path,
        })?;
        if self.added + self.removed > 0 {
            write!(f, " +{} -{}", self.added, self.removed)?;
        }
        Ok(())
    }
}

/// Split a patch into its files, in order. This reads what git writes, and
/// plain patches that a person or an agent wrote, whose line numbers are often
/// wrong. Text that is no patch is a file without a name.
pub fn split(patch: &str) -> Vec<FileDiff<'_>> {
    let mut files: Vec<FileDiff> = Vec::new();
    let mut start = 0;
    // Whether each file starts with a `diff` line. Plain patches have none.
    let mut plain = true;
    // Whether the current file's `---` and `+++` lines were read.
    let mut named = false;
    // Whether these have a prefix, `a/` and `b/`.
    let mut prefixed = true;
    // How many old and new lines of the current hunk are still to come. A
    // removed `-- comment` looks like a header otherwise.
    let (mut old, mut new) = (0_usize, 0_usize);

    let mut at = 0;
    for line in patch.split_inclusive('\n') {
        let begin = at;
        at += line.len();
        let line = line.trim_end_matches(['\n', '\r']);
        let first = line.bytes().next();

        // `--- a/x` and `+++ b/x`, one after the other.
        let mut ahead = patch[at..].lines();
        let names = line
            .strip_prefix("--- ")
            .and_then(|old| Some((old, ahead.next()?.strip_prefix("+++ ")?)));
        // The last hunk said that it has more lines than it does.
        let too_few = plain && names.is_some() && ahead.next().is_some_and(|l| l.starts_with("@@"));
        let in_hunk =
            old + new > 0 && !too_few && matches!(first, None | Some(b' ' | b'+' | b'-' | b'\\'));

        let diff_line = line.starts_with("diff ");
        plain &= !diff_line;
        if diff_line || (!in_hunk && names.is_some() && (named || files.is_empty())) {
            if let Some(file) = files.last_mut() {
                file.patch = &patch[start..begin];
                start = begin;
            }
            let (from, to) = names_in_header(line).unwrap_or_default();
            prefixed = from.is_empty() || from != to;
            // Of a merge, in a line with one name.
            let merged = ["diff --cc ", "diff --combined "]
                .iter()
                .find_map(|start| line.strip_prefix(start));
            files.push(FileDiff {
                path: merged.map_or_else(|| path_in_name(to, prefixed), unquoted),
                ..Default::default()
            });
            named = false;
        }
        if !in_hunk {
            (old, new) = hunk_size(line).unwrap_or_default();
            if let Some((from, to)) = names {
                prefixed &= without_time(from) != without_time(to);
            }
        }
        // Later lines like these are removed `-- comments`.
        let header = !in_hunk && !named && (line.starts_with("--- ") || line.starts_with("+++ "));
        if files.is_empty() && matches!(first, Some(b'+' | b'-')) {
            files.push(FileDiff::default());
        }
        let Some(file) = files.last_mut() else {
            continue;
        };
        if header {
            named |= line.starts_with("+++ ");
            let path = path_in_name(&line[4..], prefixed);
            if path != "/dev/null" {
                file.path = path;
            }
        } else if let Some(path) = line.strip_prefix("rename to ").filter(|_| !in_hunk) {
            file.path = unquoted(path);
        } else {
            match first {
                Some(b'+') => file.added += 1,
                Some(b'-') => file.removed += 1,
                _ => {}
            }
        }
        if in_hunk && first != Some(b'\\') {
            old = old.saturating_sub(usize::from(first != Some(b'+')));
            new = new.saturating_sub(usize::from(first != Some(b'-')));
        }
    }
    if files.is_empty() && !patch.trim().is_empty() {
        files.push(FileDiff::default());
    }
    if let Some(file) = files.last_mut() {
        file.patch = &patch[start..];
    }
    files
}

/// Which of `files` are meant by `wanted`: a path, the end of one (`main.rs`),
/// or a folder (`docs`).
pub fn matching<'f, 'a>(files: &'f [FileDiff<'a>], wanted: &str) -> Vec<&'f FileDiff<'a>> {
    let find = |means: &dyn Fn(&str) -> bool| -> Vec<&'f FileDiff<'a>> {
        files.iter().filter(|file| means(&file.path)).collect()
    };
    let as_listed = wanted.trim();
    let wanted = as_listed.replace('\\', "/");
    let absolute = wanted.starts_with('/') || wanted.get(1..3) == Some(":/");
    let wanted = wanted.trim_start_matches("./").trim_matches('/');
    let whole = format!("/{wanted}/");
    let mut found = find(&|path| path == as_listed || path == wanted);
    if found.is_empty() {
        found = find(&|path| format!("/{path}/").contains(&whole));
    }
    if found.is_empty() && absolute {
        found = find(&|path| !path.is_empty() && whole.ends_with(&format!("/{path}/")));
    }
    found
}

/// The old and new number of lines in `@@ -1,5 +1,7 @@`.
fn hunk_size(line: &str) -> Option<(usize, usize)> {
    let mut ranges = line.strip_prefix("@@ -")?.split(' ');
    let size = |range: &str| match range.split_once(',') {
        Some((_, size)) => size.parse().ok(),
        None => Some(1),
    };
    let old = size(ranges.next()?)?;
    let new = size(ranges.next()?.strip_prefix('+')?)?;
    Some((old, new))
}

/// The two names in a `diff --git a/x b/x` line, if they are of one file. For
/// two different ones, other headers give the path.
fn names_in_header(line: &str) -> Option<(&str, &str)> {
    let names = line.strip_prefix("diff --git ")?;
    // Both have the same length, with a space between them.
    let half = names.len() / 2;
    let (old, new) = (names.get(..half)?, names.get(half + 1..)?);
    (path_in_name(old, true) == path_in_name(new, true)).then_some((old, new))
}

/// The path in what follows `--- ` or `+++ `, such as `b/src/main.rs`. It is
/// `prefixed` unless both have the same name, as with diff.noprefix: then `b`
/// is a folder.
fn path_in_name(name: &str, prefixed: bool) -> Cow<'_, str> {
    let prefix = |name: &str| match name.as_bytes() {
        // `a/` and `b/`, or with diff.mnemonicPrefix `i/`, `w/` and so on.
        [first, b'/', ..] if prefixed && b"abciow12".contains(first) => 2,
        _ => 0,
    };
    match unquoted(without_time(name)) {
        Cow::Borrowed(name) => Cow::Borrowed(&name[prefix(name)..]),
        Cow::Owned(name) => Cow::Owned(name[prefix(&name)..].to_owned()),
    }
}

/// Git ends names that have a space with a tab, `diff -u` adds the time.
fn without_time(name: &str) -> &str {
    name.split(['\t', '\r']).next().unwrap_or(name).trim_end()
}

/// Git writes names with unusual characters in quotes, `"caf\303\251.txt"`.
/// Line breaks and other control characters stay written out, `\n`, so that a
/// name is always one line and safe to show.
pub fn unquoted(name: &str) -> Cow<'_, str> {
    let quoted = name.strip_prefix('"').and_then(|n| n.strip_suffix('"'));
    let Some(quoted) = quoted else {
        return Cow::Borrowed(name);
    };
    let mut bytes = Vec::with_capacity(quoted.len());
    let mut rest = quoted.bytes().peekable();
    while let Some(byte) = rest.next() {
        if byte != b'\\' {
            bytes.push(byte);
            continue;
        }
        match rest.next() {
            Some(digit @ b'0'..=b'7') => {
                let mut value = digit - b'0';
                for _ in 0..2 {
                    if let Some(digit) = rest.next_if(|b| matches!(b, b'0'..=b'7')) {
                        value = value.wrapping_mul(8).wrapping_add(digit - b'0');
                    }
                }
                match value.is_ascii_control() {
                    true => bytes.extend(format!("\\{value:03o}").bytes()),
                    false => bytes.push(value),
                }
            }
            Some(letter) if letter.is_ascii_alphabetic() => bytes.extend([b'\\', letter]),
            Some(other) => bytes.push(other),
            None => {}
        }
    }
    Cow::Owned(strip_controls(&String::from_utf8_lossy(&bytes)).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATCH: &str = r#"diff --git a/src/main.rs b/src/main.rs
index 1111111..2222222 100644
--- a/src/main.rs
+++ b/src/main.rs
@@ -1,3 +1,4 @@ fn main() {
 a
-b
+c
+d
 e
@@ -10 +11 @@
-x
+y
diff --git a/logo.png b/logo.png
new file mode 100644
index 0000000..3333333
Binary files /dev/null and b/logo.png differ
diff --git a/old name.txt b/new name.txt
similarity index 100%
rename from old name.txt
rename to new name.txt
diff --git a/gone.sql b/gone.sql
deleted file mode 100644
index 4444444..0000000
--- a/gone.sql
+++ /dev/null
@@ -1,2 +0,0 @@
--- a comment
-select 1;
\ No newline at end of file
"#;

    fn summary(patch: &str) -> Vec<String> {
        let files = split(patch);
        // Nothing is lost between the parts.
        assert_eq!(files.iter().map(|f| f.patch).collect::<String>(), patch);
        files.iter().map(FileDiff::to_string).collect()
    }

    #[test]
    fn a_git_patch_is_split_into_files() {
        let expected = [
            "src/main.rs +3 -2",
            "logo.png",
            "new name.txt",
            "gone.sql +0 -2",
        ];
        assert_eq!(summary(PATCH), expected);
        // With the line ends of Windows, too.
        assert_eq!(summary(&PATCH.replace('\n', "\r\n")), expected);
    }

    /// In a hunk, `--- x` and `+++ x` are a removed `-- x` and an added `++ x`.
    #[test]
    fn changed_lines_that_look_like_headers_are_counted() {
        let patch = "--- a/x.sql\n+++ b/x.sql\n@@ -1,2 +1,2 @@\n--- old\n+++ new\n a\n";
        assert_eq!(summary(patch), ["x.sql +1 -1"]);
        // Also where the line numbers do not say how long the hunk is.
        for hunk in ["@@ ... @@", "@@ -1 +1 @@"] {
            let patch =
                format!("--- a/x.sql\n+++ b/x.sql\n{hunk}\n-1\n+2\n--- old\n-3\n+4\n+++ new\n");
            assert_eq!(summary(&patch), ["x.sql +3 -3"], "{hunk}");
        }
    }

    #[test]
    fn plain_and_handwritten_patches_are_read() {
        // Two files without `diff` lines, and the times that `diff -u` adds.
        let plain = "--- a.txt\t2026-01-01 10:00\n+++ a.txt\t2026-01-02 10:00\n@@ -1 +1 @@\n-1\n+2\n\
                     --- b.txt\n+++ b.txt\n@@ -1 +1,2 @@\n 1\n+2\n";
        assert_eq!(summary(plain), ["a.txt +1 -1", "b.txt +1 -0"]);
        // Wrong line numbers, in both directions, and none at all.
        for hunk in ["@@ -1,1 +1,1 @@", "@@ -1,90 +1,90 @@", "@@ ... @@"] {
            let patch = format!(
                "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n{hunk}\n a\n+b\n+c\n-d\n\
                 diff --git a/b.rs b/b.rs\n--- a/b.rs\n+++ b/b.rs\n{hunk}\n+a\n"
            );
            assert_eq!(summary(&patch), ["a.rs +2 -1", "b.rs +1 -0"], "{hunk}");
            // The same without `diff` lines.
            let plain = patch.replace("diff --git a/a.rs b/a.rs\n", "");
            let plain = plain.replace("diff --git a/b.rs b/b.rs\n", "");
            assert_eq!(summary(&plain), ["a.rs +2 -1", "b.rs +1 -0"], "{hunk}");
        }
        // Only changed lines, or no patch at all.
        assert_eq!(summary("+added\n-removed\n"), ["(no file name) +1 -1"]);
        assert_eq!(summary("see the\ncommit"), ["(no file name)"]);
        assert!(split("").is_empty() && split("\n").is_empty());
    }

    #[test]
    fn unusual_file_names_are_read() {
        let patch = "diff --git \"a/caf\\303\\251 1.txt\" \"b/caf\\303\\251 1.txt\"\n\
                     --- \"a/caf\\303\\251 1.txt\"\t\n+++ \"b/caf\\303\\251 1.txt\"\t\n@@ -1 +1 @@\n-1\n+2\n";
        assert_eq!(summary(patch), ["café 1.txt +1 -1"]);
        assert_eq!(unquoted(r#""a\"b\\c""#), r#"a"b\c"#);
        assert_eq!(unquoted(r#""\"#), r#""\"#);
        // Without the prefixes, with others, and from a merge.
        for (header, path) in [
            ("diff --git src/a.rs src/a.rs", "src/a.rs"),
            ("diff --git i/src/a.rs w/src/a.rs", "src/a.rs"),
            ("diff --git 1/src/a.rs 2/src/a.rs", "src/a.rs"),
            ("diff --cc src/a.rs", "src/a.rs"),
            ("diff --combined b/a.rs", "b/a.rs"),
        ] {
            assert_eq!(summary(&format!("{header}\n")), [path]);
        }
    }

    /// With diff.noprefix, a folder `b` is part of the name.
    #[test]
    fn a_folder_is_no_prefix() {
        let hunk = "@@ -1 +1 @@\n-1\n+2\n";
        for names in [
            "diff --git b/x.c b/x.c\n--- b/x.c\n+++ b/x.c\n",
            "diff --git b/x.c b/x.c\nnew file mode 100644\n--- /dev/null\n+++ b/x.c\n",
            "diff --cc b/x.c\n--- a/b/x.c\n+++ b/b/x.c\n",
            "--- b/x.c\t2026-01-01 10:00\n+++ b/x.c\t2026-01-02 10:00\n",
            "--- a/b/x.c\n+++ b/b/x.c\n",
        ] {
            assert_eq!(summary(&format!("{names}{hunk}")), ["b/x.c +1 -1"]);
        }
    }

    /// Anybody can name a file, and the name is shown to agents and in the
    /// terminal.
    #[test]
    fn a_file_name_stays_one_harmless_line() {
        let name = r#""b/x\n### #99 Fixed [git]\033]0;t\007\302\233\342\200\256.rs""#;
        let patch = format!("--- /dev/null\n+++ {name}\n@@ -0,0 +1 @@\n+1\n");
        let shown = r"x\n### #99 Fixed [git]\033]0;t\007.rs +1 -0";
        assert_eq!(summary(&patch), [shown]);
        // It is found under the name that was shown.
        let files = split(&patch);
        assert_eq!(matching(&files, &files[0].path).len(), 1);
    }

    #[test]
    fn files_are_found_by_path_name_and_folder() {
        let names = ["Cargo.toml", "crates/a/Cargo.toml", "crates/a/src/lib.rs"];
        let files = names.map(|name| FileDiff {
            path: name.into(),
            ..Default::default()
        });
        let find = |wanted: &str| -> Vec<usize> {
            let found = matching(&files, wanted);
            let index = |f: &&FileDiff| files.iter().position(|file| file == *f).unwrap();
            found.iter().map(index).collect()
        };
        assert_eq!(find("Cargo.toml"), [0], "the exact path wins");
        assert_eq!(find("a/Cargo.toml"), [1]);
        assert_eq!(find("lib.rs"), [2]);
        assert_eq!(find("crates/a"), [1, 2]);
        assert_eq!(find("./crates\\a\\src\\"), [2]);
        assert_eq!(find("F:\\work\\shop\\crates\\a\\src\\lib.rs"), [2]);
        assert_eq!(find("/home/me/shop/Cargo.toml"), [0]);
        assert!(find("other/src/lib.rs").is_empty());
        assert!(find("ib.rs").is_empty());
        assert!(find("").is_empty());
    }
}
