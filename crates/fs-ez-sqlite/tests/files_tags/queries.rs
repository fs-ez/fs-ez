use super::*;

#[test]
fn offset_pagination_covers_all_sorts_without_loss() {
    let store = store();
    let day1 = datetime!(2026-01-01 00:00 UTC);
    let day2 = datetime!(2026-01-02 00:00 UTC);
    let day3 = datetime!(2026-01-03 00:00 UTC);
    insert(&store, "/x/a", None, 30, day1);
    insert(&store, "/x/b", None, 10, day2);
    insert(&store, "/y/b", None, 20, day2);
    insert(&store, "/x/c", None, 10, day3);
    insert(&store, "/x/d", None, 40, day1);

    let cases = [
        (SortField::Id, SortDir::Asc, vec![1, 2, 3, 4, 5]),
        (SortField::Id, SortDir::Desc, vec![5, 4, 3, 2, 1]),
        (SortField::Name, SortDir::Asc, vec![1, 2, 3, 4, 5]),
        (SortField::Name, SortDir::Desc, vec![5, 4, 3, 2, 1]),
        (SortField::Size, SortDir::Asc, vec![2, 4, 3, 1, 5]),
        (SortField::Size, SortDir::Desc, vec![5, 1, 3, 4, 2]),
        (SortField::Mtime, SortDir::Asc, vec![1, 5, 2, 3, 4]),
        (SortField::Mtime, SortDir::Desc, vec![4, 3, 2, 5, 1]),
    ];
    for (field, dir, expected) in cases {
        let ids = collect_ids(&store, sort(field, dir));
        assert_eq!(ids, expected, "{field:?} {dir:?}");
        assert_eq!(ids.iter().copied().collect::<HashSet<_>>().len(), 5);
    }
}

#[test]
fn offset_windows_are_contiguous_and_count_ignores_pagination() {
    let store = store();
    let at = datetime!(2026-01-01 00:00 UTC);
    for index in 1..=5 {
        insert(&store, &format!("/f-{index}"), None, index, at);
    }
    let ids = |page: &fs_ez_store::Page<fs_ez_core::FileWithTags>| {
        page.items
            .iter()
            .map(|item| item.file.id.0)
            .collect::<Vec<_>>()
    };
    let base = query(sort(SortField::Id, SortDir::Asc), 0, 2);
    let first = store.list_files(&base).expect("premiere page");
    assert_eq!(ids(&first), vec![1, 2]);
    assert_eq!(first.next_offset, Some(2));

    let second = store
        .list_files(&FileListQuery {
            offset: 2,
            ..base.clone()
        })
        .expect("deuxieme page");
    assert_eq!(ids(&second), vec![3, 4]);
    assert_eq!(second.next_offset, Some(4));

    let third = store
        .list_files(&FileListQuery {
            offset: 4,
            ..base.clone()
        })
        .expect("derniere page");
    assert_eq!(ids(&third), vec![5]);
    assert_eq!(third.next_offset, None);

    assert_eq!(store.count_files_query(&base).expect("compte"), 5);
    let filtered = FileListQuery {
        text: Some("f-3".to_string()),
        ..base
    };
    assert_eq!(
        store.count_files_query(&filtered).expect("compte filtre"),
        1
    );
    let filtered_page = store
        .list_files(&FileListQuery {
            offset: 1,
            ..filtered
        })
        .expect("page filtree");
    assert!(filtered_page.items.is_empty());
}

#[test]
fn keyset_cursor_covers_all_sorts_without_loss() {
    let store = store();
    let day1 = datetime!(2026-01-01 00:00 UTC);
    let day2 = datetime!(2026-01-02 00:00 UTC);
    let day3 = datetime!(2026-01-03 00:00 UTC);
    insert(&store, "/x/a", None, 30, day1);
    insert(&store, "/x/b", None, 10, day2);
    insert(&store, "/y/b", None, 20, day2);
    insert(&store, "/x/c", None, 10, day3);
    insert(&store, "/x/d", None, 40, day1);

    let cases = [
        (SortField::Id, SortDir::Asc, vec![1, 2, 3, 4, 5]),
        (SortField::Id, SortDir::Desc, vec![5, 4, 3, 2, 1]),
        (SortField::Name, SortDir::Asc, vec![1, 2, 3, 4, 5]),
        (SortField::Name, SortDir::Desc, vec![5, 4, 3, 2, 1]),
        (SortField::Size, SortDir::Asc, vec![2, 4, 3, 1, 5]),
        (SortField::Size, SortDir::Desc, vec![5, 1, 3, 4, 2]),
        (SortField::Mtime, SortDir::Asc, vec![1, 5, 2, 3, 4]),
        (SortField::Mtime, SortDir::Desc, vec![4, 3, 2, 5, 1]),
    ];
    for (field, dir, expected) in cases {
        let order = sort(field, dir);
        let mut ids = Vec::new();
        let mut cursor = None;
        loop {
            let page = store
                .list_files(&FileListQuery {
                    after: cursor,
                    ..query(order, 0, 2)
                })
                .expect("page curseur");
            ids.extend(page.items.iter().map(|item| item.file.id.0));
            match (page.next_offset, page.items.last()) {
                (Some(_), Some(last)) => {
                    let key = match field {
                        SortField::Id => CursorKey::Integer(last.file.id.0),
                        SortField::Name => CursorKey::Text(last.file.name.clone()),
                        SortField::Size => {
                            CursorKey::Integer(i64::try_from(last.file.size).expect("taille"))
                        }
                        SortField::Mtime => CursorKey::Text(
                            fs_ez_core::datetime::format_rfc3339_utc(last.file.mtime),
                        ),
                    };
                    cursor = Some(FileCursor {
                        key,
                        id: last.file.id.0,
                    });
                }
                _ => break,
            }
        }
        assert_eq!(ids, expected, "{field:?} {dir:?}");
    }
}

#[test]
fn keyset_follows_recent_files_mtime_order() {
    let store = store();
    let now = OffsetDateTime::now_utc();
    insert(&store, "/a", None, 0, now - Duration::days(3));
    insert(&store, "/b", None, 0, now);
    insert(&store, "/c", None, 0, now - Duration::days(1));
    insert(&store, "/d", None, 0, now - Duration::days(2));

    let mut ids = Vec::new();
    let mut cursor = None;
    loop {
        let page = store
            .list_files(&FileListQuery {
                modified_since_days: Some(7),
                after: cursor,
                ..query(sort(SortField::Name, SortDir::Asc), 0, 2)
            })
            .expect("page recente");
        ids.extend(page.items.iter().map(|item| item.file.id.0));
        match (page.next_offset, page.items.last()) {
            (Some(_), Some(last)) => {
                cursor = Some(FileCursor {
                    key: CursorKey::Text(fs_ez_core::datetime::format_rfc3339_utc(last.file.mtime)),
                    id: last.file.id.0,
                });
            }
            _ => break,
        }
    }
    assert_eq!(ids, vec![2, 3, 4, 1]);
}

#[test]
fn untagged_and_tagged_since_filter_queries() {
    let store = store();
    let now = OffsetDateTime::now_utc();
    let old = now - Duration::days(30);
    let first = insert(&store, "/a", None, 0, now);
    let second = insert(&store, "/b", None, 0, now);
    insert(&store, "/c", None, 0, now);
    let tag = tag(&store, "recent");
    store.apply_tag(first, tag, true, now).expect("recent");
    store.apply_tag(second, tag, true, old).expect("ancien");

    assert_eq!(store.count_untagged().expect("sans tag"), 1);
    let untagged = store
        .list_files(&FileListQuery {
            untagged: true,
            ..query(sort(SortField::Id, SortDir::Asc), 0, 10)
        })
        .expect("liste sans tag");
    assert_eq!(untagged.items.len(), 1);
    assert_eq!(untagged.items[0].file.path, PathBuf::from("/c"));

    assert_eq!(store.count_tagged_since(7).expect("recent"), 1);
    let recent = store
        .list_files(&FileListQuery {
            tagged_since_days: Some(7),
            ..query(sort(SortField::Id, SortDir::Asc), 0, 10)
        })
        .expect("liste recente");
    assert_eq!(recent.items.len(), 1);
    assert_eq!(recent.items[0].file.id, first);

    assert!(matches!(
        store.list_files(&FileListQuery {
            untagged: true,
            tagged_since_days: Some(7),
            ..query(sort(SortField::Id, SortDir::Asc), 0, 10)
        }),
        Err(StoreError::Invalid(_))
    ));
    assert!(matches!(
        store.list_files(&query(sort(SortField::Id, SortDir::Asc), 0, 0)),
        Err(StoreError::Invalid(_))
    ));
    assert!(matches!(
        store.list_files(&query(sort(SortField::Id, SortDir::Asc), 0, 501)),
        Err(StoreError::Invalid(_))
    ));
}

#[test]
fn recent_lists_most_recently_tagged_first() {
    let store = store();
    let now = OffsetDateTime::now_utc();
    let old = now - Duration::days(2);
    let middle = now - Duration::days(1);
    let first = insert(&store, "/a", None, 0, now);
    let second = insert(&store, "/b", None, 0, now);
    let third = insert(&store, "/c", None, 0, now);
    let tag = tag(&store, "recent-order");
    for (file, at) in [(first, old), (second, now), (third, middle)] {
        store.apply_tag(file, tag, true, at).expect("tag");
    }

    let recent = store
        .list_files(&FileListQuery {
            tagged_since_days: Some(7),
            ..query(sort(SortField::Id, SortDir::Asc), 0, 10)
        })
        .expect("liste recente");
    assert_eq!(
        recent
            .items
            .iter()
            .map(|item| item.file.id)
            .collect::<Vec<_>>(),
        vec![second, third, first]
    );
}

#[test]
fn recent_files_filter_uses_mtime_and_lists_newest_first() {
    let store = store();
    let now = OffsetDateTime::now_utc();
    let first = insert(&store, "/old", None, 0, now - Duration::days(30));
    let second = insert(&store, "/new", None, 0, now);
    let third = insert(&store, "/middle", None, 0, now - Duration::days(1));

    let recent = store
        .list_files(&FileListQuery {
            modified_since_days: Some(7),
            ..query(sort(SortField::Id, SortDir::Asc), 0, 10)
        })
        .expect("fichiers recents");
    assert_eq!(
        recent
            .items
            .iter()
            .map(|item| item.file.id)
            .collect::<Vec<_>>(),
        vec![second, third]
    );
    assert_eq!(
        store
            .count_files_query(&FileListQuery {
                modified_since_days: Some(7),
                ..query(sort(SortField::Id, SortDir::Asc), 0, 10)
            })
            .expect("compte"),
        2
    );
    assert!(!recent.items.iter().any(|item| item.file.id == first));
}

#[test]
fn text_search_is_case_insensitive_and_escapes_wildcards() {
    let store = store();
    let at = datetime!(2026-01-01 00:00 UTC);
    insert(&store, "/data/Rapport-annuel.txt", None, 1, at);
    insert(&store, "/data/100%-couvert.txt", None, 1, at);
    insert(&store, "/data/a_b.txt", None, 1, at);
    insert(&store, "/data/ab.txt", None, 1, at);
    insert(&store, "/data/back\\slash.txt", None, 1, at);

    let search = |text: &str| {
        store
            .list_files(&FileListQuery {
                text: Some(text.to_string()),
                ..query(sort(SortField::Name, SortDir::Asc), 0, 10)
            })
            .expect("recherche")
            .items
            .into_iter()
            .map(|item| item.file.name)
            .collect::<Vec<_>>()
    };

    assert_eq!(search("RAPPORT"), vec!["Rapport-annuel.txt"]);
    assert_eq!(search("%"), vec!["100%-couvert.txt"]);
    assert_eq!(search("_"), vec!["a_b.txt"]);
    assert_eq!(search("\\"), vec!["back\\slash.txt"]);
    assert_eq!(search("ab"), vec!["ab.txt"]);
}

#[test]
fn single_tag_listing_drives_from_membership() {
    let store = store();
    let at = datetime!(2026-01-01 00:00 UTC);
    let first = insert(&store, "/x/b", None, 10, at);
    let second = insert(&store, "/x/a", None, 20, at);
    insert(&store, "/x/c", None, 30, at);
    let alpha = tag(&store, "alpha");
    store
        .apply_tag(first, alpha, true, at)
        .expect("alpha premier");
    store
        .apply_tag(second, alpha, true, at)
        .expect("alpha second");
    let filter = || FilterExpr::all_tags(&["alpha".to_string()]).expect("filtre alpha");

    let by_id = list_query(Some(filter()), sort(SortField::Id, SortDir::Asc), 0, 10);
    let page = store.list_files(&by_id).expect("page par identifiant");
    let ids: Vec<i64> = page.items.iter().map(|item| item.file.id.0).collect();
    assert_eq!(ids, vec![first.0, second.0]);
    assert_eq!(store.count_files_query(&by_id).expect("compte"), 2);

    let by_name = list_query(Some(filter()), sort(SortField::Name, SortDir::Asc), 0, 10);
    let page = store.list_files(&by_name).expect("page par nom");
    let ids: Vec<i64> = page.items.iter().map(|item| item.file.id.0).collect();
    assert_eq!(ids, vec![second.0, first.0]);

    let window = list_query(Some(filter()), sort(SortField::Id, SortDir::Asc), 1, 1);
    let page = store.list_files(&window).expect("fenetre");
    let ids: Vec<i64> = page.items.iter().map(|item| item.file.id.0).collect();
    assert_eq!(ids, vec![second.0]);

    let missing = list_query(
        Some(FilterExpr::all_tags(&["absente".to_string()]).expect("filtre absent")),
        sort(SortField::Id, SortDir::Asc),
        0,
        10,
    );
    assert!(
        store
            .list_files(&missing)
            .expect("page vide")
            .items
            .is_empty()
    );
    assert_eq!(store.count_files_query(&missing).expect("compte vide"), 0);
}

/// Parcourt une requête par curseur keyset et rend les identifiants dans l'ordre.
fn keyset_ids(store: &SqliteStore, base: &FileListQuery, field: SortField) -> Vec<i64> {
    let mut ids = Vec::new();
    let mut cursor = None;
    loop {
        let page = store
            .list_files(&FileListQuery {
                after: cursor,
                ..base.clone()
            })
            .expect("page curseur");
        ids.extend(page.items.iter().map(|item| item.file.id.0));
        match (page.next_offset, page.items.last()) {
            (Some(_), Some(last)) => {
                let key = match field {
                    SortField::Id => CursorKey::Integer(last.file.id.0),
                    SortField::Name => CursorKey::Text(last.file.name.clone()),
                    SortField::Size => {
                        CursorKey::Integer(i64::try_from(last.file.size).expect("taille"))
                    }
                    SortField::Mtime => {
                        CursorKey::Text(fs_ez_core::datetime::format_rfc3339_utc(last.file.mtime))
                    }
                };
                cursor = Some(FileCursor {
                    key,
                    id: last.file.id.0,
                });
            }
            _ => return ids,
        }
    }
}

#[test]
fn keyset_follows_folder_and_tag_drives() {
    let store = store();
    let day = datetime!(2026-02-01 00:00 UTC);
    let folder = store
        .create_virtual_folder(None, "Dossier")
        .expect("dossier");
    let first = insert(&store, "/a", None, 10, day);
    let second = insert(&store, "/b", None, 20, day);
    let third = insert(&store, "/c", None, 30, day);
    let fourth = insert(&store, "/d", None, 40, day);
    // Ordre de rattachement volontairement mélangé : l'index de membership porte l'ordre.
    store
        .attach_files_to_folder(&[first, third, second], Some(folder.id))
        .expect("rattachement");

    let scope = |sort| FileListQuery {
        virtual_folder: Some(VirtualFolderScope::Folder(folder.id)),
        ..query(sort, 0, 1)
    };
    let by_id = keyset_ids(
        &store,
        &scope(sort(SortField::Id, SortDir::Asc)),
        SortField::Id,
    );
    assert_eq!(by_id, vec![first.0, second.0, third.0]);
    let by_id_desc = keyset_ids(
        &store,
        &scope(sort(SortField::Id, SortDir::Desc)),
        SortField::Id,
    );
    assert_eq!(by_id_desc, vec![third.0, second.0, first.0]);
    let by_name = keyset_ids(
        &store,
        &scope(sort(SortField::Name, SortDir::Asc)),
        SortField::Name,
    );
    assert_eq!(by_name, vec![first.0, second.0, third.0]);

    let drive_tag = tag(&store, "drive");
    store
        .apply_tag(second, drive_tag, true, day)
        .expect("tag b");
    store
        .apply_tag(fourth, drive_tag, true, day)
        .expect("tag d");
    let drive = list_query(
        Some(FilterExpr::Tag {
            tag: "drive".to_string(),
            negated: false,
        }),
        sort(SortField::Id, SortDir::Desc),
        0,
        1,
    );
    assert_eq!(
        keyset_ids(&store, &drive, SortField::Id),
        vec![fourth.0, second.0]
    );
}

#[test]
fn cursor_is_ignored_for_recently_tagged_offset_pagination() {
    let store = store();
    let now = OffsetDateTime::now_utc();
    let first = insert(&store, "/a", None, 0, now - Duration::days(3));
    let second = insert(&store, "/b", None, 0, now);
    let third = insert(&store, "/c", None, 0, now - Duration::days(1));
    let recent = tag(&store, "recent-cursor");
    for (file, at) in [
        (first, now - Duration::days(3)),
        (second, now),
        (third, now - Duration::days(1)),
    ] {
        store.apply_tag(file, recent, true, at).expect("tag");
    }

    let base = FileListQuery {
        tagged_since_days: Some(7),
        // Curseur incongru : `recently tagged` retombe sur l'offset.
        after: Some(FileCursor {
            key: CursorKey::Integer(first.0),
            id: first.0,
        }),
        ..query(sort(SortField::Name, SortDir::Asc), 0, 2)
    };
    let page = store.list_files(&base).expect("page recente");
    assert_eq!(
        page.items
            .iter()
            .map(|item| item.file.id)
            .collect::<Vec<_>>(),
        vec![second, third]
    );
    let next = store
        .list_files(&FileListQuery { offset: 2, ..base })
        .expect("suite recente");
    assert_eq!(
        next.items
            .iter()
            .map(|item| item.file.id)
            .collect::<Vec<_>>(),
        vec![first]
    );
}
