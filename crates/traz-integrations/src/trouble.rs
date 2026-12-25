//! What the user can do about an error of a memory. SQLite says only what it could
//! not do.

use crate::process::{self, Process};
use std::path::{Path, PathBuf};

/// What to do about `error`, if it says that the memory in the file `memory` cannot be
/// used. It must be the whole error with its causes, as `{:#}` writes it, and not from
/// something that uses another database, such as the one for `traz agents`.
pub fn advice(error: &str, memory: &Path) -> Option<String> {
    let file = memory.display();
    let not_open = format!(
        "traz cannot open the memory {file}. Check that you may read and change this file and \
         its folder."
    );
    if error.contains(&format!(
        "Unable to open connection to local database {file}:"
    )) {
        return Some(not_open);
    }
    // What SQLite says is the cause, and so the end. Elsewhere it is about a backup, or a
    // text that somebody wrote, such as the title of an event.
    let (_, failure) = error.rsplit_once("SQLite failure: `")?;
    let failure = failure.strip_suffix('`')?;
    if failure.starts_with("malformed database schema") {
        return Some(damaged(memory));
    }
    Some(match failure {
        "database is locked" | "database table is locked" => {
            locked(memory, &process::users_of(&files_of(memory)))
        }
        "unable to open database file" => not_open,
        "attempt to write a readonly database" => format!(
            "traz may read the memory {file}, but not change it. Check the permissions of this \
             file and its folder."
        ),
        "database or disk is full" => format!(
            "There is no room left on the disk of the memory {file}. Free some, and try again."
        ),
        "file is not a database" | "database disk image is malformed" => damaged(memory),
        _ => return None,
    })
}

/// `traz restore` works in the memory that is there, so the damaged one has to go first.
fn damaged(memory: &Path) -> String {
    // Only the memory of a project has safety copies.
    let is_of_project = memory.parent().is_some_and(|dir| dir.ends_with(".traz"));
    let copy = match is_of_project {
        true => ", or run `traz init`, which offers the latest safety copy",
        false => "",
    };
    format!(
        "The memory {} is damaged. Move this file to another folder, together with those next to \
         it that end in -wal and -shm. Then run `traz restore` with a name that `traz backup \
         --list` shows{copy}.",
        memory.display()
    )
}

/// The files that SQLite has open for the memory in `memory`.
fn files_of(memory: &Path) -> Vec<PathBuf> {
    let with = |end: &str| {
        let mut file = memory.as_os_str().to_owned();
        file.push(end);
        PathBuf::from(file)
    };
    vec![memory.to_owned(), with("-wal"), with("-shm")]
}

fn locked(memory: &Path, users: &[Process]) -> String {
    let name = |user: &Process| format!("{} (PID {})", user.name, user.pid);
    let names: Vec<String> = users.iter().map(name).collect();
    let who = match names.is_empty() {
        true => "traz cannot see which one.".to_owned(),
        false => format!("These have it open: {}.", names.join(", ")),
    };
    format!(
        "Another program is writing to the memory {} and did not finish in time. {who} Try \
         again, and if it stays like this, close the one that hangs.",
        memory.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_of_the_memory_comes_with_advice() {
        let memory = Path::new("/work/shop/.traz/traz.db");
        for (error, what) in [
            ("database is locked", "traz cannot see which one."),
            ("attempt to write a readonly database", "permissions"),
            ("database or disk is full", "no room left"),
            ("file is not a database", "`traz restore`"),
            ("database disk image is malformed", "`traz init`"),
            ("unable to open database file", "read and change this file"),
        ] {
            let error = format!("Failed to run database migrations: SQLite failure: `{error}`");
            let advice = advice(&error, memory).expect(&error);
            assert!(advice.contains(what), "{advice}");
            assert!(advice.contains("/work/shop/.traz/traz.db"), "{advice}");
        }
        let error = "Failed to connect to database: `Unable to open connection to local database \
                     /work/shop/.traz/traz.db: 14`";
        assert!(advice(error, memory).unwrap().contains("cannot open"));

        // Nobody has saved copies of the memory that is not of a project.
        let error = "SQLite failure: `file is not a database`";
        let shared = advice(error, Path::new("/home/me/.local/share/traz/traz.db")).unwrap();
        assert!(shared.contains("`traz restore`") && !shared.contains("`traz init`"));

        for other in [
            "No event with ID 7",
            "Unknown tag: database is locked",
            "SQLite failure: `no such column: tag`",
            // About a backup, the live agents, and an event with such a title.
            "old.db is not a usable traz backup (SQLite failure: `file is not a database`); \
             nothing was changed",
            "Failed to connect to database: `Unable to open connection to local database \
             /home/me/.local/share/traz/live.db: 14`",
            "Nothing was deleted. The newest:\n- #7 Fix SQLite failure: `file is not a database` \
             on start\nCall it again with confirm: true.",
        ] {
            assert_eq!(advice(other, memory), None, "{other}");
        }
    }

    #[test]
    fn those_that_have_the_memory_open_are_named() {
        let program = |pid, name: &str| Process {
            pid,
            name: name.to_owned(),
            started: "1".to_owned(),
        };
        let users = [program(4711, "traz"), program(99, "sqlitebrowser")];
        let text = locked(Path::new("traz.db"), &users);
        assert!(text.contains("open: traz (PID 4711), sqlitebrowser (PID 99)."));
    }
}
