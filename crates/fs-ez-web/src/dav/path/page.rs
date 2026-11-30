use fs_ez_app::{App, AppError, FileListMode, FileListPage, FileListRequest};
use fs_ez_core::{
    FileWithTags, FilterExpr, Sort, SortDir, SortField, ViewId, VirtualFolderId,
    VirtualFolderScope, datetime::format_rfc3339_utc,
};
use fs_ez_store::{CursorKey, FileCursor};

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
    /// Requête normalisée, un seul endroit pour la page et le comptage.
    fn request(
        &self,
        cursor: Option<FileCursor>,
        offset: usize,
        limit: usize,
    ) -> Result<FileListRequest, AppError> {
        let mut request = FileListRequest::new(limit);
        match self {
            Self::Tags(tags) => {
                request.filter = Some(FilterExpr::all_tags(tags).ok_or_else(|| {
                    AppError::Invalid("at least one tag is required".to_string())
                })?);
                request.sort = Some(Sort {
                    field: SortField::Id,
                    dir: SortDir::Asc,
                });
            }
            Self::View(id) => request.view = Some(*id),
            Self::Mode(mode) => request.mode = *mode,
            Self::Folder(folder) => {
                request.virtual_folder =
                    Some(folder.map_or(VirtualFolderScope::Root, VirtualFolderScope::Folder));
            }
        }
        request.offset = offset;
        request.after = cursor;
        Ok(request)
    }

    pub fn page(
        &self,
        app: &App,
        cursor: Option<FileCursor>,
        offset: usize,
        limit: usize,
    ) -> Result<FileListPage, AppError> {
        app.list_files_page(&self.request(cursor, offset, limit)?)
    }

    /// Total de la collection, hors offset et limite.
    pub fn count(&self, app: &App) -> Result<u64, AppError> {
        app.count_files_page(&self.request(None, 0, 1)?)
    }

    /// `recently tagged` trie sur une date calculée, sans index de curseur.
    pub fn supports_cursor(&self) -> bool {
        !matches!(self, Self::Mode(FileListMode::Recent))
    }

    /// Tri réellement appliqué par le store, `recent files` force `mtime DESC`.
    pub fn cursor_sort(&self, sort: Sort) -> Sort {
        if matches!(self, Self::Mode(FileListMode::RecentFiles)) {
            Sort {
                field: SortField::Mtime,
                dir: SortDir::Desc,
            }
        } else {
            sort
        }
    }
}

/// Curseur repris de la dernière entrée rendue, clé alignée sur le tri effectif.
pub fn cursor_after(file: &FileWithTags, sort: Sort) -> FileCursor {
    let key = match sort.field {
        SortField::Id => CursorKey::Integer(file.file.id.0),
        SortField::Name => CursorKey::Text(file.file.name.clone()),
        SortField::Size => CursorKey::Integer(i64::try_from(file.file.size).unwrap_or(i64::MAX)),
        SortField::Mtime => CursorKey::Text(format_rfc3339_utc(file.file.mtime)),
    };
    FileCursor {
        key,
        id: file.file.id.0,
    }
}
