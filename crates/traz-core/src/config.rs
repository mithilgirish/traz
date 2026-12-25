use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Global configuration for a traz instance.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrazConfig {
    /// Path to the SQLite database file. Always the database traz resolved,
    /// whatever `config.toml` says, so the file may leave it out.
    #[serde(default)]
    pub db_path: PathBuf,
    /// Default API port.
    #[serde(default = "default_api_port")]
    pub api_port: u16,
    /// Whether semantic search embeddings are enabled.
    #[serde(default)]
    pub embeddings_enabled: bool,
    /// Path to a custom embedding model if provided.
    #[serde(default)]
    pub embeddings_model_path: Option<PathBuf>,
    /// How many automatic backups (taken before every delete) to keep.
    /// `0` turns automatic backups off. Manual backups are never removed.
    #[serde(default = "default_backup_keep")]
    pub backup_keep: usize,
    /// An MCP tool call that would delete more events than this is refused
    /// unless it passes `confirm: true`. `0` means every such call needs it.
    #[serde(default = "default_confirm_above")]
    pub confirm_above: usize,
    /// How many safety copies of a project's memory to keep outside of the
    /// project, one a day. `0` turns them off.
    #[serde(default = "default_safety_copies")]
    pub safety_copies: usize,
    /// Whether to save the prompts given to Claude Code, each with a short form
    /// of the reply (see [`crate::prompt`]). `None` means that nobody was asked
    /// yet, so nothing is saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save_prompts: Option<bool>,
    /// Regular expressions for secrets that only the user knows how to recognise.
    /// What they match is hidden like any other secret.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secret_patterns: Vec<String>,
    /// Whether this project wants the git hooks. `traz init --no-hooks` says
    /// no, and then nothing reports them as missing.
    #[serde(default = "default_git_hooks")]
    pub git_hooks: bool,
    /// Whether to keep what the coding agents are doing right now (see
    /// [`crate::live`]). The settings of the shared memory turn it off for the
    /// whole computer, those of a project for that project.
    #[serde(default = "default_live_agents")]
    pub live_agents: bool,
    /// The branch that others start from, if it is not `main` or `master`: a new
    /// branch has the memory of that one, too. Without it, what the remote of the
    /// repository says counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_branch: Option<String>,
    /// The name of this project's Cuby, if somebody gave it one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cuby_name: Option<String>,
    /// The name of its colour, if somebody chose one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cuby_color: Option<String>,
    /// Where the safety copies of all projects go: `$TRAZ_SAFETY_DIR`, if that
    /// is a full path, or a folder in the user's data folder. Not in
    /// `config.toml`, because that file gets lost together with the memory.
    #[serde(skip)]
    pub safety_dir: Option<PathBuf>,
    /// Where the coding agents of all projects are kept while they work:
    /// `$TRAZ_LIVE_DB`, if that is a full path, or a file in the user's data
    /// folder. A process number means something on this computer only, so it has
    /// no place in the memory of a project, which can be backed up, moved and
    /// shared.
    #[serde(skip)]
    pub live_db: Option<PathBuf>,
    /// The folder of the shared memory. Its settings are those of the whole
    /// computer, wherever [`Self::live_db`] is.
    #[serde(skip)]
    pub shared_dir: Option<PathBuf>,
}

/// Port of the REST API when neither `api_port` nor `$TRAZ_PORT` is set.
pub const DEFAULT_API_PORT: u16 = 4000;

/// Automatic backups kept when `backup_keep` is not set.
pub const DEFAULT_BACKUP_KEEP: usize = 5;

/// Events an MCP tool call may delete without `confirm: true` when
/// `confirm_above` is not set.
pub const DEFAULT_CONFIRM_ABOVE: usize = 20;

/// Safety copies kept when `safety_copies` is not set.
pub const DEFAULT_SAFETY_COPIES: usize = 3;

fn default_api_port() -> u16 {
    DEFAULT_API_PORT
}

fn default_backup_keep() -> usize {
    DEFAULT_BACKUP_KEEP
}

fn default_confirm_above() -> usize {
    DEFAULT_CONFIRM_ABOVE
}

fn default_safety_copies() -> usize {
    DEFAULT_SAFETY_COPIES
}

fn default_git_hooks() -> bool {
    true
}

fn default_live_agents() -> bool {
    true
}

/// traz's folder in the user's data folder.
pub(crate) fn shared_dir() -> Option<PathBuf> {
    dirs::data_dir().map(|dir| dir.join("traz"))
}

/// Change settings in the TOML file at `path`, which traz reads as a `T`. The
/// rest of the file stays as it is, comments included.
pub(crate) fn change_toml<T: serde::de::DeserializeOwned>(
    path: &Path,
    settings: Vec<(&str, toml_edit::Value)>,
) -> anyhow::Result<()> {
    let content = match std::fs::read_to_string(path) {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("Could not read {}", path.display())),
    };
    let invalid = || format!("{} is invalid, so it was not changed", path.display());
    let mut file: toml_edit::DocumentMut = content.parse().with_context(invalid)?;
    for (name, value) in settings {
        match file.get_mut(name).and_then(toml_edit::Item::as_value_mut) {
            Some(old) => {
                // With the comment behind it.
                let around = old.decor().clone();
                *old = value;
                *old.decor_mut() = around;
            }
            None => file[name] = toml_edit::value(value),
        }
    }
    let content = file.to_string();
    // traz ignores a file with a wrong value as a whole.
    toml::from_str::<T>(&content).with_context(invalid)?;
    write_file(path, &content).with_context(|| format!("Could not write {}", path.display()))
}

/// Replace the content of the settings file at `path`.
fn write_file(path: &Path, content: &str) -> anyhow::Result<()> {
    let parent = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent)?;

    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let temp_path = parent.join(format!(".{name}.tmp.{}", std::process::id()));

    std::fs::write(&temp_path, content)?;

    // Ensure data is synced to physical storage before rename
    if let Ok(file) = std::fs::File::open(&temp_path) {
        let _ = file.sync_all();
    }

    // Atomic rename
    std::fs::rename(&temp_path, path)?;
    Ok(())
}

impl TrazConfig {
    /// Resolve configuration from environment, local file, and defaults.
    ///
    /// Priority:
    /// 1. `$TRAZ_DB` environment variable
    /// 2. Project-local `.traz/traz.db` (searches parent directories)
    /// 3. Global `~/.local/share/traz/traz.db` (XDG data dir)
    pub fn resolve() -> Self {
        let dir = std::env::current_dir().unwrap_or_default();
        Self::load_or_default(Self::memory_of(&dir))
    }

    /// The configuration that [`Self::resolve`] finds in `dir`, but without a word
    /// about an invalid file: hooks ask for it, and `traz tui` while it is open.
    pub fn of_folder(dir: &Path) -> Self {
        let db_path = Self::memory_of(dir);
        Self::load(db_path.clone())
            .unwrap_or_else(|_| Self::default_with_paths(db_path.clone()).in_environment(db_path))
    }

    /// The database that traz uses in `dir`.
    fn memory_of(dir: &Path) -> PathBuf {
        // 1. Check for environment override
        if let Ok(custom) = std::env::var("TRAZ_DB") {
            return PathBuf::from(custom);
        }

        // 2. Search upwards for .traz/traz.db (Project Local)
        let projects = dir.ancestors().map(|dir| dir.join(".traz"));
        if let Some(local_traz) = projects.into_iter().find(|traz| traz.is_dir()) {
            return local_traz.join("traz.db");
        }

        // 3. Fallback to Global
        let dir = shared_dir().unwrap_or_else(|| PathBuf::from("traz"));
        dir.join("traz.db")
    }

    /// The project that `dir` is in, if this is its memory: the folder with
    /// `.traz` in it. `None` for the shared memory. A memory that `$TRAZ_DB`
    /// names is that of `dir` itself, wherever it is.
    pub fn project_of(&self, dir: &Path) -> Option<PathBuf> {
        let folder = self.db_path.parent()?;
        if folder.file_name().is_some_and(|name| name == ".traz") {
            return folder.parent().map(Path::to_path_buf);
        }
        std::env::var_os("TRAZ_DB").map(|_| dir.to_path_buf())
    }

    /// The configuration of the database at `db_path`, with the defaults if its
    /// file is invalid.
    fn load_or_default(db_path: PathBuf) -> Self {
        // Said once: the config is resolved more than once per command.
        static WARNED: std::sync::Once = std::sync::Once::new();
        let config = Self::load(db_path.clone()).unwrap_or_else(|e| {
            // Falling back silently would also reset every valid setting
            // (embeddings, port, backups) without a word.
            WARNED.call_once(|| eprintln!("warning: using the defaults, because {e}"));
            Self::default_with_paths(db_path.clone()).in_environment(db_path)
        });
        let wrong = config.wrong_patterns();
        if !wrong.is_empty() {
            WARNED.call_once(|| {
                for e in wrong {
                    eprintln!("warning: traz does not use {e}");
                }
            });
        }
        config
    }

    /// Those of the `secret_patterns` that cannot be used.
    pub fn wrong_patterns(&self) -> Vec<crate::redact::InvalidPattern> {
        let patterns = self.secret_patterns.iter();
        let checked = patterns.map(|pattern| crate::redact::check_pattern(pattern));
        checked.filter_map(Result::err).collect()
    }

    /// The configuration of the database at `db_path`. An invalid file is an
    /// error and prints nothing: `traz tui` reads it again while it is open.
    pub fn load(db_path: PathBuf) -> anyhow::Result<Self> {
        let path = db_path.with_file_name("config.toml");
        let config = match std::fs::read_to_string(&path) {
            Ok(content) => toml::from_str::<Self>(&content)
                .map_err(|e| anyhow::anyhow!("{} is invalid: {}", path.display(), e.message()))?,
            Err(_) => Self::default_with_paths(db_path.clone()),
        };
        Ok(config.in_environment(db_path))
    }

    /// Add what is not in the file, or counts more than the file.
    fn in_environment(self, db_path: PathBuf) -> Self {
        let mut config = self;
        // Final enforcement of the resolved db_path
        config.db_path = db_path;

        config.safety_dir = match std::env::var_os("TRAZ_SAFETY_DIR").map(PathBuf::from) {
            // Any other would be a new folder for every place that traz runs in,
            // most of them inside the project.
            Some(dir) if dir.is_absolute() => Some(dir),
            _ => shared_dir().map(|dir| dir.join("safety")),
        };
        config.live_db = match std::env::var_os("TRAZ_LIVE_DB").map(PathBuf::from) {
            Some(file) if file.is_absolute() => Some(file),
            _ => shared_dir().map(|dir| dir.join("live.db")),
        };
        config.shared_dir = shared_dir();

        // Environment port override
        if let Ok(port_str) = std::env::var("TRAZ_PORT")
            && let Ok(p) = port_str.parse()
        {
            config.api_port = p;
        }

        // Escape hatch for CI / headless environments without ONNX runtime support.
        if std::env::var("TRAZ_DISABLE_EMBEDDINGS")
            .is_ok_and(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes"))
        {
            config.embeddings_enabled = false;
        }

        config
    }

    fn default_with_paths(db_path: PathBuf) -> Self {
        Self {
            db_path,
            api_port: DEFAULT_API_PORT,
            embeddings_enabled: false,
            embeddings_model_path: None,
            backup_keep: DEFAULT_BACKUP_KEEP,
            confirm_above: DEFAULT_CONFIRM_ABOVE,
            safety_copies: DEFAULT_SAFETY_COPIES,
            save_prompts: None,
            secret_patterns: Vec::new(),
            git_hooks: true,
            live_agents: true,
            main_branch: None,
            cuby_name: None,
            cuby_color: None,
            safety_dir: None,
            live_db: None,
            shared_dir: None,
        }
    }

    /// The settings of the whole computer.
    fn of_the_computer(&self) -> Option<anyhow::Result<Self>> {
        let shared = self.shared_dir.as_ref()?;
        Some(Self::load(shared.join("traz.db")))
    }

    /// Whether to keep what the coding agents are doing on this computer.
    pub fn keeps_live_agents(&self) -> bool {
        // An invalid file is no answer, as everywhere else.
        self.of_the_computer()
            .is_none_or(|config| config.map_or(true, |config| config.live_agents))
    }

    /// Where to keep what the coding agents are doing, or `None` if it is not
    /// kept: it is turned off in this project or for the whole computer.
    pub fn live_store(&self) -> Option<PathBuf> {
        let on = self.live_agents && self.keeps_live_agents();
        self.live_db.clone().filter(|_| on)
    }

    /// Turn keeping what the coding agents are doing on or off for the whole
    /// computer, in the settings of the shared memory. A project can turn it
    /// off for itself, in its own.
    pub fn set_live_agents(&mut self, on: bool) -> anyhow::Result<()> {
        let computer = self
            .of_the_computer()
            .context("There is no folder for the settings of traz")??;
        computer.set("live_agents", on)?;
        if computer.file() == self.file() {
            // Outside of a project, they are the settings here as well.
            self.live_agents = on;
        }
        Ok(())
    }

    /// Whether prompts are saved. Only an explicit yes counts.
    pub fn saves_prompts(&self) -> bool {
        self.save_prompts == Some(true)
    }

    /// Turn saving prompts on or off in `config.toml`.
    pub fn set_save_prompts(&mut self, on: bool) -> anyhow::Result<()> {
        self.set("save_prompts", on)?;
        self.save_prompts = Some(on);
        Ok(())
    }

    /// Turn semantic search on or off in `config.toml`.
    pub fn set_embeddings_enabled(&mut self, on: bool) -> anyhow::Result<()> {
        self.set("embeddings_enabled", on)?;
        self.embeddings_enabled = on;
        Ok(())
    }

    /// Remember in `config.toml` whether this project wants the git hooks.
    pub fn set_git_hooks(&mut self, wanted: bool) -> anyhow::Result<()> {
        if self.git_hooks != wanted {
            self.set("git_hooks", wanted)?;
            self.git_hooks = wanted;
        }
        Ok(())
    }

    /// Give this project's Cuby a name, in `config.toml`.
    pub fn set_cuby_name(&mut self, name: &str) -> anyhow::Result<()> {
        self.set("cuby_name", name)?;
        self.cuby_name = Some(name.to_owned());
        Ok(())
    }

    /// Give it another colour, in `config.toml`.
    pub fn set_cuby_color(&mut self, color: &str) -> anyhow::Result<()> {
        self.set("cuby_color", color)?;
        self.cuby_color = Some(color.to_owned());
        Ok(())
    }

    /// Change one setting in `config.toml`.
    fn set(&self, name: &str, value: impl Into<toml_edit::Value>) -> anyhow::Result<()> {
        change_toml::<Self>(&self.file(), vec![(name, value.into())])
    }

    /// Persist the current configuration to config.toml in the database directory.
    pub fn save(&self) -> anyhow::Result<()> {
        write_file(&self.file(), &toml::to_string_pretty(self)?)
    }

    fn file(&self) -> PathBuf {
        self.data_dir().join("config.toml")
    }

    /// Return the directory containing the database (for init, etc.)
    pub fn data_dir(&self) -> &Path {
        self.db_path.parent().unwrap_or(Path::new("."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::fs;
    use std::sync::{Mutex, MutexGuard, PoisonError};
    use std::time::SystemTime;

    /// Every test here reads environment variables, and some set them. Tests
    /// run in parallel in one process, so each must hold this while it runs.
    fn environment() -> MutexGuard<'static, ()> {
        static ENVIRONMENT: Mutex<()> = Mutex::new(());
        ENVIRONMENT.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn get_unique_temp_db_path(name: &str) -> (PathBuf, PathBuf) {
        let ts = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let unique_dir = std::env::temp_dir().join(format!("traz_config_test_{}_{}", name, ts));
        let _ = fs::create_dir_all(&unique_dir);
        let db_path = unique_dir.join("traz.db");
        (db_path, unique_dir)
    }

    #[test]
    fn test_config_default_values() {
        let _environment = environment();
        let db_path = PathBuf::from("/tmp/traz.db");
        let config = TrazConfig::default_with_paths(db_path.clone());
        assert_eq!(config.db_path, db_path);
        assert_eq!(config.api_port, 4000);
        assert!(!config.embeddings_enabled);
        assert!(config.embeddings_model_path.is_none());
    }

    #[test]
    fn a_project_without_git_hooks_is_remembered() {
        let _environment = environment();
        let (db_path, test_dir) = get_unique_temp_db_path("git_hooks");
        let load = || TrazConfig::load_or_default(db_path.clone());
        let file = test_dir.join("config.toml");
        assert!(load().git_hooks);
        // Most projects have them, and need no file to say so.
        load().set_git_hooks(true).unwrap();
        assert!(!file.exists());

        load().set_git_hooks(false).unwrap();
        assert!(!load().git_hooks);
        assert_eq!(fs::read_to_string(&file).unwrap(), "git_hooks = false\n");
        load().set_git_hooks(true).unwrap();
        assert!(load().git_hooks);
        let _ = fs::remove_dir_all(test_dir);
    }

    #[test]
    fn a_project_remembers_the_name_and_the_colour_of_its_cuby() {
        let _environment = environment();
        let (db_path, test_dir) = get_unique_temp_db_path("cuby_name");
        let load = || TrazConfig::load_or_default(db_path.clone());
        let mut config = load();
        assert_eq!(
            (config.cuby_name.clone(), config.cuby_color.clone()),
            (None, None)
        );
        config.set_cuby_name("Señor \"Bit\"").unwrap();
        config.set_cuby_color("peach").unwrap();
        for config in [config, load()] {
            assert_eq!(config.cuby_name.as_deref(), Some("Señor \"Bit\""));
            assert_eq!(config.cuby_color.as_deref(), Some("peach"));
        }
        let _ = fs::remove_dir_all(test_dir);
    }

    #[test]
    fn test_config_env_db_override() {
        let _environment = environment();
        let (db_path, test_dir) = get_unique_temp_db_path("env_db");
        unsafe {
            env::set_var("TRAZ_DB", &db_path);
        }

        let config = TrazConfig::resolve();
        assert_eq!(config.db_path, db_path);

        unsafe {
            env::remove_var("TRAZ_DB");
        }
        let _ = fs::remove_dir_all(test_dir);
    }

    #[test]
    fn test_config_env_port_override() {
        let _environment = environment();
        let (db_path, test_dir) = get_unique_temp_db_path("env_port");
        unsafe {
            env::set_var("TRAZ_PORT", "8888");
        }

        let config = TrazConfig::load_or_default(db_path);
        assert_eq!(config.api_port, 8888);

        unsafe {
            env::remove_var("TRAZ_PORT");
        }
        let _ = fs::remove_dir_all(test_dir);
    }

    /// The user guide shows a `config.toml` with only the settings to change.
    /// It used to be ignored for lacking `db_path`.
    #[test]
    fn test_config_file_may_set_only_some_settings() {
        let _environment = environment();
        let (db_path, test_dir) = get_unique_temp_db_path("partial");
        fs::write(
            test_dir.join("config.toml"),
            "backup_keep = 2\nconfirm_above = 5\n",
        )
        .unwrap();

        let config = TrazConfig::load_or_default(db_path.clone());
        assert_eq!(config.backup_keep, 2);
        assert_eq!(config.confirm_above, 5);
        assert_eq!(config.db_path, db_path);
        assert!(!config.embeddings_enabled);

        // A file written before a setting existed gets that setting's default.
        fs::write(test_dir.join("config.toml"), "db_path = \"x\"\n").unwrap();
        let config = TrazConfig::load_or_default(db_path.clone());
        assert_eq!(config.db_path, db_path, "the resolved path wins");
        assert_eq!(config.backup_keep, DEFAULT_BACKUP_KEEP);
        assert_eq!(config.confirm_above, DEFAULT_CONFIRM_ABOVE);

        let _ = fs::remove_dir_all(test_dir);
    }

    #[test]
    fn an_invalid_file_is_an_error_or_gives_the_defaults() {
        let _environment = environment();
        let (db_path, test_dir) = get_unique_temp_db_path("invalid");
        let load = || TrazConfig::load(db_path.clone());
        assert!(load().unwrap().git_hooks, "without a file");

        let file = test_dir.join("config.toml");
        fs::write(&file, "git_hooks = false\nbackup_keep = \"many\"\n").unwrap();
        let error = load().unwrap_err().to_string();
        assert!(error.contains("config.toml is invalid: "), "{error}");
        assert!(!error.contains('\n'), "{error}");

        unsafe { env::set_var("TRAZ_PORT", "8889") };
        let config = TrazConfig::load_or_default(db_path.clone());
        unsafe { env::remove_var("TRAZ_PORT") };
        assert_eq!((config.git_hooks, config.api_port), (true, 8889));
        assert_eq!(config.db_path, db_path);
        assert!(config.safety_dir.is_some());

        fs::write(&file, "git_hooks = false\n").unwrap();
        assert!(!load().unwrap().git_hooks);
        let _ = fs::remove_dir_all(test_dir);
    }

    #[test]
    fn the_memory_of_a_folder_is_the_nearest_one() {
        let _environment = environment();
        let (_, project) = get_unique_temp_db_path("of_folder");
        let inside = project.join("src").join("deep");
        fs::create_dir_all(&inside).unwrap();
        fs::create_dir_all(project.join(".traz")).unwrap();
        fs::write(
            project.join(".traz").join("config.toml"),
            "api_port = 4321\n",
        )
        .unwrap();
        for dir in [&project, &inside] {
            let config = TrazConfig::of_folder(dir);
            assert_eq!(config.db_path, project.join(".traz").join("traz.db"));
            assert_eq!(config.api_port, 4321);
            assert_eq!(config.project_of(dir), Some(project.clone()));
        }
        // An invalid file counts as none.
        fs::write(
            project.join(".traz").join("config.toml"),
            "api_port = 1.5\n",
        )
        .unwrap();
        assert_eq!(TrazConfig::of_folder(&inside).api_port, DEFAULT_API_PORT);

        // The memory that is there for every other folder belongs to no project,
        // and one that is named belongs to wherever it is used.
        let shared = TrazConfig::load(project.join("shared").join("traz.db")).unwrap();
        assert_eq!(shared.project_of(&inside), None);
        unsafe { env::set_var("TRAZ_DB", project.join("mine.db")) };
        let named = TrazConfig::of_folder(&inside);
        let of_named = named.project_of(&inside);
        unsafe { env::remove_var("TRAZ_DB") };
        assert_eq!(named.db_path, project.join("mine.db"));
        assert_eq!(of_named, Some(inside));
        let _ = fs::remove_dir_all(project);
    }

    #[test]
    fn agents_are_kept_unless_a_project_or_the_computer_says_no() {
        let _environment = environment();
        let (db_path, project) = get_unique_temp_db_path("live_project");
        let (_, computer) = get_unique_temp_db_path("live_computer");
        let live_db = computer.join("live.db");
        let load = |variable: &Path| {
            unsafe { env::set_var("TRAZ_LIVE_DB", variable) };
            let mut config = TrazConfig::load_or_default(db_path.clone());
            unsafe { env::remove_var("TRAZ_LIVE_DB") };
            assert_eq!(config.shared_dir, shared_dir());
            // The settings of the computer that runs the tests have no say.
            config.shared_dir = Some(computer.clone());
            config
        };
        let on = Some(live_db.clone());
        assert_eq!(load(&live_db).live_store(), on);
        for other in ["", "live.db", "../live.db"] {
            let used = load(Path::new(other)).live_db;
            assert!(used.is_none_or(|file| file.is_absolute() && file != live_db));
        }

        load(&live_db).set_live_agents(false).unwrap();
        assert_eq!(load(&live_db).live_store(), None);
        assert!(!load(&live_db).keeps_live_agents());
        let own = project.join("config.toml");
        assert!(!own.exists(), "it is a setting of the computer");
        // It counts wherever the file with the agents is.
        assert_eq!(load(&project.join("live.db")).live_store(), None);
        load(&live_db).set_live_agents(true).unwrap();
        assert_eq!(load(&live_db).live_store(), on);

        // In a folder without a memory of its own, it counts at once.
        let mut shared = TrazConfig {
            db_path: computer.join("traz.db"),
            ..load(&live_db)
        };
        for on in [false, true] {
            shared.set_live_agents(on).unwrap();
            assert_eq!((shared.live_agents, shared.keeps_live_agents()), (on, on));
        }

        fs::write(&own, "live_agents = false\n").unwrap();
        assert_eq!(load(&live_db).live_store(), None);
        assert!(load(&live_db).keeps_live_agents(), "elsewhere");

        // A mistake in a file is no reason to turn it off, or to write into it.
        fs::remove_file(&own).unwrap();
        fs::write(computer.join("config.toml"), "live_agents = 1\n").unwrap();
        assert_eq!(load(&live_db).live_store(), on);
        let error = load(&live_db).set_live_agents(false).unwrap_err();
        assert!(error.to_string().contains("is invalid"), "{error}");
        for dir in [project, computer] {
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn test_config_safety_dir_is_a_full_path() {
        let _environment = environment();
        let full = env::temp_dir().join("traz-copies");
        let safety_dir = |value: &Path| {
            unsafe { env::set_var("TRAZ_SAFETY_DIR", value) };
            let config = TrazConfig::load_or_default(PathBuf::from("no-such-folder/traz.db"));
            unsafe { env::remove_var("TRAZ_SAFETY_DIR") };
            config.safety_dir
        };
        assert_eq!(safety_dir(&full).as_ref(), Some(&full));
        for other in ["", "traz-copies", "../traz-copies"] {
            let used = safety_dir(Path::new(other));
            assert!(used.is_none_or(|dir| dir.is_absolute() && dir != full));
        }
    }

    #[test]
    fn saving_prompts_is_off_until_someone_turns_it_on() {
        let _environment = environment();
        let (db_path, test_dir) = get_unique_temp_db_path("save_prompts");
        let file = test_dir.join("config.toml");
        let load = || TrazConfig::load_or_default(db_path.clone());

        let mut config = load();
        assert_eq!((config.save_prompts, config.saves_prompts()), (None, false));
        config.set_save_prompts(true).unwrap();
        assert!(config.saves_prompts() && load().saves_prompts());
        config.set_save_prompts(false).unwrap();
        assert_eq!(load().save_prompts, Some(false), "asked, and it is a no");

        // What the user wrote in the file stays.
        let written = "# keep more\nbackup_keep = 9 # nine\n";
        fs::write(&file, written).unwrap();
        load().set_save_prompts(true).unwrap();
        let content = fs::read_to_string(&file).unwrap();
        assert_eq!(content, format!("{written}save_prompts = true\n"));
        assert_eq!(load().backup_keep, 9);

        // Nor does another setting take the answer back, whatever it knew.
        let mut before = load();
        before.save_prompts = None;
        before.set_embeddings_enabled(true).unwrap();
        assert!(before.embeddings_enabled && load().embeddings_enabled);
        assert!(load().saves_prompts() && load().backup_keep == 9);

        for invalid in ["backup_keep = \n", "backup_keep = \"nine\"\n"] {
            fs::write(&file, invalid).unwrap();
            let error = load().set_save_prompts(true).unwrap_err();
            assert!(error.to_string().contains("not changed"), "{error}");
            assert_eq!(fs::read_to_string(&file).unwrap(), invalid);
        }
        let _ = fs::remove_dir_all(test_dir);
    }

    #[test]
    fn own_patterns_for_secrets_are_read_and_kept() {
        let _environment = environment();
        let (db_path, test_dir) = get_unique_temp_db_path("patterns");
        let file = test_dir.join("config.toml");
        let config = TrazConfig::load(db_path.clone()).unwrap();
        assert_eq!(config.secret_patterns, [""; 0]);
        config.save().unwrap();
        assert!(
            !fs::read_to_string(&file)
                .unwrap()
                .contains("secret_patterns")
        );

        let line = "# Badges\nsecret_patterns = ['ACME-[0-9]{8}', '[', 'x*']\n";
        fs::write(&file, line).unwrap();
        let mut config = TrazConfig::load(db_path.clone()).unwrap();
        assert_eq!(config.secret_patterns, ["ACME-[0-9]{8}", "[", "x*"]);
        let wrong = config.wrong_patterns();
        let wrong: Vec<_> = wrong.iter().map(|e| &*e.pattern).collect();
        assert_eq!(wrong, ["[", "x*"]);
        // Another setting that traz changes leaves them alone.
        config.set_save_prompts(true).unwrap();
        assert!(fs::read_to_string(&file).unwrap().contains(line));
        let again = TrazConfig::load(db_path).unwrap();
        assert_eq!(again.secret_patterns, config.secret_patterns);
        let _ = fs::remove_dir_all(test_dir);
    }

    #[test]
    fn test_config_save_and_load() {
        let _environment = environment();
        let (db_path, test_dir) = get_unique_temp_db_path("save_load");

        let mut config = TrazConfig::default_with_paths(db_path.clone());
        config.api_port = 5555;
        config.embeddings_enabled = true;
        config.save().unwrap();

        // Load it back and verify it matches the saved properties
        let loaded = TrazConfig::load_or_default(db_path);
        assert_eq!(loaded.api_port, 5555);
        assert!(loaded.embeddings_enabled);

        let _ = fs::remove_dir_all(test_dir);
    }
}
