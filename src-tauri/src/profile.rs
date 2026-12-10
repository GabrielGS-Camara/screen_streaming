//! Profile photo: one small square JPEG, cropped by the app (see
//! `src/js/profile.js`) and shown in a circle next to the user's name —
//! to the broadcaster in the viewer list, to viewers in "Assistindo a:" and
//! "Espectadores:".
//!
//! It's kept in a "perfil" folder inside the folder the app is installed in
//! (where `Screen Sharing.exe` is), as the user asked. Updates don't touch
//! it (the installer only replaces its own files); a real uninstall removes
//! it (nsis-hooks.nsh). When that folder can't be written (an install for
//! all users, under Program Files), it goes to the app's own data folder
//! instead.
//!
//! The same checks guard photos that arrive from other people through the
//! pairing relay: a JPEG, as a `data:` URL, under [`MAX_BYTES`].

use std::path::{Path, PathBuf};

use base64::Engine;

const FOLDER: &str = "perfil";
const FILE: &str = "foto.jpg";
const DATA_URL_PREFIX: &str = "data:image/jpeg;base64,";
/// The app saves 256×256 at 75–92 % JPEG quality (~15–45 KB); this leaves
/// room while keeping pairing messages small.
pub const MAX_BYTES: usize = 96 * 1024;

fn install_folder() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.join(FOLDER))
}

/// Where the photo can live, in order of preference.
fn folders(data_folder: &Path) -> Vec<PathBuf> {
    install_folder().into_iter().chain([data_folder.join(FOLDER)]).collect()
}

fn is_jpeg(bytes: &[u8]) -> bool {
    bytes.len() > 3 && bytes.len() <= MAX_BYTES && bytes[..3] == [0xFF, 0xD8, 0xFF]
}

fn to_data_url(bytes: &[u8]) -> String {
    format!("{DATA_URL_PREFIX}{}", base64::engine::general_purpose::STANDARD.encode(bytes))
}

fn from_data_url(data_url: &str) -> Option<Vec<u8>> {
    let encoded = data_url.strip_prefix(DATA_URL_PREFIX)?;
    if encoded.len() > MAX_BYTES * 4 / 3 + 4 {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(encoded).ok()?;
    is_jpeg(&bytes).then_some(bytes)
}

/// A photo received from someone else, if it's a valid one (anything else
/// is dropped: they're shown as their initials).
pub fn checked_data_url(data_url: &str) -> Option<String> {
    from_data_url(data_url).map(|_| data_url.to_owned())
}

/// The saved photo as a `data:` URL, or `None`.
pub fn load(data_folder: &Path) -> Option<String> {
    folders(data_folder)
        .into_iter()
        .filter_map(|dir| std::fs::read(dir.join(FILE)).ok())
        .find(|bytes| is_jpeg(bytes))
        .map(|bytes| to_data_url(&bytes))
}

/// Saves the photo (a JPEG `data:` URL made by the app).
pub fn save(data_url: &str, data_folder: &Path) -> Result<(), String> {
    let bytes = from_data_url(data_url).ok_or("imagem inválida")?;
    let mut last_error = String::new();
    let all = folders(data_folder);
    for (i, dir) in all.iter().enumerate() {
        let written = std::fs::create_dir_all(dir).and_then(|_| std::fs::write(dir.join(FILE), &bytes));
        match written {
            Ok(()) => {
                // A copy in a less preferred place would be stale now.
                for other in &all[i + 1..] {
                    let _ = std::fs::remove_file(other.join(FILE));
                }
                return Ok(());
            }
            Err(e) => last_error = e.to_string(),
        }
    }
    Err(format!("não foi possível salvar a foto: {last_error}"))
}

/// Removes the photo wherever it is.
pub fn remove(data_folder: &Path) -> Result<(), String> {
    for dir in folders(data_folder) {
        match std::fs::remove_file(dir.join(FILE)) {
            Ok(()) => {
                let _ = std::fs::remove_dir(&dir); // only if now empty
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("não foi possível remover a foto: {e}")),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TINY_JPEG: [u8; 6] = [0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];

    #[test]
    fn only_small_jpeg_data_urls_pass() {
        let good = to_data_url(&TINY_JPEG);
        assert_eq!(checked_data_url(&good).as_deref(), Some(good.as_str()));
        let png = format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(TINY_JPEG));
        assert_eq!(checked_data_url(&png), None);
        let not_jpeg = to_data_url(b"<svg onload=alert(1)>");
        assert_eq!(checked_data_url(&not_jpeg), None);
        let mut huge = TINY_JPEG.to_vec();
        huge.resize(MAX_BYTES + 1, 0);
        assert_eq!(checked_data_url(&to_data_url(&huge)), None);
        assert_eq!(checked_data_url("data:image/jpeg;base64,%%%"), None);
    }

    #[test]
    fn saves_loads_and_removes() {
        let dir = std::env::temp_dir().join(format!("ss-profile-test-{}", std::process::id()));
        let url = to_data_url(&TINY_JPEG);
        save(&url, &dir).unwrap();
        assert_eq!(load(&dir).as_deref(), Some(url.as_str()));
        remove(&dir).unwrap();
        assert_eq!(load(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
