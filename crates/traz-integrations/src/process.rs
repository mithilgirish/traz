//! The programs that run on this computer: which of them started this one, and
//! whether one that was seen before still runs.

use chrono::{DateTime, Utc};
use std::path::PathBuf;
use traz_core::LiveProcess;

/// A running program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    /// The name of its file in small letters, without its folder and `.exe`.
    pub name: String,
    /// See [`LiveProcess::started`].
    pub started: String,
}

impl Process {
    fn new(pid: u32, file: &str, started: String) -> Self {
        Self {
            pid,
            name: short_name(file),
            started,
        }
    }
}

impl From<Process> for LiveProcess {
    fn from(process: Process) -> Self {
        Self {
            pid: process.pid,
            started: process.started,
        }
    }
}

/// A running program that another one has started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Child {
    pub pid: u32,
    /// See [`Process::name`].
    pub name: String,
    /// When it was started, to the second at least.
    pub since: DateTime<Utc>,
}

/// Whether a program that was seen before still runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Life {
    Running,
    /// It ended. Another program can have its number now.
    Gone,
    /// There is no way to know, say because it runs in another container.
    Unknown,
}

/// Most programs between this one and the one that started them all. A list that
/// is longer has a mistake in it.
const DEEPEST: usize = 40;

/// The programs that this one was started by, the nearest first.
pub fn ancestors() -> Vec<Process> {
    system::ancestors(std::process::id())
}

/// The running program with this number.
pub fn find(pid: u32) -> Option<Process> {
    system::find(pid)
}

/// The programs that the one with this number has started itself, and that still
/// run.
pub fn children(pid: u32) -> Vec<Child> {
    system::children(pid)
}

/// Whether each of these still runs.
pub fn lives(processes: &[LiveProcess]) -> Vec<Life> {
    if processes.is_empty() {
        return Vec::new();
    }
    system::lives(processes)
}

/// The other programs that have one of `files` open, as far as this user may see it.
pub fn users_of(files: &[PathBuf]) -> Vec<Process> {
    let files = files.iter().filter(|file| file.exists());
    let files: Vec<PathBuf> = files
        .filter_map(|file| std::path::absolute(file).ok())
        .collect();
    if files.is_empty() {
        return Vec::new();
    }
    let mut pids = system::users_of(&files);
    pids.sort_unstable();
    pids.dedup();
    pids.retain(|pid| *pid != std::process::id());
    pids.into_iter().filter_map(find).collect()
}

/// `C:\Tools\Claude.exe` is `claude`, and the login shell `-zsh` is `zsh`.
fn short_name(file: &str) -> String {
    let name = file.rsplit(['/', '\\']).next().unwrap_or(file).trim();
    let name = name.trim_start_matches('-').to_lowercase();
    name.strip_suffix(".exe").map(str::to_owned).unwrap_or(name)
}

#[cfg(windows)]
mod system {
    use super::{Child, DEEPEST, Life, Process, short_name};
    use chrono::DateTime;
    use std::collections::HashMap;
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;
    use std::ptr::null;
    use traz_core::LiveProcess;
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_INVALID_PARAMETER, ERROR_SUCCESS, FILETIME, GetLastError,
        INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::RestartManager::{
        CCH_RM_SESSION_KEY, RM_PROCESS_INFO, RmEndSession, RmGetList, RmRegisterResources,
        RmStartSession,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    /// Most programs that have a file open. With more, Windows names none of them.
    const MOST_USERS: usize = 64;

    /// What `GetExitCodeProcess` says about a program that has not ended.
    const STILL_ACTIVE: u32 = 259;

    /// Every program: its number, the one that started it, and its file.
    fn all() -> Vec<(u32, u32, String)> {
        let mut all = Vec::new();
        // SAFETY: `entry` is a plain structure for which all zeros is a valid
        // value, and it has its size in `dwSize` as the calls need it. The
        // snapshot is closed once, after the last use.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return all;
            }
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            let mut found = Process32FirstW(snapshot, &mut entry);
            while found != 0 {
                let file = &entry.szExeFile;
                let end = file.iter().position(|c| *c == 0).unwrap_or(file.len());
                let file = String::from_utf16_lossy(&file[..end]);
                all.push((entry.th32ProcessID, entry.th32ParentProcessID, file));
                found = Process32NextW(snapshot, &mut entry);
            }
            CloseHandle(snapshot);
        }
        all
    }

    /// When the program started, in steps of 100 nanoseconds.
    fn created(pid: u32) -> Result<u64, Life> {
        // SAFETY: the times and the code are written by the calls to variables
        // that live long enough, and the handle is closed once, after its last
        // use.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                // Another error means that there is one, of somebody else.
                return Err(match GetLastError() {
                    ERROR_INVALID_PARAMETER => Life::Gone,
                    _ => Life::Unknown,
                });
            }
            let mut times: [FILETIME; 4] = std::mem::zeroed();
            let [created, exited, kernel, user] = &mut times;
            let mut code = 0;
            let is_known = GetProcessTimes(handle, created, exited, kernel, user) != 0
                && GetExitCodeProcess(handle, &mut code) != 0;
            CloseHandle(handle);
            if !is_known {
                return Err(Life::Unknown);
            }
            // Windows keeps a program that has ended as long as somebody has a
            // handle to it.
            if code != STILL_ACTIVE {
                return Err(Life::Gone);
            }
            let [created, ..] = times;
            Ok(u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime))
        }
    }

    pub fn ancestors(pid: u32) -> Vec<Process> {
        let all: HashMap<u32, (u32, String)> = all()
            .into_iter()
            .map(|(pid, parent, file)| (pid, (parent, file)))
            .collect();
        let (mut pid, mut found) = (pid, Vec::new());
        let Ok(mut born) = created(pid) else {
            return found;
        };
        while found.len() < DEEPEST
            && let Some((parent, _)) = all.get(&pid)
            && let Some((_, file)) = all.get(parent)
            && let Ok(started) = created(*parent)
            // Windows does not tell when the parent has ended, and a later
            // program can have its number.
            && started <= born
            && *parent != pid
        {
            found.push(Process::new(*parent, file, started.to_string()));
            (pid, born) = (*parent, started);
        }
        found
    }

    pub fn find(pid: u32) -> Option<Process> {
        let started = created(pid).ok()?;
        let (_, _, file) = all().into_iter().find(|(other, ..)| *other == pid)?;
        Some(Process::new(pid, &file, started.to_string()))
    }

    pub fn children(pid: u32) -> Vec<Child> {
        /// Windows counts from the year 1601 on.
        const TO_1970: i64 = 11_644_473_600_000;
        let is_child = |(child, parent, _): &(u32, u32, String)| *parent == pid && *child != pid;
        let child = |(child, _, file): (u32, u32, String)| {
            let started = i64::try_from(created(child).ok()? / 10_000).ok()?;
            Some(Child {
                pid: child,
                name: short_name(&file),
                since: DateTime::from_timestamp_millis(started - TO_1970)?,
            })
        };
        all()
            .into_iter()
            .filter(is_child)
            .filter_map(child)
            .collect()
    }

    /// Windows tells it to setup programs, which must know what to close.
    pub fn users_of(files: &[PathBuf]) -> Vec<u32> {
        let wide = |file: &PathBuf| file.as_os_str().encode_wide().chain([0]).collect();
        let files: Vec<Vec<u16>> = files.iter().map(wide).collect();
        let names: Vec<*const u16> = files.iter().map(|file| file.as_ptr()).collect();
        let mut found = Vec::new();
        // SAFETY: every name ends with a zero and lives longer than the session, the key
        // has the room that Windows asks for, and `count` is the length of `programs`. The
        // session is ended once, after its last use.
        unsafe {
            let mut session = 0;
            let mut key = [0; CCH_RM_SESSION_KEY as usize + 1];
            if RmStartSession(&mut session, 0, key.as_mut_ptr()) != ERROR_SUCCESS {
                return found;
            }
            let count = names.len() as u32;
            let known = RmRegisterResources(session, count, names.as_ptr(), 0, null(), 0, null());
            if known == ERROR_SUCCESS {
                let mut programs = [RM_PROCESS_INFO::default(); MOST_USERS];
                let (mut needed, mut count, mut reasons) = (0, MOST_USERS as u32, 0);
                let list = programs.as_mut_ptr();
                if RmGetList(session, &mut needed, &mut count, list, &mut reasons) == ERROR_SUCCESS
                {
                    let programs = programs.iter().take(count as usize);
                    found.extend(programs.map(|program| program.Process.dwProcessId));
                }
            }
            RmEndSession(session);
        }
        found
    }

    pub fn lives(processes: &[LiveProcess]) -> Vec<Life> {
        let life = |process: &LiveProcess| match created(process.pid) {
            Ok(started) if started.to_string() == process.started => Life::Running,
            Ok(_) => Life::Gone,
            Err(life) => life,
        };
        processes.iter().map(life).collect()
    }
}

#[cfg(target_os = "linux")]
mod system {
    use super::{Child, DEEPEST, Life, Process, short_name};
    use chrono::{TimeDelta, Utc};
    use std::fs;
    use std::path::PathBuf;
    use traz_core::LiveProcess;

    /// The files that a program has open are links in its folder.
    pub fn users_of(files: &[PathBuf]) -> Vec<u32> {
        let real = files.iter().filter_map(|file| fs::canonicalize(file).ok());
        let files: Vec<PathBuf> = real.collect();
        let uses_one = |pid: &u32| {
            let open = fs::read_dir(format!("/proc/{pid}/fd"))
                .into_iter()
                .flatten();
            let mut open = open
                .flatten()
                .filter_map(|link| fs::read_link(link.path()).ok());
            open.any(|file| files.contains(&file))
        };
        let programs = fs::read_dir("/proc").into_iter().flatten().flatten();
        programs
            .filter_map(|folder| folder.file_name().to_str()?.parse().ok())
            .filter(uses_one)
            .collect()
    }

    struct Stat {
        file: String,
        state: char,
        parent: u32,
        /// In ticks since the computer was started.
        started: u64,
    }

    fn stat(pid: u32) -> Option<Stat> {
        // "12 (a name (with) brackets) S 1 ...", with the start as the 22nd.
        let text = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let (head, rest) = text.rsplit_once(')')?;
        let rest: Vec<&str> = rest.split_whitespace().collect();
        Some(Stat {
            file: head.split_once('(')?.1.to_owned(),
            state: rest.first()?.chars().next()?,
            parent: rest.get(1)?.parse().ok()?,
            started: rest.get(19)?.parse().ok()?,
        })
    }

    /// What the numbers of programs mean here: since when the computer runs, and
    /// in which container.
    fn place() -> String {
        let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap_or_default();
        let container = fs::read_link("/proc/self/ns/pid").unwrap_or_default();
        let digits = |text: &str| {
            text.chars()
                .filter(char::is_ascii_digit)
                .collect::<String>()
        };
        let boot: String = boot.chars().take(8).collect();
        format!("{boot}:{}", digits(&container.to_string_lossy()))
    }

    pub fn ancestors(pid: u32) -> Vec<Process> {
        let (place, mut found) = (place(), Vec::new());
        let mut next = stat(pid).map(|stat| stat.parent);
        while found.len() < DEEPEST
            && let Some(pid) = next.filter(|pid| *pid > 0)
            && let Some(stat) = stat(pid)
        {
            let started = format!("{place}:{}", stat.started);
            found.push(Process::new(pid, &stat.file, started));
            next = Some(stat.parent);
        }
        found
    }

    pub fn find(pid: u32) -> Option<Process> {
        let stat = stat(pid).filter(|stat| !is_dead(stat))?;
        let started = format!("{}:{}", place(), stat.started);
        Some(Process::new(pid, &stat.file, started))
    }

    pub fn children(pid: u32) -> Vec<Child> {
        // "12345.67 54321.00": seconds with two digits after the point. The ticks
        // of `/proc` are as long as the last one, on every usual computer.
        let uptime = fs::read_to_string("/proc/uptime").unwrap_or_default();
        let uptime = uptime.split(' ').next().unwrap_or_default();
        let (Ok(uptime), Ok(all)) = (
            uptime.replace('.', "").parse::<i64>(),
            fs::read_dir("/proc"),
        ) else {
            return Vec::new();
        };
        let now = Utc::now();
        let child = |entry: fs::DirEntry| {
            let child = entry.file_name().to_str()?.parse().ok()?;
            let stat = stat(child).filter(|stat| stat.parent == pid && !is_dead(stat))?;
            let age = uptime - i64::try_from(stat.started).ok()?;
            Some(Child {
                pid: child,
                name: short_name(&stat.file),
                since: now - TimeDelta::milliseconds(age * 10),
            })
        };
        all.flatten().filter_map(child).collect()
    }

    /// Whether only its exit code is left of it.
    fn is_dead(stat: &Stat) -> bool {
        matches!(stat.state, 'Z' | 'X' | 'x')
    }

    pub fn lives(processes: &[LiveProcess]) -> Vec<Life> {
        let here = place();
        let life = |process: &LiveProcess| {
            let Some((place, started)) = process.started.rsplit_once(':') else {
                return Life::Unknown;
            };
            let boot = |place: &str| place.split(':').next().map(str::to_owned);
            if boot(place) != boot(&here) {
                return Life::Gone;
            }
            if place != here {
                return Life::Unknown;
            }
            match stat(process.pid) {
                Some(stat) if !is_dead(&stat) && stat.started.to_string() == started => {
                    Life::Running
                }
                _ => Life::Gone,
            }
        };
        processes.iter().map(life).collect()
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
use ps as system;

/// macOS and the BSDs, by the program `ps`. It is there on Linux as well, where
/// the tests use it.
#[cfg(all(unix, any(test, not(target_os = "linux"))))]
mod ps {
    use super::{Child, DEEPEST, Life, Process, short_name};
    use chrono::NaiveDateTime;
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::process::Command;
    use traz_core::LiveProcess;

    struct Line {
        pid: u32,
        parent: u32,
        is_dead: bool,
        started: String,
        file: String,
    }

    /// What `ps` knows about every program, or about these.
    fn ask(pids: Option<&[u32]>) -> Vec<Line> {
        let mut ps = Command::new("ps");
        // It writes the time in the language and the zone of the user.
        ps.env("LC_ALL", "C").env("TZ", "UTC");
        ps.args(["-o", "pid=,ppid=,stat=,lstart=,comm="]);
        match pids {
            Some(pids) => {
                let pids: Vec<String> = pids.iter().map(u32::to_string).collect();
                ps.args(["-p", &pids.join(",")]);
            }
            None => {
                ps.arg("-ax");
            }
        }
        let output = ps.output().map(|output| output.stdout).unwrap_or_default();
        let output = String::from_utf8_lossy(&output);
        output.lines().filter_map(line).collect()
    }

    /// " 501  1 Ss   Thu Dec 24 05:14:23 2026     /bin/a program"
    fn line(text: &str) -> Option<Line> {
        let mut rest = text;
        let mut word = || {
            let (word, after) = rest.trim_start().split_once(' ')?;
            rest = after;
            Some(word)
        };
        let pid = word()?.parse().ok()?;
        let parent = word()?.parse().ok()?;
        let is_dead = word()?.starts_with('Z');
        let mut started = Vec::new();
        for _ in 0..5 {
            started.push(word()?);
        }
        Some(Line {
            pid,
            parent,
            is_dead,
            started: started.join(" "),
            file: rest.trim().to_owned(),
        })
    }

    pub fn ancestors(pid: u32) -> Vec<Process> {
        let all: HashMap<u32, Line> = ask(None).into_iter().map(|l| (l.pid, l)).collect();
        let mut found = Vec::new();
        let mut next = all.get(&pid).map(|line| line.parent);
        while found.len() < DEEPEST
            && let Some(line) = next.and_then(|pid| all.get(&pid))
            && line.pid > 0
        {
            found.push(Process::new(line.pid, &line.file, line.started.clone()));
            next = Some(line.parent);
        }
        found
    }

    pub fn find(pid: u32) -> Option<Process> {
        let lines = ask(Some(&[pid])).into_iter();
        let line = lines
            .into_iter()
            .find(|line| line.pid == pid && !line.is_dead)?;
        Some(Process::new(pid, &line.file, line.started))
    }

    pub fn children(pid: u32) -> Vec<Child> {
        let child = |line: Line| {
            let since = NaiveDateTime::parse_from_str(&line.started, "%a %b %e %H:%M:%S %Y");
            Some(Child {
                pid: line.pid,
                name: short_name(&line.file),
                since: since.ok()?.and_utc(),
            })
        };
        let of_it = |line: &Line| line.parent == pid && !line.is_dead;
        ask(None)
            .into_iter()
            .filter(of_it)
            .filter_map(child)
            .collect()
    }

    /// `ps` does not know the files, but `lsof` does.
    pub fn users_of(files: &[PathBuf]) -> Vec<u32> {
        let ask = |lsof: &str| {
            let mut lsof = Command::new(lsof);
            lsof.args(["-n", "-P", "-w", "-F", "p", "--"]).args(files);
            lsof.output()
        };
        // Not every program has the folder with the tools of the system on its PATH.
        let output = ask("lsof").or_else(|_| ask("/usr/sbin/lsof"));
        let output = output.map(|output| output.stdout).unwrap_or_default();
        let output = String::from_utf8_lossy(&output);
        let pid = |line: &str| line.strip_prefix('p')?.parse().ok();
        output.lines().filter_map(pid).collect()
    }

    pub fn lives(processes: &[LiveProcess]) -> Vec<Life> {
        let pids: Vec<u32> = processes.iter().map(|process| process.pid).collect();
        // This one is always there. Without it, `ps` did not work.
        let mut asked = pids.clone();
        asked.push(std::process::id());
        let lines = ask(Some(&asked));
        if lines.is_empty() {
            return vec![Life::Unknown; pids.len()];
        }
        let life = |process: &LiveProcess| {
            let is_it = |line: &&Line| {
                line.pid == process.pid && line.started == process.started && !line.is_dead
            };
            match lines.iter().find(is_it) {
                Some(_) => Life::Running,
                None => Life::Gone,
            }
        };
        processes.iter().map(life).collect()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_line_of_ps_is_read() {
            let text =
                "  501     1 Ss   Thu Dec  4 05:14:23 2026     /Applications/A b.app/A b (Plugin)";
            let line = super::line(text).unwrap();
            assert_eq!((line.pid, line.parent, line.is_dead), (501, 1, false));
            assert_eq!(line.started, "Thu Dec 4 05:14:23 2026");
            assert_eq!(line.file, "/Applications/A b.app/A b (Plugin)");
            assert!(
                super::line("  501  1 Z+  Thu Dec 24 05:14:23 2026 (sh)")
                    .unwrap()
                    .is_dead
            );
            assert!(super::line("ps: illegal option -- o").is_none());
        }

        #[test]
        fn ps_knows_this_program() {
            super::super::tests::knows_this_program(ancestors, find, lives);
            super::super::tests::knows_its_children(children);
        }

        #[test]
        fn lsof_knows_who_has_a_file_open() {
            // Not every Linux has it.
            if Command::new("lsof").arg("-v").output().is_ok() {
                super::super::tests::knows_who_has_a_file_open(users_of);
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::process::{Child, Command, Stdio};

    /// A program that waits until its input is closed.
    pub(crate) fn waiting() -> Child {
        waiting_with(Stdio::null())
    }

    fn waiting_with(output: Stdio) -> Child {
        let mut command = if cfg!(windows) {
            let mut command = Command::new("cmd");
            command.args(["/d", "/c", "set /p line="]);
            command
        } else {
            Command::new("cat")
        };
        command
            .stdin(Stdio::piped())
            .stdout(output)
            .spawn()
            .unwrap()
    }

    pub(super) fn knows_who_has_a_file_open(users_of: fn(&[PathBuf]) -> Vec<u32>) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a file.db");
        let output = std::fs::File::create(&file).unwrap();
        let mut child = waiting_with(output.into());
        let found = users_of(std::slice::from_ref(&file));
        drop(child.stdin.take());
        let _ = child.wait();
        assert!(found.contains(&child.id()), "{found:?}");
        assert!(!users_of(std::slice::from_ref(&file)).contains(&child.id()));
    }

    #[test]
    fn those_that_have_a_file_open_are_found() {
        knows_who_has_a_file_open(system::users_of);
        knows_who_has_a_file_open(|files| {
            let users = users_of(files);
            assert!(users.iter().all(|user| !user.name.is_empty()));
            users.iter().map(|user| user.pid).collect()
        });

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mine.db");
        assert!(users_of(std::slice::from_ref(&file)).is_empty());
        let _open = std::fs::File::create(&file).unwrap();
        let me = std::process::id();
        assert!(users_of(&[file]).iter().all(|user| user.pid != me));
    }

    pub(super) fn knows_this_program(
        ancestors: fn(u32) -> Vec<Process>,
        find: fn(u32) -> Option<Process>,
        lives: fn(&[LiveProcess]) -> Vec<Life>,
    ) {
        let me = std::process::id();
        let mut child = waiting();
        let of_child = ancestors(child.id());
        assert_eq!(of_child.first().map(|p| p.pid), Some(me));
        assert_eq!(of_child[1..], ancestors(me)[..]);
        assert!(!of_child[0].name.contains(['/', '\\']), "{of_child:?}");

        assert_eq!(find(me).as_ref(), of_child.first());
        let started = LiveProcess::from(find(child.id()).unwrap());
        assert_eq!(started.pid, child.id());
        let reused = LiveProcess {
            started: "1".into(),
            ..started.clone()
        };
        let me = LiveProcess::from(of_child[0].clone());
        let all = [me, started.clone()];
        assert_eq!(lives(&all), [Life::Running, Life::Running]);
        assert_ne!(lives(&[reused]), [Life::Running]);

        drop(child.stdin.take());
        // It is gone even if nobody asked how it ended yet, which leaves a
        // zombie on Unix. On Windows, `child` still has its handle.
        let gone = (0..200).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(25));
            lives(std::slice::from_ref(&started)) == [Life::Gone]
        });
        assert!(gone);
        let _ = child.wait();
        assert_eq!(lives(&[started]), [Life::Gone]);
        assert_eq!(find(child.id()), None);
    }

    pub(super) fn knows_its_children(children: fn(u32) -> Vec<super::Child>) {
        let me = std::process::id();
        let before = Utc::now();
        let mut child = waiting();
        let after = Utc::now();
        let of_me = children(me).into_iter().find(|c| c.pid == child.id());
        let of_me = of_me.expect("it runs");
        assert!(
            ["cat", "cmd", "findstr", "more"].contains(&&*of_me.name),
            "{of_me:?}"
        );
        // `ps` knows only the second. On Linux, it counts from the start of the
        // computer, and knows only the second of that, too.
        let blur = chrono::TimeDelta::seconds(2);
        let is_right = before - blur <= of_me.since && of_me.since <= after + blur;
        assert!(is_right, "{before} {of_me:?} {after}");
        assert!(!children(child.id()).iter().any(|c| c.pid == child.id()));

        drop(child.stdin.take());
        let _ = child.wait();
        assert!(!children(me).iter().any(|c| c.pid == child.id()));
    }

    #[test]
    fn the_system_knows_this_program() {
        knows_this_program(system::ancestors, system::find, system::lives);
        knows_its_children(system::children);
        assert!(lives(&[]).is_empty());
        assert_eq!(ancestors(), system::ancestors(std::process::id()));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_program_of_another_container_or_before_a_restart() {
        let me = LiveProcess::from(system::ancestors(waiting().id())[0].clone());
        let parts: Vec<&str> = me.started.split(':').collect();
        let with = |started: String| LiveProcess {
            started,
            ..me.clone()
        };
        let other_place = with(format!("{}:1:{}", parts[0], parts[2]));
        let before = with(format!("00000000:{}:{}", parts[1], parts[2]));
        assert_eq!(
            lives(&[me.clone(), other_place, before]),
            [Life::Running, Life::Unknown, Life::Gone]
        );
    }

    #[test]
    fn a_name_is_short() {
        for (file, name) in [
            (r"C:\Users\me\.local\bin\Claude.exe", "claude"),
            ("/usr/local/bin/codex", "codex"),
            ("-zsh", "zsh"),
            ("Cursor Helper (Plugin)", "cursor helper (plugin)"),
            ("node", "node"),
        ] {
            assert_eq!(short_name(file), name);
        }
    }
}
