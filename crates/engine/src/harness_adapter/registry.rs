//! An immutable installation's declarations, shared by its settings owner and root profiles.
use super::{
    BUILT_IN, DeclarationError, DeclaredHarness, ParsedDeclaration, all_declarations, error,
    parse_source,
};
use nix::{
    fcntl::{OFlag, open, openat},
    sys::stat::Mode,
};
use std::io::Read;
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Component, Path},
    sync::Arc,
};

#[derive(Clone, Default)]
pub struct HarnessRegistry {
    custom: Arc<BTreeMap<String, Arc<DeclaredHarness>>>,
}

impl HarnessRegistry {
    pub fn load(state: &Path) -> Result<Self, String> {
        let directory = state.join("harnesses");
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(format!("{}: {e}", directory.display())),
        };
        let mut custom = BTreeMap::new();
        for entry in entries {
            let entry = entry.map_err(|e| format!("{}: {e}", directory.display()))?;
            let path = entry.path();
            if !entry.file_name().as_encoded_bytes().ends_with(b".toml") {
                continue;
            }
            let read = || -> Result<DeclaredHarness, DeclarationError> {
                let ty = entry.file_type().map_err(|e| error(e.to_string()))?;
                if !ty.is_file() {
                    return Err(error("declaration must be a regular file"));
                }
                let filename = entry.file_name();
                let name = filename
                    .to_str()
                    .and_then(|s| s.strip_suffix(".toml"))
                    .ok_or_else(|| error("invalid harness identifier"))?;
                if !circular_actors::agent_actor::is_harness_identifier(name) {
                    return Err(error("invalid harness identifier"));
                }
                if name == "host" || all_declarations().iter().any(|h| h.name() == name) {
                    return Err(error(format!("reserved harness name {name:?}")));
                }
                let source = read_regular(&directory, Path::new(&filename))
                    .map_err(|e| error(e.to_string()))?;
                let ParsedDeclaration::Harness(harness) =
                    parse_source(&source, false, &BUILT_IN, |file| {
                        read_regular(&directory.join(format!("{name}.d")), Path::new(file))
                            .map_err(|e| error(format!("template {file:?}: {e}")))
                    })?
                else {
                    unreachable!("harness vocabulary")
                };
                if harness.name() != name {
                    return Err(error(format!(
                        "declared name {:?} differs from file name",
                        harness.name()
                    )));
                }
                Ok(harness)
            };
            let harness = read().map_err(|e| format!("ConfigRejected: {}: {e}", path.display()))?;
            custom.insert(harness.name().to_owned(), Arc::new(harness));
        }
        Ok(Self {
            custom: Arc::new(custom),
        })
    }

    pub fn accepted_agent_harnesses(&self) -> impl Iterator<Item = &Arc<DeclaredHarness>> {
        all_declarations()
            .iter()
            .filter(|h| !h.test_only)
            .chain(self.custom.values())
    }
    pub fn get(&self, name: &str) -> Option<&Arc<DeclaredHarness>> {
        self.accepted_agent_harnesses()
            .find(|h| h.name() == name)
            .or_else(|| {
                all_declarations().iter().find(|h| {
                    cfg!(feature = "test-support")
                        && h.test_only
                        && h.session.is_some()
                        && h.name() == name
                })
            })
    }
}

fn read_regular(base: &Path, file: &Path) -> io::Result<String> {
    let mut parts = file.components().peekable();
    if parts.peek().is_none() || !file.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let flags = OFlag::O_RDONLY | OFlag::O_CLOEXEC | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK;
    let mut fd = open(base, flags | OFlag::O_DIRECTORY, Mode::empty())?;
    while let Some(part) = parts.next() {
        let flags = if parts.peek().is_some() {
            flags | OFlag::O_DIRECTORY
        } else {
            flags
        };
        fd = openat(&fd, part.as_os_str(), flags, Mode::empty())?;
    }
    let mut file = fs::File::from(fd);
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    Ok(text)
}

