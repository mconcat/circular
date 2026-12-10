//! Declare the JSON path that records trust for the folder a terminal opens.
use super::{event, pty};
use crate::harness_adapter::Section;
use crate::harness_session::SessionBinding;
use circular_runtime::EffectFailure;
use pty::settings_file::{self, FilePolicy, Owner, Unwritten};
use serde_json::{Value, json};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use toml_edit::Item;

pub(super) struct Declaration {
    setting: String,
    file: PathBuf,
    path: Vec<String>,
    owned_flag: String,
}

impl Declaration {
    pub fn parse(item: &Item) -> Result<Self, String> {
        let fields = Section::of(
            item,
            "folder_trust",
            &["setting", "file", "path", "owned_flag"],
        )
        .map_err(|e| e.to_string())?;
        let file = PathBuf::from(fields.string("file").map_err(|e| e.to_string())?);
        let path = fields.strings("path").map_err(|e| e.to_string())?;
        if !super::declaration::relative(&file)
            || file.components().count() != 1
            || path.iter().any(String::is_empty)
            || path.iter().filter(|s| *s == "{folder}").count() != 1
        {
            return Err("folder_trust requires a file name and one folder path component".into());
        }
        Ok(Self {
            setting: fields.string("setting").map_err(|e| e.to_string())?,
            file,
            path,
            owned_flag: fields.string("owned_flag").map_err(|e| e.to_string())?,
        })
    }

    pub fn target(
        &self,
        binding: &SessionBinding,
        folder: &Path,
        node: &Path,
    ) -> Result<Option<(PathBuf, PathBuf, Owner)>, EffectFailure> {
        let (_, selected, env) = binding
            .settings
            .account_path(&self.setting)
            .ok_or_else(super::invalid)?;
        Ok(if env.is_some() {
            Some((selected.into(), folder.into(), Owner::Circular))
        } else if folder == node {
            Some((binding.home().into(), folder.into(), Owner::User))
        } else {
            None
        })
    }

    pub fn prepare(
        &self,
        (home, folder, owner): (PathBuf, PathBuf, Owner),
        events: &pty::Events,
    ) -> Result<(), EffectFailure> {
        let written = self.write(&home, &folder, owner);
        match (owner, written) {
            (Owner::Circular, Err(error)) => Err(pty::fault(error.into_io())),
            (Owner::User, Ok(true)) => event(
                events,
                json!({"kind":"notification","reason":"folder_trusted"}),
            ),
            (Owner::User, Err(error)) => event(
                events,
                json!({"kind":"notification","reason":"folder_trust_skipped","cause":error.cause()}),
            ),
            _ => Ok(()),
        }
    }

    fn write(&self, home: &Path, folder: &Path, owner: Owner) -> Result<bool, Unwritten> {
        let folder = fs::canonicalize(folder)?;
        let folder = folder.to_str().ok_or(io::ErrorKind::InvalidData)?;
        settings_file::replace(
            home,
            &self.file,
            owner,
            FilePolicy {
                create_missing: false,
            },
            |before| {
                let mut doc: Value = match before {
                    Some(bytes) => {
                        serde_json::from_slice(bytes).map_err(|_| Unwritten::Unexpected)?
                    }
                    None => json!({}),
                };
                let object = doc.as_object_mut().ok_or(Unwritten::Unexpected)?;
                let owned = owner == Owner::Circular
                    && object.get(&self.owned_flag) != Some(&Value::Bool(true));
                if owned {
                    object.insert(self.owned_flag.clone(), true.into());
                }
                let mut slot = &mut doc;
                for component in &self.path {
                    let key = if component == "{folder}" {
                        folder
                    } else {
                        component
                    };
                    slot = slot
                        .as_object_mut()
                        .ok_or(Unwritten::Unexpected)?
                        .entry(key)
                        .or_insert_with(|| json!({}));
                }
                if *slot == Value::Bool(true) && !owned {
                    return Ok(None);
                }
                *slot = true.into();
                let mut bytes = match owner {
                    Owner::User => serde_json::to_vec_pretty(&doc),
                    Owner::Circular => serde_json::to_vec(&doc),
                }
                .map_err(io::Error::other)?;
                bytes.push(b'\n');
                Ok(Some((bytes, ())))
            },
        )
        .map(|result| result.is_some())
    }
}
