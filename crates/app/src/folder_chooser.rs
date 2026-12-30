//! The folder the user chooses, in a window of the desktop's: what the
//! screens that ask for one share.

use std::path::PathBuf;
use std::rc::Rc;

/// What the folder chooser answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chosen {
    Folder(PathBuf),
    Cancelled,
    /// It could not be asked, or gave no folder (traced where it is known).
    Unavailable,
}

/// Asks the user for a folder, in a window of the title given; answers once.
pub type ChooseFolder = Rc<dyn Fn(String, Box<dyn FnOnce(Chosen)>)>;

/// The system's folder chooser: the desktop portal.
#[cfg(target_os = "linux")]
pub fn choose_folder(title: String, done: Box<dyn FnOnce(Chosen)>) {
    use crate::portal;

    let asked = async move {
        match portal::choose_folder(&title).await {
            Ok(folder) => {
                tracing::info!(folder = %folder.display(), "folder chosen");
                Chosen::Folder(folder)
            }
            Err(portal::Refusal::Cancelled) => {
                tracing::info!("folder chooser closed by the user");
                Chosen::Cancelled
            }
            Err(refusal) => {
                tracing::warn!(%refusal, "folder chooser gave no folder");
                Chosen::Unavailable
            }
        }
    };
    portal::answer(asked, done, Chosen::Unavailable);
}

/// Elsewhere, no portal yet: paths are typed.
#[cfg(not(target_os = "linux"))]
pub fn choose_folder(_title: String, done: Box<dyn FnOnce(Chosen)>) {
    tracing::warn!("no folder chooser on this system");
    done(Chosen::Unavailable);
}
