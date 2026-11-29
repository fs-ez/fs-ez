use fs_ez_app::{App, AppError, FileListMode};
use fs_ez_core::{FileWithTags, ViewId, VirtualFolderId};
use fs_ez_store::Page;

/// Requête de page du listing paginé DAV.
#[derive(Clone)]
pub enum PageQuery {
    Tags(Vec<String>),
    View(ViewId),
    Mode(FileListMode),
    /// Dossier virtuel, `None` pour la racine.
    Folder(Option<VirtualFolderId>),
}

impl PageQuery {
    pub fn page(
        &self,
        app: &App,
        offset: usize,
        limit: usize,
    ) -> Result<Page<FileWithTags>, AppError> {
        match self {
            Self::Tags(tags) => app.files_for_tags(tags, offset, limit),
            Self::View(id) => app.run_view(*id, offset, limit),
            Self::Mode(mode) => app.files_for_mode(*mode, offset, limit),
            Self::Folder(folder) => app.files_in_virtual_folder(*folder, offset, limit),
        }
    }
}
