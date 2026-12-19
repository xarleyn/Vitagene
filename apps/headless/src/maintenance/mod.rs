//! Offline store maintenance CLI (`worlds`, `checkpoints`, `verify`, `fsck`,
//! `gc`, `retention`, `backup`, `restore`, `quota`, `research`, `pin`, `tag`,
//! `export`, `import`, `migrate`). Keeps the legacy simulation flags
//! untouched; dispatch happens only when the first argument is a known
//! maintenance command.

mod common;
mod inspect;
mod leaderboard;
mod maintain;

pub(crate) use common::MaintenanceError;

const COMMANDS: [&str; 17] = [
    "worlds",
    "checkpoints",
    "verify",
    "fsck",
    "gc",
    "retention",
    "backup",
    "restore",
    "quota",
    "research",
    "leaderboard",
    "pin",
    "tag",
    "export",
    "import",
    "migrate",
    "help",
];

pub(crate) fn is_command(first: Option<&str>) -> bool {
    first.is_some_and(|name| COMMANDS.contains(&name))
}

pub(crate) fn run(args: Vec<String>) -> Result<u8, MaintenanceError> {
    let Some((command, rest)) = args.split_first() else {
        return Err(common::usage("missing maintenance command"));
    };
    let rest = rest.to_vec();
    match command.as_str() {
        "help" => match rest.first().map(String::as_str) {
            Some("worlds") => inspect::cmd_worlds(&["--help".to_owned()]),
            Some("checkpoints") => inspect::cmd_checkpoints(&["--help".to_owned()]),
            Some("verify") => inspect::cmd_verify(&["--help".to_owned()]),
            Some("fsck") => inspect::cmd_fsck(&["--help".to_owned()]),
            Some("gc") => maintain::cmd_gc(&["--help".to_owned()]),
            Some("retention") => maintain::cmd_retention(&["--help".to_owned()]),
            Some("backup") => maintain::cmd_backup(&["--help".to_owned()]),
            Some("restore") => maintain::cmd_restore(&["--help".to_owned()]),
            Some("quota") => maintain::cmd_quota(&["--help".to_owned()]),
            Some("research") => maintain::cmd_research(&["--help".to_owned()]),
            Some("leaderboard") => leaderboard::cmd_leaderboard(&["--help".to_owned()]),
            Some("pin") => maintain::cmd_pin(&["--help".to_owned()]),
            Some("tag") => maintain::cmd_tag(&["--help".to_owned()]),
            Some("export") => maintain::cmd_export(&["--help".to_owned()]),
            Some("import") => maintain::cmd_import(&["--help".to_owned()]),
            Some("migrate") => maintain::cmd_migrate(&["--help".to_owned()]),
            _ => {
                println!("{}", inspect::maintenance_help());
                Ok(0)
            }
        },
        "worlds" => inspect::cmd_worlds(&rest),
        "checkpoints" => inspect::cmd_checkpoints(&rest),
        "verify" => inspect::cmd_verify(&rest),
        "fsck" => inspect::cmd_fsck(&rest),
        "gc" => maintain::cmd_gc(&rest),
        "retention" => maintain::cmd_retention(&rest),
        "backup" => maintain::cmd_backup(&rest),
        "restore" => maintain::cmd_restore(&rest),
        "quota" => maintain::cmd_quota(&rest),
        "research" => maintain::cmd_research(&rest),
        "leaderboard" => leaderboard::cmd_leaderboard(&rest),
        "pin" => maintain::cmd_pin(&rest),
        "tag" => maintain::cmd_tag(&rest),
        "export" => maintain::cmd_export(&rest),
        "import" => maintain::cmd_import(&rest),
        "migrate" => maintain::cmd_migrate(&rest),
        other => Err(common::usage(format!("unknown command `{other}`"))),
    }
}
