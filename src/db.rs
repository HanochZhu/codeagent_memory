use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension};

pub const SCHEMA: &str = r#"
PRAGMA foreign_keys = ON;
PRAGMA journal_mode = WAL;

CREATE TABLE IF NOT EXISTS files (
    path TEXT PRIMARY KEY,
    hash TEXT NOT NULL,
    language TEXT NOT NULL,
    size INTEGER NOT NULL,
    modified_at INTEGER NOT NULL,
    modified_ns INTEGER,
    indexed_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS nodes (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    file_path TEXT NOT NULL,
    start_line INTEGER NOT NULL,
    end_line INTEGER NOT NULL,
    signature TEXT
);

CREATE INDEX IF NOT EXISTS idx_nodes_file ON nodes(file_path);
CREATE INDEX IF NOT EXISTS idx_nodes_name ON nodes(name);
CREATE INDEX IF NOT EXISTS idx_nodes_kind ON nodes(kind);

CREATE TABLE IF NOT EXISTS edges (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    source TEXT NOT NULL,
    target TEXT NOT NULL,
    kind TEXT NOT NULL,
    line INTEGER,
    owner_path TEXT NOT NULL,
    FOREIGN KEY (source) REFERENCES nodes(id) ON DELETE CASCADE,
    FOREIGN KEY (target) REFERENCES nodes(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_edges_source_kind ON edges(source, kind);
CREATE INDEX IF NOT EXISTS idx_edges_target_kind ON edges(target, kind);

-- Nested git checkouts indexed into their own .cam/cam.db. rel_path is
-- relative to this database's project root.
CREATE TABLE IF NOT EXISTS code_projects (
    rel_path TEXT PRIMARY KEY
);

-- Unresolved call/reference sites captured at parse time. They let an
-- unchanged file rebuild its outgoing edges when a definition it references
-- changes, without re-parsing the file.
CREATE TABLE IF NOT EXISTS node_refs (
    file_path TEXT NOT NULL,
    source_id TEXT NOT NULL,
    target_name TEXT NOT NULL,
    edge_kind TEXT NOT NULL,
    line INTEGER NOT NULL,
    qualifier TEXT,
    prefer TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_node_refs_file ON node_refs(file_path);
CREATE INDEX IF NOT EXISTS idx_node_refs_target ON node_refs(target_name);

-- One header row per impl block (method_id NULL) plus one row per method, so
-- implements/contains/references edges can be rebuilt from names.
CREATE TABLE IF NOT EXISTS node_impls (
    file_path TEXT NOT NULL,
    type_name TEXT NOT NULL,
    trait_name TEXT,
    line INTEGER NOT NULL,
    method_id TEXT,
    method_line INTEGER
);

CREATE INDEX IF NOT EXISTS idx_node_impls_file ON node_impls(file_path);
CREATE INDEX IF NOT EXISTS idx_node_impls_type ON node_impls(type_name);
CREATE INDEX IF NOT EXISTS idx_node_impls_trait ON node_impls(trait_name);

CREATE TABLE IF NOT EXISTS meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS solutions (
    id TEXT PRIMARY KEY,
    parent_id TEXT,
    supersedes_id TEXT REFERENCES solutions(id) ON DELETE SET NULL,
    summary TEXT NOT NULL,
    body TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    recalled_at INTEGER,
    stability REAL NOT NULL DEFAULT 7.0,
    embedding BLOB,
    embedding_model TEXT,
    fts_text TEXT NOT NULL,
    FOREIGN KEY (parent_id) REFERENCES solutions(id) ON DELETE SET NULL
);

CREATE INDEX IF NOT EXISTS idx_solutions_parent ON solutions(parent_id);

CREATE TABLE IF NOT EXISTS solution_links (
    source_id TEXT NOT NULL REFERENCES solutions(id) ON DELETE CASCADE,
    target_id TEXT NOT NULL REFERENCES solutions(id) ON DELETE CASCADE,
    PRIMARY KEY (source_id, target_id)
);

CREATE INDEX IF NOT EXISTS idx_solution_links_target ON solution_links(target_id);

CREATE VIRTUAL TABLE IF NOT EXISTS solutions_fts USING fts5(
    summary,
    fts_text,
    content='solutions',
    content_rowid='rowid'
);

CREATE TRIGGER IF NOT EXISTS solutions_ai AFTER INSERT ON solutions BEGIN
    INSERT INTO solutions_fts(rowid, summary, fts_text)
    VALUES (NEW.rowid, NEW.summary, NEW.fts_text);
END;

CREATE TRIGGER IF NOT EXISTS solutions_ad AFTER DELETE ON solutions BEGIN
    INSERT INTO solutions_fts(solutions_fts, rowid, summary, fts_text)
    VALUES ('delete', OLD.rowid, OLD.summary, OLD.fts_text);
END;

CREATE TRIGGER IF NOT EXISTS solutions_au AFTER UPDATE ON solutions BEGIN
    INSERT INTO solutions_fts(solutions_fts, rowid, summary, fts_text)
    VALUES ('delete', OLD.rowid, OLD.summary, OLD.fts_text);
    INSERT INTO solutions_fts(rowid, summary, fts_text)
    VALUES (NEW.rowid, NEW.summary, NEW.fts_text);
END;
"#;

/// Bumped whenever `SCHEMA` or `migrate` changes. `open_db` only runs the DDL
/// when the stored version differs, so frequent read tools do not execute the
/// whole schema batch on every call.
const DB_SCHEMA_VERSION: i64 = 4;

pub fn open_db(path: &Path) -> Result<Connection> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut conn =
        Connection::open(path).with_context(|| format!("open sqlite {}", path.display()))?;
    conn.execute_batch(
        "PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL; PRAGMA busy_timeout = 5000;",
    )?;
    if schema_version(&conn)? != Some(DB_SCHEMA_VERSION) {
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute_batch(SCHEMA)?;
        migrate(&tx)?;
        tx.execute(
            "INSERT OR REPLACE INTO meta(key, value) VALUES ('schema_version', ?1)",
            [DB_SCHEMA_VERSION.to_string()],
        )?;
        tx.commit()?;
    }
    migrate_fts(&conn)?;
    Ok(conn)
}

fn schema_version(conn: &Connection) -> Result<Option<i64>> {
    let has_meta: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'meta'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if has_meta.is_none() {
        return Ok(None);
    }
    let value: Option<String> = conn
        .query_row(
            "SELECT value FROM meta WHERE key = 'schema_version'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    Ok(value.and_then(|value| value.parse().ok()))
}

fn migrate(conn: &Connection) -> Result<()> {
    if !column_exists(conn, "edges", "owner_path")? {
        // The next graph sync rebuilds legacy edges from their stored relation sites.
        conn.execute(
            "ALTER TABLE edges ADD COLUMN owner_path TEXT NOT NULL DEFAULT ''",
            [],
        )?;
    }
    conn.execute_batch(
        "DROP INDEX IF EXISTS idx_edges_identity;
         CREATE UNIQUE INDEX IF NOT EXISTS idx_edges_owner_identity
         ON edges(owner_path, source, target, kind, IFNULL(line, -1));",
    )?;
    if !column_exists(conn, "files", "modified_ns")? {
        conn.execute("ALTER TABLE files ADD COLUMN modified_ns INTEGER", [])?;
    }
    if !column_exists(conn, "solutions", "recalled_at")? {
        conn.execute("ALTER TABLE solutions ADD COLUMN recalled_at INTEGER", [])?;
    }
    if !column_exists(conn, "solutions", "stability")? {
        conn.execute(
            "ALTER TABLE solutions ADD COLUMN stability REAL NOT NULL DEFAULT 7.0",
            [],
        )?;
    }
    if !column_exists(conn, "solutions", "embedding_model")? {
        conn.execute("ALTER TABLE solutions ADD COLUMN embedding_model TEXT", [])?;
    }
    if !column_exists(conn, "solutions", "supersedes_id")? {
        conn.execute(
            "ALTER TABLE solutions ADD COLUMN supersedes_id TEXT REFERENCES solutions(id) ON DELETE SET NULL",
            [],
        )?;
    }
    conn.execute_batch(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_solutions_supersedes
         ON solutions(supersedes_id)
         WHERE supersedes_id IS NOT NULL;",
    )?;
    Ok(())
}

fn migrate_fts(conn: &Connection) -> Result<()> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version < FTS_TOKENIZER_VERSION {
        retokenize_solutions(conn)?;
        conn.execute_batch(&format!("PRAGMA user_version = {FTS_TOKENIZER_VERSION}"))?;
    }
    Ok(())
}

/// Bumped whenever `tokenize_for_fts` changes, so stored `fts_text` is rebuilt
/// with the tokenizer queries are now cut with.
const FTS_TOKENIZER_VERSION: i64 = 2;

fn retokenize_solutions(conn: &Connection) -> Result<()> {
    let rows: Vec<(String, String, String)> = {
        let mut stmt = conn.prepare("SELECT id, summary, body FROM solutions")?;
        let mapped = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        mapped.collect::<rusqlite::Result<_>>()?
    };
    let tx = conn.unchecked_transaction()?;
    for (id, summary, body) in rows {
        tx.execute(
            "UPDATE solutions SET fts_text = ?1 WHERE id = ?2",
            rusqlite::params![crate::memory::add::tokenize_for_fts(&summary, &body), id],
        )?;
    }
    tx.commit()?;
    Ok(())
}

fn column_exists(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let names = stmt.query_map([], |row| row.get::<_, String>(1))?;
    for name in names {
        if name? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn table_count(conn: &Connection, table: &str) -> Result<i64> {
    let sql = format!("SELECT COUNT(*) FROM {table}");
    conn.query_row(&sql, [], |row| row.get(0))
        .with_context(|| format!("count {table}"))
}

pub fn node_exists(conn: &Connection, id: &str) -> Result<bool> {
    let found: Option<i64> = conn
        .query_row("SELECT 1 FROM nodes WHERE id = ?1", [id], |row| row.get(0))
        .optional()?;
    Ok(found.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn migration_adds_revision_relation_without_reclassifying_parent() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("cam.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE solutions (
                id TEXT PRIMARY KEY,
                parent_id TEXT,
                summary TEXT NOT NULL,
                body TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                recalled_at INTEGER,
                stability REAL NOT NULL DEFAULT 7.0,
                embedding BLOB,
                fts_text TEXT NOT NULL
            );
            INSERT INTO solutions
                (id, parent_id, summary, body, created_at, updated_at, stability, fts_text)
            VALUES
                ('root', NULL, 'Root', 'Root body', 1, 1, 7.0, 'root'),
                ('child', 'root', 'Child', 'Child body', 2, 2, 7.0, 'child');
            CREATE VIRTUAL TABLE solutions_fts USING fts5(
                summary,
                fts_text,
                content='solutions',
                content_rowid='rowid'
            );
            INSERT INTO solutions_fts(solutions_fts) VALUES('rebuild');",
        )
        .unwrap();
        drop(conn);

        let migrated = open_db(&path).unwrap();
        assert!(column_exists(&migrated, "solutions", "supersedes_id").unwrap());
        let relations: (Option<String>, Option<String>) = migrated
            .query_row(
                "SELECT parent_id, supersedes_id FROM solutions WHERE id = 'child'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(relations.0.as_deref(), Some("root"));
        assert_eq!(relations.1, None);
    }
}
