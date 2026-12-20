use super::{NamedRegisters, Register};
use crate::clipboard::Clip;
use bincode::Options;
use std::fs;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

pub(crate) fn read_slot<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<T> {
    let bytes = fs::read(path)?;
    bincode::DefaultOptions::new()
        .deserialize(&bytes)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

pub(crate) fn save_slot<T: serde::Serialize>(
    dir: &Path,
    name: char,
    value: Option<T>,
) -> io::Result<()> {
    let path = dir.join(format!("{name}.v1"));
    let Some(value) = value else {
        return match fs::remove_file(path) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        };
    };
    fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    {
        let mut writer = BufWriter::new(&mut file);
        bincode::DefaultOptions::new()
            .serialize_into(&mut writer, &value)
            .map_err(io::Error::other)?;
        writer.flush()?;
    }
    file.persist(path).map_err(|err| err.error)?;
    Ok(())
}

impl NamedRegisters {
    pub(crate) fn load(dir: PathBuf, mut warn: impl FnMut(String)) -> Self {
        let mut slots = Default::default();
        Self::read_slots(&dir, &mut slots, &mut warn);
        Self {
            slots,
            directory: Some(dir),
        }
    }

    fn read_slots(dir: &Path, slots: &mut [Option<Clip>; 26], warn: &mut impl FnMut(String)) {
        let files = match fs::read_dir(dir) {
            Ok(files) => files,
            Err(err) => {
                if err.kind() != io::ErrorKind::NotFound {
                    warn(format!("Could not read {}: {err}", dir.display()));
                }
                return;
            }
        };
        for file in files {
            let file = match file {
                Ok(file) => file,
                Err(err) => {
                    warn(format!("Could not read {}: {err}", dir.display()));
                    continue;
                }
            };
            let filename = file.file_name();
            let [name @ b'a'..=b'z', b'.', b'v', b'1'] = filename.as_encoded_bytes() else {
                continue;
            };
            match read_slot(&file.path()) {
                Ok((kind, text)) => slots[usize::from(*name - b'a')] = Some(Clip::new(text, kind)),
                Err(err) => warn(format!(
                    "Could not read register {}: {err}",
                    char::from(*name)
                )),
            }
        }
    }

    fn store(&self, slot: u8, clip: Option<&Clip>) -> io::Result<()> {
        if let Some(dir) = &self.directory {
            save_slot(
                dir,
                Register::Named(slot).name(),
                clip.map(|clip| (clip.kind(), clip.text())),
            )?;
        }
        Ok(())
    }

    pub(crate) fn save_edit(&mut self, slot: u8, clip: Option<Clip>) -> io::Result<()> {
        self.store(slot, clip.as_ref())?;
        self.slots[usize::from(slot)] = clip;
        Ok(())
    }

    pub(crate) fn set(&mut self, slot: u8, clip: Option<Clip>) -> io::Result<()> {
        self.slots[usize::from(slot)] = clip;
        self.store(slot, self.get(slot))
    }
}
