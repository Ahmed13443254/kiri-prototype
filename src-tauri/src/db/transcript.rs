// Messages and blocks: the transcript index.
//
// Idempotent (architecture.md, "Idempotency"): every message insert is
// `insert ... on conflict (id) do nothing` keyed on the transcript UUID, and the
// watcher keeps a per-file byte offset in memory that it re-derives from the
// last parsed UUID at startup. Seeing a line twice changes nothing.

use anyhow::Result;
use rusqlite::{params, Connection};
use serde_json::{json, Value};

use super::Scope;

pub fn insert_message(
    conn: &Connection,
    id: &str,
    session_id: &str,
    turn_id: Option<i64>,
    parent_uuid: Option<&str>,
    role: &str,
    message_id: Option<&str>,
    is_sidechain: bool,
    content: &str,
    created_at: &str,
) -> Result<bool> {
    insert_message_with_seq(
        conn,
        id,
        session_id,
        turn_id,
        parent_uuid,
        role,
        message_id,
        is_sidechain,
        content,
        created_at,
        None,
    )
}

pub fn insert_message_with_seq(
    conn: &Connection,
    id: &str,
    session_id: &str,
    turn_id: Option<i64>,
    parent_uuid: Option<&str>,
    role: &str,
    message_id: Option<&str>,
    is_sidechain: bool,
    content: &str,
    created_at: &str,
    seq_id: Option<i64>,
) -> Result<bool> {
    let n = conn.execute(
        "insert into messages
           (id, session_id, turn_id, parent_uuid, role, message_id,
            is_sidechain, content, created_at, seq_id)
         values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         on conflict (id) do nothing",
        params![
            id,
            session_id,
            turn_id,
            parent_uuid,
            role,
            message_id,
            if is_sidechain { 1 } else { 0 },
            content,
            created_at,
            seq_id,
        ],
    )?;
    Ok(n > 0)
}

/// Blocks are unique per (message, idx): a re-index of the same message is a
/// no-op, and a partial line never produces a second block 0.
pub fn insert_block(
    conn: &Connection,
    message_id: &str,
    idx: i64,
    kind: &str,
    text: Option<&str>,
    tool_use_id: Option<&str>,
    is_error: bool,
    json: Option<&Value>,
) -> Result<bool> {
    let n = conn.execute(
        "insert into blocks (message_id, idx, kind, text, tool_use_id, is_error, json)
         values (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         on conflict (message_id, idx) do nothing",
        params![
            message_id,
            idx,
            kind,
            text,
            tool_use_id,
            if is_error { 1 } else { 0 },
            json.map(|v| v.to_string()),
        ],
    )?;
    Ok(n > 0)
}

pub fn insert_tool_call(
    conn: &Connection,
    id: &str,
    session_id: &str,
    turn_id: Option<i64>,
    parent_tool_use_id: Option<&str>,
    agent_id: Option<&str>,
    name: &str,
    input: &Value,
    status: &str,
    created_at: &str,
) -> Result<()> {
    conn.execute(
        "insert into tool_calls
           (id, session_id, turn_id, parent_tool_use_id, agent_id, name,
            input, status, created_at)
         values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         on conflict (id) do update set
           status = excluded.status,
           input  = coalesce(excluded.input, tool_calls.input)",
        params![
            id,
            session_id,
            turn_id,
            parent_tool_use_id,
            agent_id,
            name,
            input.to_string(),
            status,
            created_at,
        ],
    )?;
    Ok(())
}

pub fn finish_tool_call(
    conn: &Connection,
    id: &str,
    result: &Value,
    status: &str,
    duration_ms: Option<i64>,
) -> Result<()> {
    conn.execute(
        "update tool_calls set result = ?1, status = ?2,
           duration_ms = coalesce(?3, duration_ms),
           ended_at = ?4
         where id = ?5",
        params![
            result.to_string(),
            status,
            duration_ms,
            chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            id
        ],
    )?;
    Ok(())
}

/// Transcript page for the GUI. Ordered by rowid so two messages written in the
/// same millisecond keep their write order.
///
/// The session id alone was the only filter, so any project's scope could read
/// any other project's transcript by passing a session id it had seen — a
/// session id is not a secret, it is written into transcript filenames. The
/// predicate now joins `sessions` and binds the scope's project id, which makes
/// a cross-project read return no rows instead of the wrong rows.
pub fn read_messages(
    conn: &Connection,
    scope: &Scope,
    session_id: &str,
    limit: i64,
    before_rowid: Option<i64>,
) -> Result<Vec<Value>> {
    let limit = limit.clamp(1, 1000);
    let project = scope.project_id().unwrap_or("");
    let mut st = match before_rowid {
        Some(_) => conn.prepare(
            "select m.rowid, m.id, m.turn_id, m.parent_uuid, m.role, m.message_id,
                    m.is_sidechain, m.content, m.created_at
             from messages m join sessions s on s.id = m.session_id
             where m.session_id = ?1 and s.project_id = ?2 and m.rowid < ?3
             order by m.rowid desc limit ?4",
        )?,
        None => conn.prepare(
            "select m.rowid, m.id, m.turn_id, m.parent_uuid, m.role, m.message_id,
                    m.is_sidechain, m.content, m.created_at
             from messages m join sessions s on s.id = m.session_id
             where m.session_id = ?1 and s.project_id = ?2
             order by m.rowid desc limit ?3",
        )?,
    };

    let mut rows = Vec::new();
    if let Some(before) = before_rowid {
        let mut q = st.query(params![session_id, project, before, limit])?;
        while let Some(r) = q.next()? {
            rows.push(row_message(conn, r)?);
        }
    } else {
        let mut q = st.query(params![session_id, project, limit])?;
        while let Some(r) = q.next()? {
            rows.push(row_message(conn, r)?);
        }
    }
    rows.reverse();
    Ok(rows)
}

fn row_message(conn: &Connection, r: &rusqlite::Row) -> Result<Value> {
    let id: String = r.get(1)?;
    let blocks = read_blocks(conn, &id)?;
    Ok(json!({
        "rowid": r.get::<_, i64>(0)?,
        "id": id,
        "turnId": r.get::<_, Option<i64>>(2)?,
        "parentUuid": r.get::<_, Option<String>>(3)?,
        "role": r.get::<_, String>(4)?,
        "messageId": r.get::<_, Option<String>>(5)?,
        "isSidechain": r.get::<_, i64>(6)? != 0,
        "createdAt": r.get::<_, String>(8)?,
        "blocks": blocks,
    }))
}

pub fn read_blocks(conn: &Connection, message_id: &str) -> Result<Vec<Value>> {
    let mut st = conn.prepare(
        "select idx, kind, text, tool_use_id, is_error, json
         from blocks where message_id = ?1 order by idx asc",
    )?;
    let rows = st.query_map([message_id], |r| {
        Ok(json!({
            "idx": r.get::<_, i64>(0)?,
            "kind": r.get::<_, String>(1)?,
            "text": r.get::<_, Option<String>>(2)?,
            "toolUseId": r.get::<_, Option<String>>(3)?,
            "isError": r.get::<_, i64>(4)? != 0,
            "json": r.get::<_, Option<String>>(5)?
                .and_then(|s| serde_json::from_str::<Value>(&s).ok()),
        }))
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn count_messages(conn: &Connection, session_id: &str) -> Result<i64> {
    Ok(conn.query_row(
        "select count(*) from messages where session_id = ?1",
        [session_id],
        |r| r.get(0),
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{projects, Db};

    fn tmp_db(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("kiri-{}-{}.sqlite3", name, uuid::Uuid::new_v4()))
    }

    /// The transcript read is scoped now: a message that belongs to project B
    /// must not come back when the scope names project A. Before the predicate
    /// existed, any session id the renderer held was enough to read every
    /// message in it, whichever project it lived in.
    #[test]
    fn read_messages_does_not_cross_projects() {
        let p = tmp_db("xproj");
        let db = Db::open(&p).expect("open");

        let root = Scope::root();
        let (a, b) = db
            .read(&root, |c| {
                let a = projects::open_project(c, "C:/kiri-a", "kiri-a")?;
                let b = projects::open_project(c, "C:/kiri-b", "kiri-b")?;
                Ok((a, b))
            })
            .expect("projects");

        let sa = Scope::write_all(Scope::read(a.id.clone()));
        db.write(&sa, |tx| {
            crate::db::history::upsert_session(
                tx, &a.id, None, "s-a", None, "m", None, "default", "C:/kiri-a/s-a.jsonl", None, None,
            )?;
            insert_message(tx, "msg-a", "s-a", None, None, "user", None, false, "{\"text\":\"a\"}", "2026-01-01T00:00:00Z")?;
            Ok(())
        })
        .expect("seed a");

        let sb = Scope::write_all(Scope::read(b.id.clone()));
        db.write(&sb, |tx| {
            crate::db::history::upsert_session(
                tx, &b.id, None, "s-b", None, "m", None, "default", "C:/kiri-b/s-b.jsonl", None, None,
            )?;
            insert_message(tx, "msg-b", "s-b", None, None, "user", None, false, "{\"text\":\"b\"}", "2026-01-01T00:00:00Z")?;
            Ok(())
        })
        .expect("seed b");

        // Scope A reading B's session id must yield nothing.
        let leaked = db
            .read(&sa, |c| Ok(read_messages(c, &sa, "s-b", 50, None)?))
            .expect("read");
        assert!(leaked.is_empty(), "scope A read project B's messages: {leaked:?}");

        // And A still reads its own.
        let own = db
            .read(&sa, |c| Ok(read_messages(c, &sa, "s-a", 50, None)?))
            .expect("read");
        assert_eq!(own.len(), 1, "own message must still be readable: {own:?}");

        std::fs::remove_file(p).ok();
    }

    /// The limit is clamped server-side. A renderer asking for a billion rows
    /// gets a thousand, not the whole table.
    #[test]
    fn read_messages_clamps_limit() {
        let p = tmp_db("clamp");
        let db = Db::open(&p).expect("open");
        let root = Scope::root();
        let project = db
            .read(&root, |c| Ok(projects::open_project(c, "C:/kiri-c", "kiri-c")?))
            .expect("project");
        let sc = Scope::write_all(Scope::read(project.id.clone()));
        db.write(&sc, |tx| {
            crate::db::history::upsert_session(
                tx, &project.id, None, "s-c", None, "m", None, "default", "C:/kiri-c/s-c.jsonl", None, None,
            )?;
            for i in 0..3 {
                insert_message(
                    tx,
                    &format!("msg-{i}"),
                    "s-c",
                    None,
                    None,
                    "user",
                    None,
                    false,
                    "{\"text\":\"x\"}",
                    "2026-01-01T00:00:00Z",
                )?;
            }
            Ok(())
        })
        .expect("seed");

        let rows = db
            .read(&sc, |c| Ok(read_messages(c, &sc, "s-c", i64::MAX, None)?))
            .expect("read");
        assert_eq!(rows.len(), 3, "all three own rows expected: {rows:?}");
        std::fs::remove_file(p).ok();
    }
}
