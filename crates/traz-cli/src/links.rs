//! Links in what the commands print: a commit opens its page, and a file opens.
//!
//! The memory holds text from other people and programs, so a link never leads to an
//! address from there. traz builds each one itself, from the remote of the repository or
//! from a file that is in the project.

use crate::screen;
use std::cell::OnceCell;
use std::fs::Metadata;
use std::path::{Component, Path, PathBuf};
use traz_core::{Event, TrazConfig};
use traz_integrations::git;

/// Longest address, in bytes. Some terminals ignore longer ones.
const LONGEST: usize = 2_000;

/// What the links of a memory lead to.
#[derive(Default)]
pub struct Links {
    /// The project of the memory, if links work here.
    project: Option<PathBuf>,
    /// The root of its repository. Files of commits are counted from there.
    repository: Option<PathBuf>,
    files: bool,
    remote: OnceCell<Option<String>>,
}

impl Links {
    /// For the memory that traz uses in this folder. The shared memory has no links: its
    /// events can be from anywhere.
    pub fn here() -> Self {
        let terminal = screen::out();
        if !terminal.links.value {
            return Self::default();
        }
        let dir = std::env::current_dir().unwrap_or_default();
        let project = TrazConfig::of_folder(&dir).project_of(&dir);
        Self {
            repository: project.as_deref().and_then(git::repo_root_in),
            project,
            files: terminal.file_links.value,
            remote: OnceCell::new(),
        }
    }

    /// The ID of a commit, as a link if `event` is one and its host is known.
    pub fn commit(&self, event: &Event) -> Option<String> {
        let short = metadata(event, "commit_hash")?;
        let full = metadata(event, "commit").unwrap_or(short);
        Some(match self.page_of(full) {
            Some(page) => linked(short, &page),
            None => short.to_owned(),
        })
    }

    /// The title of `event`, in two parts: that of a commit starts with its ID, which comes
    /// first here, with its link.
    pub fn title<'e>(&self, event: &'e Event) -> (String, &'e str) {
        let rest = metadata(event, "commit_hash").and_then(|id| event.title.strip_prefix(id));
        match (rest, self.commit(event)) {
            (Some(rest), Some(commit)) => (commit, rest),
            _ => (String::new(), event.title.as_str()),
        }
    }

    /// The name of a file of `event`, as a link if it is in the project.
    pub fn file(&self, event: &Event, name: &str) -> String {
        if !self.files {
            return name.to_owned();
        }
        let path = traz_core::diff::unquoted(name);
        // An agent can name files as it sees them from the folder of the project, also if
        // that is only a part of the repository.
        let folders = match event.tool == "git" {
            true => [&self.repository, &self.repository],
            false => [&self.project, &self.repository],
        };
        let mut folders = folders.into_iter().flatten();
        match folders.find_map(|folder| address_of_file(folder, &path)) {
            Some(address) => linked(name, &address),
            None => name.to_owned(),
        }
    }

    fn page_of(&self, commit: &str) -> Option<String> {
        let repository = self.repository.as_deref()?;
        let remote = self.remote.get_or_init(|| git::origin_of(repository));
        page_of_commit(remote.as_deref()?, commit)
    }
}

fn metadata<'e>(event: &'e Event, name: &str) -> Option<&'e str> {
    let value = event.metadata.as_ref()?.get(name)?.as_str()?;
    (!value.is_empty()).then_some(value)
}

/// `text`, which opens `address` with a click, and the end of the link right after it.
fn linked(text: &str, address: &str) -> String {
    let known = address.starts_with("https://") || address.starts_with("file:///");
    // Whatever went wrong before: nothing in the address can end the code early.
    let clean = address.bytes().all(|b| b.is_ascii_graphic());
    if !known || !clean || address.len() > LONGEST {
        return text.to_owned();
    }
    format!("\x1b]8;;{address}\x1b\\{text}\x1b]8;;\x1b\\")
}

/// The web page of `commit` in the repository at `remote`, for the hosts whose addresses
/// traz knows. Nothing but the names of the owner and the repository gets into it, so a
/// password in the remote does not either.
fn page_of_commit(remote: &str, commit: &str) -> Option<String> {
    if !(7..=64).contains(&commit.len()) || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let (host, path) = host_and_path(remote.trim())?;
    let (host, pages) = match host.to_ascii_lowercase().as_str() {
        "github.com" | "www.github.com" | "ssh.github.com" => ("github.com", "commit"),
        "gitlab.com" | "altssh.gitlab.com" => ("gitlab.com", "-/commit"),
        "bitbucket.org" | "altssh.bitbucket.org" => ("bitbucket.org", "commits"),
        "codeberg.org" => ("codeberg.org", "commit"),
        "git.sr.ht" => ("git.sr.ht", "commit"),
        _ => return None,
    };
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let is_name = |name: &str| {
        let known = |c: char| c.is_ascii_alphanumeric() || "-_.~".contains(c);
        !name.is_empty() && name != "." && name != ".." && name.chars().all(known)
    };
    let names = path.split('/').count();
    // GitLab has groups in groups.
    let enough = names == 2 || (names > 2 && host == "gitlab.com");
    (enough && path.split('/').all(is_name))
        .then(|| format!("https://{host}/{path}/{pages}/{commit}"))
}

/// The host and the path in the address of a git remote, without the user and the port.
fn host_and_path(remote: &str) -> Option<(&str, &str)> {
    let (server, path) = match remote.split_once("://") {
        Some((scheme, rest)) => {
            let known = ["https", "http", "ssh", "git", "git+ssh", "ssh+git"];
            if !known.iter().any(|known| scheme.eq_ignore_ascii_case(known)) {
                return None;
            }
            rest.split_once('/')?
        }
        // git@github.com:owner/repository.git
        None => remote.split_once(':')?,
    };
    let host = server.rsplit_once('@').map_or(server, |(_, host)| host);
    let host = host.split_once(':').map_or(host, |(host, _)| host);
    Some((host, path))
}

/// The `file://` address of the file `name` in `folder`, if there is such a file that is
/// safe to open with a click.
///
/// The name can be from anybody, so it is looked at as text first: only to ask Windows
/// whether `\\server\file` exists makes it log in to that server.
fn address_of_file(folder: &Path, name: &str) -> Option<String> {
    let is_slash = |c: char| c == '/' || c == '\\';
    let is_network = name.starts_with(is_slash) && name[1..].starts_with(is_slash);
    if name.is_empty() || is_network || name.contains(char::is_control) || !is_local(folder) {
        return None;
    }
    let name = Path::new(name);
    let inside = match name.has_root() {
        true => name.strip_prefix(folder).ok()?,
        false => name,
    };
    let mut path = folder.to_path_buf();
    let mut found = None;
    for part in inside.components() {
        match part {
            Component::Normal(part) => {
                // `file.txt:hidden` is another stream of a file on Windows.
                if cfg!(windows) && part.to_string_lossy().contains(':') {
                    return None;
                }
                path.push(part);
                let metadata = std::fs::symlink_metadata(&path).ok()?;
                // It can lead out of the project.
                if metadata.file_type().is_symlink() {
                    return None;
                }
                found = Some(metadata);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    let metadata = found?;
    if !metadata.is_file() || starts_something(&path, &metadata) {
        return None;
    }
    let path = path.to_str()?;
    if cfg!(windows) {
        let path = path
            .strip_prefix(r"\\?\")
            .unwrap_or(path)
            .replace('\\', "/");
        let (drive, path) = path.split_at_checked(2)?;
        return Some(format!("file:///{drive}{}", encoded(path)));
    }
    Some(format!("file://{}", encoded(path)))
}

/// Whether `folder` is on a drive of this computer, as far as its name says.
fn is_local(folder: &Path) -> bool {
    use std::path::Prefix::{Disk, VerbatimDisk};
    folder.is_absolute()
        && match folder.components().next() {
            Some(Component::Prefix(prefix)) => {
                matches!(prefix.kind(), Disk(_) | VerbatimDisk(_))
            }
            _ => true,
        }
}

/// Files that a click would not show but start: a commit of somebody else can bring one.
fn starts_something(path: &Path, metadata: &Metadata) -> bool {
    const ALWAYS: &[&str] = &[
        "app",
        "appimage",
        "command",
        "desktop",
        "dmg",
        "fileloc",
        "inetloc",
        "jar",
        "mobileconfig",
        "mpkg",
        "pkg",
        "prefpane",
        "run",
        "scpt",
        "terminal",
        "tool",
        "webloc",
        "workflow",
    ];
    /// Windows gives most scripts to what runs them, and installs or mounts the others. Some
    /// only name another place, which can be a server.
    const ON_WINDOWS: &[&str] = &[
        "ahk",
        "appinstaller",
        "application",
        "appref-ms",
        "appx",
        "appxbundle",
        "au3",
        "bat",
        "chm",
        "cmd",
        "com",
        "cpl",
        "diagcab",
        "exe",
        "gadget",
        "hta",
        "img",
        "inf",
        "iso",
        "js",
        "jse",
        "library-ms",
        "lnk",
        "lua",
        "msc",
        "msi",
        "msix",
        "msixbundle",
        "msp",
        "msu",
        "pif",
        "pl",
        "ps1",
        "py",
        "pyc",
        "pyw",
        "pyz",
        "rb",
        "reg",
        "scf",
        "scr",
        "sct",
        "search-ms",
        "searchconnector-ms",
        "settingcontent-ms",
        "sh",
        "theme",
        "themepack",
        "url",
        "vb",
        "vbe",
        "vbs",
        "vhd",
        "vhdx",
        "website",
        "ws",
        "wsc",
        "wsf",
        "wsh",
        "xbap",
        "xll",
    ];
    #[cfg(unix)]
    let is_program = std::os::unix::fs::PermissionsExt::mode(&metadata.permissions()) & 0o111 != 0;
    #[cfg(not(unix))]
    let is_program = {
        let _ = metadata;
        false
    };
    // Windows ignores dots and spaces at the end of a name.
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let name = name.trim_end_matches(['.', ' ']).to_ascii_lowercase();
    let kind = name.rsplit_once('.').map_or("", |(_, kind)| kind);
    is_program || ALWAYS.contains(&kind) || (cfg!(windows) && ON_WINDOWS.contains(&kind))
}

/// `path` with everything replaced that means something else in an address.
fn encoded(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for byte in path.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(byte));
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMMIT: &str = "4215c5da3e7047acc994698a8d599f4ad0df95a8";

    /// A project with some files, for which links work.
    fn project(files: &[&str]) -> (tempfile::TempDir, Links) {
        let dir = tempfile::tempdir().unwrap();
        for file in files {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "text").unwrap();
        }
        let links = Links {
            project: Some(dir.path().to_path_buf()),
            repository: Some(dir.path().to_path_buf()),
            files: true,
            remote: OnceCell::from(Some("git@github.com:me/tool.git".to_owned())),
        };
        (dir, links)
    }

    fn commit() -> Event {
        let title = "4215c5d — feat: Tab completion".to_owned();
        Event::new("git".into(), "commit".into(), title, None, None, None).with_metadata(
            serde_json::json!({ "commit": COMMIT, "commit_hash": "4215c5d", "branch": "main" }),
        )
    }

    #[test]
    fn each_host_has_its_own_address() {
        for (remote, page) in [
            (
                "https://github.com/me/tool.git",
                "https://github.com/me/tool/commit/",
            ),
            (
                "git@github.com:me/tool.git",
                "https://github.com/me/tool/commit/",
            ),
            (
                "ssh://git@ssh.github.com:443/me/tool.git",
                "https://github.com/me/tool/commit/",
            ),
            (
                "https://GitHub.com/me/tool.js/",
                "https://github.com/me/tool.js/commit/",
            ),
            (
                "git@gitlab.com:group/part/tool.git",
                "https://gitlab.com/group/part/tool/-/commit/",
            ),
            (
                "https://me@bitbucket.org/me/tool.git",
                "https://bitbucket.org/me/tool/commits/",
            ),
            (
                "https://codeberg.org/me/tool",
                "https://codeberg.org/me/tool/commit/",
            ),
            (
                "git@git.sr.ht:~me/tool",
                "https://git.sr.ht/~me/tool/commit/",
            ),
        ] {
            let expected = format!("{page}{COMMIT}");
            assert_eq!(page_of_commit(remote, COMMIT), Some(expected), "{remote}");
        }
    }

    #[test]
    fn a_password_in_the_remote_stays_out_of_the_address() {
        for remote in [
            "https://me:ghp_secret@github.com/me/tool.git",
            "https://ghp_secret@github.com/me/tool.git",
            "http://me:se@cret@github.com:8443/me/tool.git",
        ] {
            let page = page_of_commit(remote, COMMIT).unwrap();
            assert_eq!(page, format!("https://github.com/me/tool/commit/{COMMIT}"));
        }
        // A slash in it cuts it in two, and what is left is no host.
        let remote = "https://me:gh/secret@github.com/me/tool.git";
        assert_eq!(page_of_commit(remote, COMMIT), None);
    }

    #[test]
    fn a_strange_remote_gives_no_link() {
        for remote in [
            "",
            "origin",
            "/home/me/tool.git",
            "../tool",
            r"C:\code\tool",
            "file:///home/me/tool.git",
            "javascript://github.com/me/tool",
            "https://git.example.com/me/tool.git",
            "https://github.com.example.com/me/tool.git",
            "https://github.com@example.com/me/tool.git",
            "git@work:me/tool.git",
            "https://github.com/me",
            "https://github.com/me/tool/tree/main",
            "https://github.com/me/../tool",
            "https://github.com/me/to ol",
            "https://github.com/me/tool?x=1",
            "https://github.com/me/tool\u{1b}\\evil",
            "https://github.com/me/täst",
        ] {
            assert_eq!(page_of_commit(remote, COMMIT), None, "{remote}");
        }
        let remote = "git@github.com:me/tool.git";
        for commit in ["", "HEAD", "abc", "4215c5d/../x", "4215c5d\u{1b}"] {
            assert_eq!(page_of_commit(remote, commit), None, "{commit}");
        }
        assert!(page_of_commit(remote, "4215c5d").is_some());
    }

    #[test]
    fn the_link_ends_before_the_text_after_it() {
        let (_dir, links) = project(&[]);
        let event = commit();
        let (id, rest) = links.title(&event);
        let page = format!("https://github.com/me/tool/commit/{COMMIT}");
        assert_eq!(id, format!("\x1b]8;;{page}\x1b\\4215c5d\x1b]8;;\x1b\\"));
        assert_eq!(rest, " — feat: Tab completion");
        assert_eq!(links.commit(&event), Some(id));

        // Without links, everything is as it was.
        let none = Links::default();
        let (id, rest) = none.title(&event);
        assert_eq!(format!("{id}{rest}"), event.title);
        assert_eq!(none.commit(&event).as_deref(), Some("4215c5d"));
        assert_eq!(none.file(&event, "src/main.rs"), "src/main.rs");
    }

    #[test]
    fn a_title_cannot_name_an_address() {
        let (_dir, links) = project(&[]);
        let title = "See https://example.com/evil".to_owned();
        let mut event = Event::new("cli".into(), "note".into(), title, None, None, None);
        assert_eq!(
            links.title(&event),
            (String::new(), "See https://example.com/evil")
        );
        assert_eq!(links.commit(&event), None);
        event.metadata = Some(serde_json::json!({
            "commit_hash": "See", "commit": "https://example.com/evil",
        }));
        assert_eq!(links.title(&event).0, "See");
        for address in [
            "http://example.com",
            "javascript:alert(1)",
            "file://server/share",
            "https://example.com/\u{1b}\\x",
            "https://example.com/a b",
            "https://example.com/ä",
            &format!("https://example.com/{}", "a".repeat(LONGEST)),
        ] {
            assert_eq!(linked("text", address), "text", "{address}");
        }
    }

    #[test]
    fn a_name_is_encoded() {
        let (dir, links) = project(&["docs/a #1.md", "docs/50%.md", "docs/grün.md"]);
        for (name, end) in [
            ("docs/a #1.md", "/docs/a%20%231.md"),
            ("./docs/50%.md", "/docs/50%25.md"),
            // git writes such a name like this.
            (r#""docs/gr\303\274n.md""#, "/docs/gr%C3%BCn.md"),
        ] {
            let shown = links.file(&commit(), name);
            let address = shown.strip_prefix("\x1b]8;;").expect(name);
            let (address, rest) = address.split_once("\x1b\\").unwrap();
            assert!(address.starts_with("file:///"), "{address}");
            assert!(address.ends_with(end), "{address}");
            assert_eq!(rest, format!("{name}\x1b]8;;\x1b\\"));
        }
        // An agent can give the whole path.
        let whole = dir.path().join("docs").join("50%.md");
        let whole = whole.to_str().unwrap();
        assert!(links.file(&commit(), whole).contains("/docs/50%25.md"));
    }

    #[test]
    fn only_files_of_the_project_are_links() {
        let (dir, links) = project(&["in/a.md", "out.md"]);
        let folder = dir.path().join("in");
        let links = Links {
            project: Some(folder.clone()),
            repository: Some(folder.clone()),
            ..links
        };
        let is_link = |name: &str| links.file(&commit(), name) != name;
        assert!(is_link("a.md"));
        let out = dir.path().join("out.md");
        for name in [
            "",
            ".",
            "gone.md",
            "a.md/b",
            "../out.md",
            "x/../a.md",
            out.to_str().unwrap(),
            "//server/share/a.md",
            r"\\server\share\a.md",
            r"\\?\UNC\server\share\a.md",
            r"/\server\share",
            "a.md\u{1b}\\",
            "a.md\n",
            "/etc/hostname",
            r"C:\Windows\win.ini",
        ] {
            assert!(!is_link(name), "{name:?}");
        }
        assert_eq!(address_of_file(Path::new("relative"), "a.md"), None);
        let share = Path::new(r"\\server\share");
        assert_eq!(address_of_file(share, "a.md"), None);
    }

    #[test]
    fn a_click_starts_no_program() {
        let names = ["a.desktop", "Setup.command", "x.jar", "notes.md"];
        let (dir, links) = project(&names);
        let is_link = |name: &str| links.file(&commit(), name) != name;
        assert_eq!(names.map(is_link), [false, false, false, true]);

        std::fs::write(dir.path().join("Run.BAT"), "text").unwrap();
        std::fs::write(dir.path().join("setup.py"), "text").unwrap();
        std::fs::write(dir.path().join("docs.library-ms"), "text").unwrap();
        for name in ["Run.BAT", "setup.py", "docs.library-ms"] {
            assert_eq!(is_link(name), !cfg!(windows), "{name}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn programs_and_symbolic_links_are_no_links() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let (dir, links) = project(&["tool", "real/a.md"]);
        let is_link = |name: &str| links.file(&commit(), name) != name;
        assert!(is_link("tool"));
        let program = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(dir.path().join("tool"), program).unwrap();
        assert!(!is_link("tool"));

        symlink(dir.path().join("real"), dir.path().join("folder")).unwrap();
        symlink("/etc/hostname", dir.path().join("b.md")).unwrap();
        assert!(is_link("real/a.md"));
        assert!(!is_link("folder/a.md") && !is_link("b.md"));
    }
}
