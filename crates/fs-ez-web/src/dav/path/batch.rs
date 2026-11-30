//! Plafonnement des collections de fichiers en sous-collections `batch NNNN`.

use std::time::Duration;

use dav_server::fs::FsError;
use fs_ez_app::App;
use fs_ez_core::{SavedView, Tag};
use fs_ez_store::{FileCursor, MAX_PAGE_SIZE};

use super::error::{fs_error, store_error};
use super::model::{SmartView, tag_names};
use super::page::{PageQuery, cursor_after};
use crate::dav::cache::TtlMap;

/// Politique unique du plafonnement, seuil prêt à devenir un réglage.
/// Un fichier réel `batch NNNN` est masqué à la racine plafonnée, joignable dans son lot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatchPolicy;

impl BatchPolicy {
    /// Enfants directs maximum avant découpage en lots.
    pub const THRESHOLD: usize = 2000;
    /// Largeur minimale du numéro de lot, augmentée si le nombre de lots la dépasse.
    pub const MIN_WIDTH: usize = 4;
    /// Préfixe réservé aux racines de collections plafonnées.
    pub const PREFIX: &'static str = "batch ";

    /// Nombre de lots si la collection dépasse le seuil, `None` sinon.
    pub fn batches(total: u64) -> Option<usize> {
        (total > Self::THRESHOLD as u64).then(|| (total as usize).div_ceil(Self::THRESHOLD))
    }
}

/// Nom canonique d'un lot, numérotation base 1 et zéro-padding.
pub fn batch_name(index: usize, batches: usize) -> String {
    let width = BatchPolicy::MIN_WIDTH.max(batches.to_string().len());
    format!("{}{index:0width$}", BatchPolicy::PREFIX)
}

/// Numéro d'un segment de lot, seulement pour la forme canonique du découpage courant.
pub fn parse_batch_name(name: &str, batches: usize) -> Option<usize> {
    let index = name
        .strip_prefix(BatchPolicy::PREFIX)?
        .parse::<usize>()
        .ok()?;
    (index > 0 && index <= batches && batch_name(index, batches) == name).then_some(index)
}

/// Origine d'un lot, seules les collections de fichiers à tri indexé sont plafonnées.
#[derive(Debug, Clone, PartialEq)]
pub enum BatchSource {
    Tags(Vec<Tag>),
    View(SavedView),
    SmartView(SmartView),
}

impl BatchSource {
    /// Requête de page du lot, même filtre et même tri que la collection d'origine.
    pub fn query(&self) -> PageQuery {
        match self {
            Self::Tags(tags) => PageQuery::Tags(tag_names(tags)),
            Self::View(view) => PageQuery::View(view.id),
            Self::SmartView(view) => PageQuery::Mode(view.mode()),
        }
    }
}

/// TTL très court de sécurité quand `data_version` et l'événement interne se taisent.
const BATCH_TTL: Duration = Duration::from_secs(5);
const BATCH_CACHE_MAX: usize = 256;

#[derive(Clone, Copy, Debug)]
struct CountEntry {
    total: u64,
    version: i64,
}

#[derive(Clone, Debug)]
struct AnchorEntry {
    version: i64,
    /// `starts[0]` = début du lot 1, `starts[i]` = clé après le lot i.
    starts: Vec<Option<FileCursor>>,
    /// Clé après la dernière page parcourue, reprise du parcours incrémental.
    cursor: Option<FileCursor>,
    /// Lignes déjà parcourues, indépendant de la largeur des pages.
    seen: usize,
    complete: bool,
}

impl AnchorEntry {
    fn new(version: i64) -> Self {
        Self {
            version,
            starts: vec![None],
            cursor: None,
            seen: 0,
            complete: false,
        }
    }
}

/// Comptages et ancres keyset des collections plafonnées, invalidés par version et par `clear`.
#[derive(Clone, Debug)]
pub struct BatchCache {
    counts: TtlMap<CountEntry>,
    anchors: TtlMap<AnchorEntry>,
}

impl Default for BatchCache {
    fn default() -> Self {
        Self {
            counts: TtlMap::new(BATCH_TTL, BATCH_CACHE_MAX),
            anchors: TtlMap::new(BATCH_TTL, BATCH_CACHE_MAX),
        }
    }
}

impl BatchCache {
    pub(crate) fn clear(&self) {
        self.counts.clear();
        self.anchors.clear();
    }

    /// Total de la collection, revalidé par `PRAGMA data_version` à chaque lecture.
    pub(crate) fn count(&self, app: &App, key: &str, source: &PageQuery) -> Result<u64, FsError> {
        let version = app.store.data_version().map_err(store_error)?;
        if let Some(entry) = self.counts.get(key)
            && entry.version == version
        {
            return Ok(entry.total);
        }
        let total = source.count(app).map_err(fs_error)?;
        self.counts
            .insert(key.to_string(), CountEntry { total, version });
        Ok(total)
    }

    /// Ancre keyset du lot `index`, parcours incrémental mis en cache par version.
    pub(crate) fn anchor(
        &self,
        app: &App,
        key: &str,
        source: &PageQuery,
        index: usize,
    ) -> Result<Option<FileCursor>, FsError> {
        let version = app.store.data_version().map_err(store_error)?;
        let mut entry = match self.anchors.get(key) {
            Some(entry) if entry.version == version => entry,
            _ => AnchorEntry::new(version),
        };
        while entry.starts.len() < index && !entry.complete {
            self.extend(app, source, &mut entry)?;
        }
        self.anchors.insert(key.to_string(), entry.clone());
        Ok(entry.starts.get(index.saturating_sub(1)).cloned().flatten())
    }

    /// Une page bornée par `MAX_PAGE_SIZE`, les ancres franchies sont conservées.
    fn extend(
        &self,
        app: &App,
        source: &PageQuery,
        entry: &mut AnchorEntry,
    ) -> Result<(), FsError> {
        let page = source
            .page(app, entry.cursor.clone(), 0, MAX_PAGE_SIZE)
            .map_err(fs_error)?;
        let Some(last) = page.items.last() else {
            entry.complete = true;
            return Ok(());
        };
        let sort = source.cursor_sort(page.sort);
        for item in &page.items {
            entry.seen += 1;
            if entry.seen.is_multiple_of(BatchPolicy::THRESHOLD) {
                entry.starts.push(Some(cursor_after(item, sort)));
            }
        }
        if page.next_offset.is_none() {
            entry.complete = true;
        } else {
            entry.cursor = Some(cursor_after(last, sort));
        }
        Ok(())
    }
}
