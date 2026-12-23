//! How the terminal UI looks: what its settings window changes.
//!
//! That is up to the person at the keyboard and not to a project, so one file
//! holds it for all projects: `tui.toml` in traz's folder in the user's data
//! folder.

use anyhow::Context;
use serde::Deserialize;
use std::path::{Path, PathBuf};

use crate::config::{change_toml, shared_dir};

const FILE: &str = "tui.toml";

/// The colours of the terminal UI.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TuiTheme {
    #[default]
    Dark,
    Light,
    /// The colours in `theme.json`.
    Custom,
}

impl TuiTheme {
    fn name(self) -> &'static str {
        match self {
            TuiTheme::Dark => "dark",
            TuiTheme::Light => "light",
            TuiTheme::Custom => "custom",
        }
    }
}

/// One of the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TuiSetting {
    Theme,
    TimelineLine,
    EventIds,
    Cuby,
}

/// The settings, each with its default until it is changed.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct TuiSettings {
    pub theme: TuiTheme,
    /// The line that connects the events of a day.
    pub timeline_line: bool,
    /// The number in front of each event.
    pub event_ids: bool,
    /// Cuby in the header.
    pub cuby: bool,
}

impl Default for TuiSettings {
    fn default() -> Self {
        Self {
            theme: TuiTheme::default(),
            timeline_line: true,
            event_ids: true,
            cuby: true,
        }
    }
}

impl TuiSettings {
    /// The folder that `tui.toml` is in. With `$TRAZ_DB` it is the folder of
    /// that database, like for the other settings.
    pub fn dir() -> Option<PathBuf> {
        match std::env::var("TRAZ_DB") {
            Ok(db) => Path::new(&db).parent().map(Path::to_path_buf),
            Err(_) => shared_dir(),
        }
    }

    /// The settings that are saved in `dir`.
    pub fn load(dir: &Path) -> anyhow::Result<Self> {
        let path = dir.join(FILE);
        match std::fs::read_to_string(&path) {
            Ok(content) => toml::from_str(&content).with_context(|| {
                format!("{} is invalid, so the defaults are used", path.display())
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("Could not read {}", path.display())),
        }
    }

    /// Save the `changed` settings in `dir`. The rest of the file stays as it
    /// is: another window of traz may have changed it since.
    pub fn save(&self, changed: &[TuiSetting], dir: &Path) -> anyhow::Result<()> {
        let changes = changed.iter().map(|setting| match setting {
            TuiSetting::Theme => ("theme", self.theme.name().into()),
            TuiSetting::TimelineLine => ("timeline_line", self.timeline_line.into()),
            TuiSetting::EventIds => ("event_ids", self.event_ids.into()),
            TuiSetting::Cuby => ("cuby", self.cuby.into()),
        });
        change_toml::<Self>(&dir.join(FILE), changes.collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn dir() -> Dir {
        Dir(std::env::temp_dir().join(format!("traz_tui_settings_{}", uuid::Uuid::new_v4())))
    }

    #[test]
    fn what_is_changed_is_there_the_next_time() {
        let dir = dir();
        let first = TuiSettings::load(&dir.0).unwrap();
        assert_eq!(first, TuiSettings::default(), "without a file");
        assert!(first.cuby && first.timeline_line && first.event_ids);

        for theme in [TuiTheme::Light, TuiTheme::Custom, TuiTheme::Dark] {
            let now = TuiSettings {
                theme,
                ..first.clone()
            };
            now.save(&[TuiSetting::Theme], &dir.0).unwrap();
            assert_eq!(TuiSettings::load(&dir.0).unwrap(), now);
        }
        let other = TuiSettings {
            timeline_line: false,
            event_ids: false,
            cuby: false,
            ..first
        };
        let changed = [
            TuiSetting::TimelineLine,
            TuiSetting::EventIds,
            TuiSetting::Cuby,
        ];
        other.save(&changed, &dir.0).unwrap();
        assert_eq!(TuiSettings::load(&dir.0).unwrap(), other);
    }

    /// Two windows of traz can be open, and somebody can write in the file.
    #[test]
    fn only_what_was_changed_is_written() {
        let dir = dir();
        let start = TuiSettings::default();
        let light = TuiSettings {
            theme: TuiTheme::Light,
            ..start.clone()
        };
        light.save(&[TuiSetting::Theme], &dir.0).unwrap();
        // The other window still has the dark theme.
        let without_cuby = TuiSettings {
            cuby: false,
            ..start.clone()
        };
        without_cuby.save(&[TuiSetting::Cuby], &dir.0).unwrap();
        let saved = TuiSettings::load(&dir.0).unwrap();
        assert_eq!((saved.theme, saved.cuby), (TuiTheme::Light, false));

        let file = dir.0.join(FILE);
        fs::write(&file, "# mine\ncuby = false # for now\nlater = 1\n").unwrap();
        start.save(&[TuiSetting::Cuby], &dir.0).unwrap();
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "# mine\ncuby = true # for now\nlater = 1\n"
        );
    }

    #[test]
    fn a_file_with_a_mistake_is_reported_and_kept() {
        let dir = dir();
        fs::create_dir_all(&dir.0).unwrap();
        let file = dir.0.join(FILE);
        let start = TuiSettings::default();
        for wrong in ["theme = \"blue\"\n", "cuby = \n", "event_ids = 1\n"] {
            fs::write(&file, wrong).unwrap();
            let error = TuiSettings::load(&dir.0).unwrap_err().to_string();
            assert!(error.contains("tui.toml is invalid"), "{error}");
            let error = start.save(&[TuiSetting::TimelineLine], &dir.0);
            let error = error.unwrap_err().to_string();
            assert!(error.contains("not changed"), "{error}");
            assert_eq!(fs::read_to_string(&file).unwrap(), wrong);
        }
    }
}
