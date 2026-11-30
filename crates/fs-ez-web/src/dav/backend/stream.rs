//! Flux paresseux des entrées DAV, pagination SQL de 500 éléments par collection.

use std::collections::VecDeque;
use std::sync::Arc;

use dav_server::fs::{DavDirEntry, FsError, FsStream};
use fs_ez_app::App;
use fs_ez_core::virtual_file_name;
use fs_ez_store::FileCursor;
use futures_util::{StreamExt, stream};

use super::PAGE_SIZE;
use super::meta::{Entry, FileMeta};
use crate::backend::blocking_join;
use crate::dav::logging;
use crate::dav::path::{self, PageQuery};

/// Point de départ d'une page : origine, ancre keyset ou repli offset.
pub(super) enum PageStart {
    /// Début de collection, curseur keyset si le tri le supporte.
    Origin,
    /// Début keyset, typiquement l'ancre d'un lot.
    After(FileCursor),
    /// Repli offset pour un tri calculé sans curseur.
    Offset(usize),
}

struct PageState {
    app: Arc<App>,
    source: PageQuery,
    cursor: Option<FileCursor>,
    offset: usize,
    /// Curseur keyset au lieu de l'offset, sauf pour les tris calculés comme `recently tagged`.
    cursor_mode: bool,
    /// Fenêtre bornée restante d'un lot, `None` pour la collection entière.
    remaining: Option<usize>,
    done: bool,
    buffer: VecDeque<Entry>,
}

pub(super) fn boxed_entries(entries: Vec<Entry>) -> FsStream<Box<dyn DavDirEntry>> {
    prepend_entries(entries, Box::pin(stream::empty()))
}

/// Une entrée virtuelle devant un flux paginé, pour mêler un dossier aux fichiers directs.
pub(super) fn chain_entry(
    entry: Entry,
    tail: FsStream<Box<dyn DavDirEntry>>,
) -> FsStream<Box<dyn DavDirEntry>> {
    prepend_entries(vec![entry], tail)
}

/// Plusieurs entrées virtuelles devant un flux paginé, ordre conservé.
pub(super) fn prepend_entries(
    entries: Vec<Entry>,
    tail: FsStream<Box<dyn DavDirEntry>>,
) -> FsStream<Box<dyn DavDirEntry>> {
    Box::pin(
        stream::iter(
            entries
                .into_iter()
                .map(|entry| Ok(Box::new(entry) as Box<dyn DavDirEntry>)),
        )
        .chain(tail),
    )
}

pub(super) fn page_stream(app: Arc<App>, source: PageQuery) -> FsStream<Box<dyn DavDirEntry>> {
    page_window(app, source, PageStart::Origin, None)
}

/// Fenêtre bornée d'une collection, utilisée par un lot.
pub(super) fn page_window(
    app: Arc<App>,
    source: PageQuery,
    start: PageStart,
    limit: Option<usize>,
) -> FsStream<Box<dyn DavDirEntry>> {
    let (cursor, offset, cursor_mode) = match start {
        PageStart::Origin => (None, 0, source.supports_cursor()),
        PageStart::After(cursor) => (Some(cursor), 0, true),
        PageStart::Offset(offset) => (None, offset, false),
    };
    Box::pin(stream::unfold(
        PageState {
            app,
            source,
            cursor,
            offset,
            cursor_mode,
            remaining: limit,
            done: false,
            buffer: VecDeque::new(),
        },
        |mut state| async move {
            loop {
                if let Some(entry) = state.buffer.pop_front() {
                    return Some((Ok(Box::new(entry) as Box<dyn DavDirEntry>), state));
                }
                if state.done {
                    return None;
                }
                let app = Arc::clone(&state.app);
                let source = state.source.clone();
                let cursor = state.cursor.clone();
                let offset = state.offset;
                let limit = state
                    .remaining
                    .map_or(PAGE_SIZE, |remaining| remaining.min(PAGE_SIZE));
                let page =
                    blocking_join(app, move |app| source.page(app, cursor, offset, limit)).await;
                match page {
                    Ok(Ok(page)) => {
                        let next_offset = page.next_offset;
                        match state.remaining {
                            Some(remaining) => {
                                let left = remaining.saturating_sub(page.items.len());
                                state.remaining = Some(left);
                                if let Some(next) = next_offset {
                                    if state.cursor_mode {
                                        match page.items.last() {
                                            Some(last) => {
                                                let sort = state.source.cursor_sort(page.sort);
                                                state.cursor = Some(path::cursor_after(last, sort));
                                            }
                                            None => state.done = true,
                                        }
                                    } else {
                                        state.offset = next;
                                    }
                                } else {
                                    state.done = true;
                                }
                                if left == 0 {
                                    state.done = true;
                                }
                            }
                            None => match next_offset {
                                Some(_) if state.cursor_mode => match page.items.last() {
                                    Some(last) => {
                                        let sort = state.source.cursor_sort(page.sort);
                                        state.cursor = Some(path::cursor_after(last, sort));
                                    }
                                    None => state.done = true,
                                },
                                Some(next) => state.offset = next,
                                None => state.done = true,
                            },
                        }
                        state.buffer.extend(page.items.iter().map(|item| Entry {
                            name: virtual_file_name(&item.file).into_bytes(),
                            meta: FileMeta::file(&item.file),
                        }));
                    }
                    Ok(Err(error)) => {
                        state.done = true;
                        return Some((Err(path::fs_error(error)), state));
                    }
                    Err(error) => {
                        state.done = true;
                        tracing::warn!(
                            target: logging::TARGET,
                            %error,
                            "dav read_dir page failed"
                        );
                        return Some((Err(FsError::GeneralFailure), state));
                    }
                }
            }
        },
    ))
}
