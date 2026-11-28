use super::*;

#[test]
fn aliases_resolve_to_canonical_commands() {
    assert_eq!(resolve_alias("ls"), "files");
    assert_eq!(resolve_alias("find"), "files");
    assert_eq!(resolve_alias("rm"), "delete");
    assert_eq!(resolve_alias("tag"), "tag");
}

#[test]
fn read_commands_use_read_only_access() {
    let read = [
        Command::Status,
        Command::Version,
        Command::Files {
            query: None,
            sort: Sort::default(),
            limit: 10,
            offset: 0,
            untagged: false,
            recent: false,
            print0: false,
        },
        Command::Tags,
        Command::ConfigList,
        Command::ConfigGet {
            key: "io.backup_days".to_string(),
        },
        Command::TokenList,
        Command::GroupList,
        Command::ViewList,
        Command::ViewRun {
            name: "v".to_string(),
            limit: 10,
            offset: 0,
            print0: false,
        },
        Command::ViewGroupList,
    ];
    for command in read {
        assert_eq!(command.access(), Access::ReadOnly, "{command:?}");
    }
}

#[test]
fn write_commands_use_write_access() {
    let write = [
        Command::Init,
        Command::Help(None),
        Command::Tag {
            tags: vec!["a".to_string()],
            paths: vec![PathBuf::from("x")],
            force: false,
        },
        Command::Untag {
            tags: vec!["a".to_string()],
            paths: vec![PathBuf::from("x")],
        },
        Command::Rename {
            old: "a".to_string(),
            new: "b".to_string(),
        },
        Command::Merge {
            sources: vec!["a".to_string()],
            target: "b".to_string(),
        },
        Command::Delete {
            names: vec!["a".to_string()],
        },
        Command::Repair,
        Command::ConfigSet {
            key: "io.backup_days".to_string(),
            value: "7".to_string(),
        },
        Command::Serve {
            host: None,
            port: None,
        },
        Command::GroupAdd {
            name: "g".to_string(),
            color: None,
        },
        Command::GroupRm {
            name: "g".to_string(),
        },
        Command::GroupAssign {
            group: "g".to_string(),
            tag: "a".to_string(),
        },
        Command::GroupMove {
            from: "g".to_string(),
            to: "h".to_string(),
            tag: "a".to_string(),
        },
        Command::ColorSet {
            tag: "a".to_string(),
            token: "blue".to_string(),
        },
        Command::ViewAdd {
            name: "v".to_string(),
            query: None,
            filter: None,
            icon: None,
            color: None,
            sort: Sort::default(),
            group: None,
        },
        Command::ViewRm {
            name: "v".to_string(),
        },
        Command::ViewGroupAdd {
            name: "g".to_string(),
            color: None,
        },
        Command::ViewGroupRm {
            name: "g".to_string(),
        },
        Command::ViewGroupAssign {
            group: "g".to_string(),
            view: "v".to_string(),
        },
        Command::ViewGroupMove {
            from: "g".to_string(),
            to: "h".to_string(),
            view: "v".to_string(),
        },
        Command::InboxScan,
        Command::TokenAdd {
            name: "t".to_string(),
            expires: None,
        },
        Command::TokenRevoke { id: ApiTokenId(1) },
        Command::UserReset { username: None },
    ];
    for command in write {
        assert_eq!(command.access(), Access::Write, "{command:?}");
    }
}
