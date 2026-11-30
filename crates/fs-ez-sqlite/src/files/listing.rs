//! Listing et comptages de `FileStore`.

use super::tags::tags_for_files;
use super::util::{count, cutoff, escape_like};
use crate::convert::{FILE_COLUMNS, file_from_row};
use crate::query_sql;
use crate::store::SqliteStore;
use crate::store::{collect_rows, db};
use fs_ez_core::{FileRecord, FileWithTags, FilterExpr, SortDir, SortField};
use fs_ez_store::{CursorKey, FileCursor, FileListQuery, Page, StoreError, StoreResult};
use rusqlite::types::Value as SqlValue;
use rusqlite::{Connection, params_from_iter};

/// Prédicat partagé `untagged`, `f` = alias de `file`.
const UNTAGGED_SQL: &str = "NOT EXISTS (SELECT 1 FROM file_tag ft WHERE ft.file_id = f.id)";

/// Prédicat partagé `tagged_since`, `?` = date plancher.
const TAGGED_SINCE_SQL: &str =
    "EXISTS (SELECT 1 FROM file_tag ft WHERE ft.file_id = f.id AND ft.created_at >= ?)";

pub(super) fn list_files(
    store: &SqliteStore,
    query: &FileListQuery,
) -> StoreResult<Page<FileWithTags>> {
    query.validate()?;
    fs_ez_store::validate_page_limit(query.limit)?;
    store.with_conn(|conn| list_files_conn(conn, query))
}

pub(super) fn all_files(store: &SqliteStore) -> StoreResult<Vec<FileRecord>> {
    store.with_conn(|conn| {
        let sql = format!("SELECT {FILE_COLUMNS} FROM file f ORDER BY f.id");
        let mut statement = db(conn.prepare(&sql))?;
        collect_rows(&mut statement, [], file_from_row)
    })
}

pub(super) fn count_files(store: &SqliteStore) -> StoreResult<u64> {
    store.with_conn(|conn| count(conn, "SELECT COUNT(*) FROM file", []))
}

pub(super) fn count_untagged(store: &SqliteStore) -> StoreResult<u64> {
    let sql = format!("SELECT COUNT(*) FROM file f WHERE {UNTAGGED_SQL}");
    store.with_conn(|conn| count(conn, &sql, []))
}

pub(super) fn count_tagged_since(store: &SqliteStore, days: i64) -> StoreResult<u64> {
    let cutoff = cutoff(days);
    store.with_conn(|conn| {
        count(
            conn,
            "SELECT COUNT(DISTINCT file_id) FROM file_tag WHERE created_at >= ?1",
            [cutoff],
        )
    })
}

pub(super) fn count_matching(store: &SqliteStore, filter: &FilterExpr) -> StoreResult<u64> {
    let (subquery, values) = query_sql::filter_subquery(filter)?;
    let sql = format!("SELECT COUNT(*) FROM file f WHERE f.id IN ({subquery})");
    store.with_conn(|conn| count(conn, &sql, params_from_iter(values.iter())))
}

/// Même prédicat que `count_matching`, arrêt au premier fichier trouvé.
pub(super) fn exists_matching(store: &SqliteStore, filter: &FilterExpr) -> StoreResult<bool> {
    // Tag unique positif : l'index `file_tag(tag_id, file_id)` répond sans scanner `file`.
    if let FilterExpr::Tag {
        tag,
        negated: false,
    } = filter
        && let Ok((_, normalized)) = fs_ez_core::normalize_tag_name(tag)
    {
        let sql = "SELECT EXISTS(
            SELECT 1 FROM file_tag ft
            WHERE ft.tag_id = (SELECT id FROM tag WHERE name_norm = ?1)
        )";
        return store.with_conn(|conn| {
            let found: i64 = db(conn.query_row(sql, [normalized], |row| row.get(0)))?;
            Ok(found != 0)
        });
    }
    let (predicate, values) = query_sql::filter_predicate(filter)?;
    let sql = format!("SELECT EXISTS(SELECT 1 FROM file f WHERE {predicate})");
    store.with_conn(|conn| {
        let found: i64 =
            db(conn.query_row(&sql, params_from_iter(values.iter()), |row| row.get(0)))?;
        Ok(found != 0)
    })
}

/// Même prédicats que `list_files`, sans offset ni limite.
pub(super) fn count_files_query(store: &SqliteStore, query: &FileListQuery) -> StoreResult<u64> {
    query.validate()?;
    // Portée nue : un `COUNT(*)` sur l'index `folder_id` évite de parcourir `file`.
    if let Some(folder) = bare_folder_scope(query) {
        return store.with_conn(|conn| {
            count(
                conn,
                "SELECT COUNT(*) FROM virtual_folder_file WHERE folder_id = ?1",
                [folder],
            )
        });
    }
    let conditions = conditions(query)?;
    let sql = format!(
        "SELECT COUNT(*) FROM {}{}",
        from_clause(&conditions),
        conditions.where_sql
    );
    store.with_conn(|conn| count(conn, &sql, params_from_iter(conditions.values.iter())))
}

/// Portée dossier ou racine sans aucun autre filtre : seule cette forme autorise le comptage direct.
fn bare_folder_scope(query: &FileListQuery) -> Option<i64> {
    let folder = query
        .virtual_folder
        .map(|scope| scope.id().map_or(0, |folder| folder.0))?;
    let bare = !query.untagged
        && query.tagged_since_days.is_none()
        && query.modified_since_days.is_none()
        && query.filter.is_none()
        && query
            .text
            .as_deref()
            .is_none_or(|text| text.trim().is_empty());
    bare.then_some(folder)
}

pub(super) fn file_matches_filter(
    store: &SqliteStore,
    id: fs_ez_core::FileId,
    filter: &FilterExpr,
) -> StoreResult<bool> {
    let (predicate, values) = query_sql::filter_predicate(filter)?;
    let sql = format!("SELECT EXISTS(SELECT 1 FROM file f WHERE f.id = ? AND {predicate})");
    let values = std::iter::once(SqlValue::Integer(id.0)).chain(values);
    store.with_conn(|conn| {
        let found: i64 = db(conn.query_row(&sql, params_from_iter(values), |row| row.get(0)))?;
        Ok(found != 0)
    })
}

fn list_files_conn(conn: &Connection, query: &FileListQuery) -> StoreResult<Page<FileWithTags>> {
    let mut conditions = conditions(query)?;
    let from = from_clause(&conditions);
    // L'index `file_tag` rend l'ordre par `file_id` gratuit, la table `file` ne le prouve pas.
    let tag_drive = conditions.tag_drive.is_some();
    // L'index de membership suit `file_id`, `vf.file_id = f.id`, même ordre sans tri.
    let folder_drive = conditions.membership;
    // `recently tagged` trie sur une date calculée sans index, le curseur keyset ne s'applique pas.
    let cursor = query
        .after
        .as_ref()
        .filter(|_| query.tagged_since_days.is_none());
    let offset = match cursor {
        Some(cursor) => {
            let keyset = keyset_predicate(query, &conditions, cursor)?;
            conditions.where_sql = if conditions.where_sql.is_empty() {
                format!(" WHERE {}", keyset.sql)
            } else {
                format!("{} AND {}", conditions.where_sql, keyset.sql)
            };
            conditions.values.extend(keyset.values);
            0
        }
        None => {
            i64::try_from(query.offset).map_err(|_| StoreError::Invalid("offset".to_string()))?
        }
    };
    let mut values = conditions.values;
    let limit =
        i64::try_from(query.limit + 1).map_err(|_| StoreError::Invalid("limit".to_string()))?;
    values.push(SqlValue::Integer(limit));
    values.push(SqlValue::Integer(offset));
    let where_sql = &conditions.where_sql;
    let sql = format!(
        "SELECT {FILE_COLUMNS} FROM {from} {where_sql} ORDER BY {} LIMIT ? OFFSET ?",
        order_by(query, tag_drive, folder_drive)
    );
    let mut statement = db(conn.prepare(&sql))?;
    let mut files = collect_rows(
        &mut statement,
        params_from_iter(values.iter()),
        file_from_row,
    )?;
    let next_offset = if files.len() > query.limit {
        files.pop();
        Some(query.offset + query.limit)
    } else {
        None
    };
    let ids: Vec<_> = files.iter().map(|file| file.id).collect();
    let mut tags = tags_for_files(conn, &ids)?;
    let items = files
        .into_iter()
        .map(|file| FileWithTags {
            tags: tags.remove(&file.id).unwrap_or_default(),
            file,
        })
        .collect();
    Ok(Page { items, next_offset })
}

struct KeysetPredicate {
    sql: String,
    values: Vec<SqlValue>,
}

/// Prédicat keyset aligné sur `order_by`, le curseur reprend la dernière ligne rendue.
fn keyset_predicate(
    query: &FileListQuery,
    conditions: &Conditions,
    cursor: &FileCursor,
) -> StoreResult<KeysetPredicate> {
    // `recent files` impose `mtime DESC` quel que soit le tri des réglages.
    let (field, operator) = if query.modified_since_days.is_some() {
        (SortField::Mtime, "<")
    } else if query.sort.dir == SortDir::Asc {
        (query.sort.field, ">")
    } else {
        (query.sort.field, "<")
    };
    let id = SqlValue::Integer(cursor.id);
    let (sql, values) = match field {
        SortField::Id => {
            // Même expression que `order_by`, l'index de membership ou de tag porte l'ordre.
            let expr = if conditions.membership {
                "vf.file_id"
            } else if conditions.tag_drive.is_some() {
                "drive.file_id"
            } else {
                "f.id"
            };
            (
                format!("{expr} {operator} ?"),
                vec![SqlValue::Integer(cursor_integer(cursor)?)],
            )
        }
        SortField::Name => {
            let key = cursor_text(cursor)?;
            (
                format!(
                    "(f.name COLLATE BINARY {operator} ? OR (f.name COLLATE BINARY = ? AND f.id {operator} ?))"
                ),
                vec![SqlValue::Text(key.clone()), SqlValue::Text(key), id],
            )
        }
        SortField::Size => {
            let key = cursor_integer(cursor)?;
            (
                format!("(f.size {operator} ? OR (f.size = ? AND f.id {operator} ?))"),
                vec![SqlValue::Integer(key), SqlValue::Integer(key), id],
            )
        }
        SortField::Mtime => {
            let key = cursor_text(cursor)?;
            (
                format!("(f.mtime {operator} ? OR (f.mtime = ? AND f.id {operator} ?))"),
                vec![SqlValue::Text(key.clone()), SqlValue::Text(key), id],
            )
        }
    };
    Ok(KeysetPredicate { sql, values })
}

fn cursor_integer(cursor: &FileCursor) -> StoreResult<i64> {
    match &cursor.key {
        CursorKey::Integer(value) => Ok(*value),
        CursorKey::Text(_) => Err(StoreError::Invalid("cursor key type".to_string())),
    }
}

fn cursor_text(cursor: &FileCursor) -> StoreResult<String> {
    match &cursor.key {
        CursorKey::Text(value) => Ok(value.clone()),
        CursorKey::Integer(_) => Err(StoreError::Invalid("cursor key type".to_string())),
    }
}

struct Conditions {
    where_sql: String,
    values: Vec<SqlValue>,
    membership: bool,
    /// Tag unique positif, conduit le parcours par `file_tag` au lieu de scanner `file`.
    tag_drive: Option<String>,
}

fn conditions(query: &FileListQuery) -> StoreResult<Conditions> {
    let mut predicates: Vec<String> = Vec::new();
    let mut values: Vec<SqlValue> = Vec::new();
    let mut membership = false;
    let mut tag_drive = None;
    if query.untagged {
        predicates.push(UNTAGGED_SQL.to_string());
    }
    if let Some(days) = query.tagged_since_days {
        predicates.push(TAGGED_SINCE_SQL.to_string());
        values.push(SqlValue::Text(cutoff(days)));
    }
    if let Some(days) = query.modified_since_days {
        predicates.push("f.mtime >= ?".to_string());
        values.push(SqlValue::Text(cutoff(days)));
    }
    if let Some(scope) = query.virtual_folder {
        // Un membership par fichier : le join laisse SQLite partir de `folder_id`, racine = sentinelle 0.
        membership = true;
        predicates.push("vf.folder_id = ?".to_string());
        values.push(SqlValue::Integer(scope.id().map_or(0, |folder| folder.0)));
    }
    if let Some(filter) = &query.filter {
        // Un seul tag positif : l'index `file_tag(tag_id, file_id)` borne le parcours aux membres.
        if let FilterExpr::Tag {
            tag,
            negated: false,
        } = filter
            && let Ok((_, normalized)) = fs_ez_core::normalize_tag_name(tag)
        {
            tag_drive = Some(normalized);
        } else {
            let (predicate, filter_values) = query_sql::filter_predicate(filter)?;
            predicates.push(predicate);
            values.extend(filter_values);
        }
    }
    if let Some(normalized) = &tag_drive {
        predicates.push("drive.tag_id = (SELECT id FROM tag WHERE name_norm = ?)".to_string());
        values.push(SqlValue::Text(normalized.clone()));
    }
    if let Some(text) = &query.text
        && !text.is_empty()
    {
        // `lower` SQLite ne traite que l'ASCII, conforme a la recherche insensible a la casse ASCII.
        predicates.push("lower(f.name) LIKE lower(?) ESCAPE '\\'".to_string());
        values.push(SqlValue::Text(format!("%{}%", escape_like(text))));
    }
    let where_sql = if predicates.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", predicates.join(" AND "))
    };
    Ok(Conditions {
        where_sql,
        values,
        membership,
        tag_drive,
    })
}

/// Un membership unique par fichier garantit le join sans doublon.
fn from_clause(conditions: &Conditions) -> String {
    let mut from = String::from("file f");
    if conditions.membership {
        from.push_str(" JOIN virtual_folder_file vf ON vf.file_id = f.id");
    }
    if conditions.tag_drive.is_some() {
        from.push_str(" JOIN file_tag drive ON drive.file_id = f.id");
    }
    from
}

/// Les modes récents imposent leur ordre : date de tag ou date de fichier, plus récent d'abord.
fn order_by(query: &FileListQuery, tag_drive: bool, folder_drive: bool) -> String {
    if query.tagged_since_days.is_some() {
        return "COALESCE((SELECT MAX(ft.created_at) FROM file_tag ft WHERE ft.file_id = f.id), '') DESC, f.id DESC".to_string();
    }
    if query.modified_since_days.is_some() {
        return "f.mtime DESC, f.id DESC".to_string();
    }
    let sort = &query.sort;
    let direction = if sort.dir == SortDir::Asc {
        "ASC"
    } else {
        "DESC"
    };
    match sort.field {
        // `vf.file_id` suit l'index de membership, `vf.file_id = f.id` : ordre identique, aucun tri.
        SortField::Id if folder_drive => format!("vf.file_id {direction}"),
        // `drive.file_id` suit l'index `file_tag(tag_id, file_id)`, aucun tri temporaire.
        SortField::Id if tag_drive => format!("drive.file_id {direction}"),
        SortField::Id => format!("f.id {direction}"),
        SortField::Name => format!("f.name COLLATE BINARY {direction}, f.id {direction}"),
        SortField::Size => format!("f.size {direction}, f.id {direction}"),
        SortField::Mtime => format!("f.mtime {direction}, f.id {direction}"),
    }
}
