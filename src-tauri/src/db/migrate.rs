// Numbered migrations embedded at build time so the app is self-contained.

use anyhow::{Context, Result};
use rusqlite::Connection;

const MIGRATIONS: &[(i64, &str)] = &[
    (1, include_str!("../../migrations/001_init.sql")),
    (2, include_str!("../../migrations/002_blobs_created.sql")),
    (3, include_str!("../../migrations/003_search_index.sql")),
    (4, include_str!("../../migrations/004_turn_prompt_hourly.sql")),
    (5, include_str!("../../migrations/005_providers.sql")),
    (6, include_str!("../../migrations/006_v2_upgrades.sql")),
];

pub fn apply(conn: &Connection) -> Result<()> {
    // app_meta is created by 001 itself; detect and apply in order.
    conn.execute_batch(
        "create table if not exists _kiri_migrations (
             version integer primary key,
             applied_at text not null default (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
         );",
    )?;

    let applied: Vec<i64> = {
        let mut st = conn.prepare("select version from _kiri_migrations")?;
        let rows = st.query_map([], |r| r.get(0))?;
        rows.filter_map(|r| r.ok()).collect()
    };

    for (version, sql) in MIGRATIONS {
        if applied.contains(version) {
            continue;
        }
        if *version == 1 {
            // 001 owns app_meta; insert its own version row inside the batch.
            conn.execute_batch(sql)
                .with_context(|| format!("apply migration {version}"))?;
            conn.execute(
                "insert or ignore into _kiri_migrations (version) values (?1)",
                [version],
            )?;
            continue;
        }
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(sql)
            .with_context(|| format!("apply migration {version}"))?;
        tx.execute(
            "insert into _kiri_migrations (version) values (?1)",
            [version],
        )?;
        tx.commit()?;
    }

    // `app_meta` was created by 001 and never written, so `Db::meta()` — which
    // the About panel reads — always returned null. Stamp it once, after the
    // schema has settled, with the highest applied version.
    let applied_version: i64 = conn
        .query_row(
            "select coalesce(max(version), 0) from _kiri_migrations",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if applied_version > 0 {
        let stamped: Option<i64> = conn
            .query_row("select max(version) from app_meta", [], |r| r.get(0))
            .ok()
            .flatten();
        if stamped.unwrap_or(0) < applied_version {
            conn.execute(
                "insert into app_meta (version) values (?1)",
                [applied_version],
            )?;
        }
    }
    Ok(())
}

pub fn current(conn: &Connection) -> Result<i64> {
    let v: i64 = conn
        .query_row(
            "select coalesce(max(version), 0) from _kiri_migrations",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{history, projects, search, Db, Scope};

    #[test]
    fn v6_migration_adds_v2_tables_seq_id_and_session_rename_search() {
        let dir = std::env::temp_dir().join(format!("kiri-mig6-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("index.sqlite3")).unwrap();

        let version = db.read(&Scope::root(), |c| current(c)).unwrap();
        assert_eq!(version, 6);

        let tables: Vec<String> = db
            .read(&Scope::root(), |c| {
                let mut st = c.prepare(
                    "select name from sqlite_master where type = 'table' and name in (
                        'v2_project_configs', 'mcp_tool_policies', 'audit_logs'
                     ) order by name",
                )?;
                let rows = st.query_map([], |r| r.get(0))?;
                Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
            })
            .unwrap();
        assert_eq!(
            tables,
            vec!["audit_logs", "mcp_tool_policies", "v2_project_configs"]
        );

        let has_seq: bool = db
            .read(&Scope::root(), |c| {
                let mut st = c.prepare("pragma table_info(messages)")?;
                let mut rows = st.query_map([], |r| r.get::<_, String>(1))?;
                Ok(rows.any(|name| name.as_deref() == Ok("seq_id")))
            })
            .unwrap();
        assert!(has_seq, "messages.seq_id column must exist in v6");

        let proj = db
            .read(&Scope::root(), |c| {
                Ok(projects::open_project(c, "C:/kiri-mig6-proj", "mig6")?)
            })
            .unwrap();
        let scope = Scope::write_all(Scope::read(proj.id.clone()));
        db.write(&scope, |tx| {
            history::upsert_session(
                tx,
                &proj.id,
                None,
                "sess-mig6",
                Some("Initial"),
                "claude-opus-5-5",
                None,
                "default",
                "t.jsonl",
                None,
                None,
            )?;
            history::rename_session(tx, &scope, "sess-mig6", "Production Auth Refactor")?;
            Ok(())
        })
        .unwrap();

        let hits = db
            .read(&Scope::read(proj.id.clone()), |c| {
                Ok(search::search(c, &proj.id, "Auth", 10)?)
            })
            .unwrap();
        assert!(
            hits.iter().any(|h| h.session_id == "sess-mig6"
                && h.session_title.as_deref() == Some("Production Auth Refactor")),
            "search must match renamed session titles: {hits:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
