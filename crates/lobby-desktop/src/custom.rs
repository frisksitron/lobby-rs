//! The keys file in the person's custom folder.

pub mod watch;

use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    rc::Rc,
};

use gpui_kit::PlatformKeyboardMapper;
use lobby_client::Paths;
use serde_json::Value;
use tracing::warn;

use crate::commands::keys::{KEYS_CHECKED_FILE, KEYS_FILE, Keys, KeysError};

const GUIDE: &str = include_str!("../custom/AGENTS.md");
const GUIDE_FILE: &str = "AGENTS.md";

pub(crate) struct CustomFiles {
    root: PathBuf,
    key_mapper: Rc<dyn PlatformKeyboardMapper>,
    keys: Keys,
    keys_text: Option<String>,
    keys_problem: Option<KeysError>,
    /// Reports that could not be written: told once, written again at the next refresh.
    unwritten: BTreeSet<PathBuf>,
}

impl CustomFiles {
    pub(crate) fn open(paths: &Paths, key_mapper: Rc<dyn PlatformKeyboardMapper>) -> Self {
        let root = paths.custom_dir();
        let guide = fs::create_dir_all(&root).and_then(|()| {
            let file = root.join(GUIDE_FILE);
            if fs::read(&file).is_ok_and(|bytes| bytes == GUIDE.as_bytes()) {
                Ok(())
            } else {
                fs::write(file, GUIDE)
            }
        });
        if let Err(e) = guide {
            warn!(dir = %root.display(), error = %e, "the custom folder could not be made");
        }
        let mut custom = Self {
            root,
            keys: Keys::defaults(key_mapper.as_ref()),
            key_mapper,
            keys_text: None,
            keys_problem: None,
            unwritten: BTreeSet::new(),
        };
        custom.refresh();
        custom
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.root
    }

    pub(crate) fn keys(&self) -> &Keys {
        &self.keys
    }

    pub(crate) fn keys_problem(&self) -> Option<&KeysError> {
        self.keys_problem.as_ref()
    }

    pub(crate) fn refresh(&mut self) {
        self.refresh_keys();
        self.write_reports();
    }

    fn refresh_keys(&mut self) {
        let checked = match fs::read_to_string(self.root.join(KEYS_FILE)) {
            Ok(text) => {
                if self.keys_text.as_ref() == Some(&text) {
                    return;
                }
                let checked = Keys::parse_with_mapper(&text, self.key_mapper.as_ref());
                self.keys_text = Some(text);
                checked
            }
            Err(e)
                if e.kind() == io::ErrorKind::NotFound
                    && self.keys_text.is_none()
                    && self.keys_problem.is_none() =>
            {
                return;
            }
            Err(e) => {
                self.keys_text = None;
                if e.kind() == io::ErrorKind::NotFound {
                    Ok(Keys::defaults(self.key_mapper.as_ref()))
                } else {
                    Err(KeysError::Unreadable(e.to_string()))
                }
            }
        };
        match checked {
            Ok(keys) => {
                self.keys = keys;
                self.keys_problem = None;
            }
            Err(problem) => self.keys_problem = Some(problem),
        }
    }

    fn write_reports(&mut self) {
        let keys = report(&self.keys.report_value(self.keys_problem.as_ref()));
        self.put(self.root.join(KEYS_CHECKED_FILE), &keys);
    }

    /// Replaces `file` whole, so a reader never sees half of it.
    fn put(&mut self, file: PathBuf, text: &str) {
        if fs::read(&file).is_ok_and(|now| now == text.as_bytes()) {
            self.unwritten.remove(&file);
            return;
        }
        let part = file.with_extension("json.part");
        let written = fs::write(&part, text).and_then(|()| fs::rename(&part, &file));
        match written {
            Ok(()) => {
                self.unwritten.remove(&file);
            }
            Err(e) => {
                let _ = fs::remove_file(&part);
                if self.unwritten.insert(file.clone()) {
                    warn!(file = %file.display(), error = %e, "a custom report could not be written");
                }
            }
        }
    }
}

fn report(value: &Value) -> String {
    let mut text = serde_json::to_string_pretty(value).expect("a value is text");
    text.push('\n');
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn open(dir: &TempDir) -> CustomFiles {
        let paths = Paths {
            data_dir: dir.path().to_owned(),
        };
        CustomFiles::open(&paths, Rc::new(gpui_kit::DummyKeyboardMapper))
    }

    fn read(file: PathBuf) -> Value {
        serde_json::from_slice(&fs::read(file).unwrap()).unwrap()
    }

    #[test]
    fn key_saves_keep_the_last_good_bindings_and_deletion_restores_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let mut custom = open(&dir);
        let file = custom.dir().join(KEYS_FILE);
        let report = custom.dir().join(KEYS_CHECKED_FILE);
        assert_eq!(custom.keys(), &Keys::default());
        let text = r#"{"ctrl-shift-m":"voice.mute","ctrl-alt-left":null}"#;
        fs::write(&file, text).unwrap();
        custom.refresh();
        let saved = Keys::parse(text).unwrap();
        assert_eq!(custom.keys(), &saved);
        let before = fs::metadata(&report).unwrap().modified().unwrap();
        custom.refresh();
        assert_eq!(fs::metadata(&report).unwrap().modified().unwrap(), before);
        fs::write(&file, "{").unwrap();
        custom.refresh();
        assert!(custom.keys_problem().is_some());
        assert_eq!(custom.keys(), &saved);
        assert_eq!(
            read(report.clone()),
            saved.report_value(custom.keys_problem())
        );
        let restarted = open(&dir);
        assert!(restarted.keys_problem().is_some());
        assert_eq!(restarted.keys(), &Keys::default());
        fs::remove_file(&file).unwrap();
        custom.refresh();
        assert!(custom.keys_problem().is_none());
        assert_eq!(custom.keys(), &Keys::default());
        assert_eq!(read(report.clone()), Keys::default().report_value(None));
        fs::remove_file(&report).unwrap();
        custom.refresh();
        assert!(report.exists(), "a lost report is written again");

        // A file that cannot be read is a problem, and its going away is the defaults again.
        fs::create_dir(&file).unwrap();
        custom.refresh();
        assert!(matches!(
            custom.keys_problem(),
            Some(KeysError::Unreadable(_))
        ));
        fs::remove_dir(&file).unwrap();
        custom.refresh();
        assert!(custom.keys_problem().is_none());
        assert_eq!(custom.keys(), &Keys::default());
    }
}
