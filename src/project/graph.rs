//! Dependency graph and automatic change propagation for `docs`.
//!
//! Expects an existing table:
//!
//! ```sql
//! docs(id INTEGER PRIMARY KEY AUTOINCREMENT, path TEXT, version INTEGER)
//! ```
//!
//! # Schema
//!
//! - `deps(src INTEGER NOT NULL, dst INTEGER NOT NULL, PRIMARY KEY (src, dst)) WITHOUT ROWID`
//!   Directed dependency edge meaning document `dst` depends on source document `src`.
//!   The primary key `(src, dst)` directly serves indexed reverse traversal (`src -> dst`)
//!   inside the propagation recursive CTE.
//! - `deps_dst ON deps(dst)`
//!   Secondary index for removing incoming edges (`dst = OLD.id`) when a document is deleted.
//! - `stale(doc INTEGER NOT NULL, src INTEGER NOT NULL, version INTEGER, PRIMARY KEY (doc, src)) WITHOUT ROWID`
//!   Pending invalidation marks. Each row records that document `doc` is stale because
//!   source document `src` changed to (or was deleted at) `version`. `version` is nullable
//!   to match `docs.version`. Multiple stale sources per dependent are tracked independently
//!   and cleared together by [`ack`].
//!
//! Foreign-key `ON DELETE CASCADE` is intentionally omitted on `deps` and `stale.src` so
//! that `AFTER DELETE ON docs` always observes all edges before removing them, regardless
//! of whether `PRAGMA foreign_keys` is enabled.
//!
//! # Triggers
//!
//! - `docs_version_au` (`AFTER UPDATE OF version ON docs WHEN NEW.version IS NOT OLD.version`):
//!   Propagates `NEW.id` and `NEW.version` to all transitive dependents using a cycle-safe
//!   `WITH RECURSIVE ... UNION` CTE over `deps`. Renames (updates to `docs.path`) and
//!   no-op version updates do not fire propagation. The source itself is excluded
//!   (`id != NEW.id`) even when part of a cycle or self-loop.
//! - `docs_ad` (`AFTER DELETE ON docs`):
//!   Propagates `OLD.id` and `OLD.version` to all transitive surviving dependents, then
//!   deletes all `deps` rows referencing `OLD.id` and any `stale` rows for `OLD.id`.
//! - No trigger is attached to `INSERT ON docs`, so inserts incur zero graph overhead.

use rusqlite::{Connection, Result, params};

/// Initializes the dependency graph tables, indexes, and propagation triggers.
///
/// Safe to call repeatedly; `docs(id, path, version)` must already exist.
pub fn init(c: &Connection) -> Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS deps (
             src INTEGER NOT NULL,
             dst INTEGER NOT NULL,
             PRIMARY KEY (src, dst)
         ) WITHOUT ROWID;

         CREATE INDEX IF NOT EXISTS deps_dst ON deps(dst);

         CREATE TABLE IF NOT EXISTS stale (
             doc     INTEGER NOT NULL,
             src     INTEGER NOT NULL,
             version INTEGER,
             PRIMARY KEY (doc, src)
         ) WITHOUT ROWID;

         CREATE TRIGGER IF NOT EXISTS docs_version_au
         AFTER UPDATE OF version ON docs
         WHEN NEW.version IS NOT OLD.version
         BEGIN
             INSERT INTO stale(doc, src, version)
             WITH RECURSIVE reach(id) AS (
                 SELECT dst FROM deps WHERE src = NEW.id
                 UNION
                 SELECT d.dst FROM deps d JOIN reach r ON d.src = r.id
             )
             SELECT id, NEW.id, NEW.version
             FROM reach
             WHERE id != NEW.id
             ON CONFLICT(doc, src) DO UPDATE SET version = excluded.version;
         END;

         CREATE TRIGGER IF NOT EXISTS docs_ad
         AFTER DELETE ON docs
         BEGIN
             INSERT INTO stale(doc, src, version)
             WITH RECURSIVE reach(id) AS (
                 SELECT dst FROM deps WHERE src = OLD.id
                 UNION
                 SELECT d.dst FROM deps d JOIN reach r ON d.src = r.id
             )
             SELECT id, OLD.id, OLD.version
             FROM reach
             WHERE id != OLD.id
             ON CONFLICT(doc, src) DO UPDATE SET version = excluded.version;

             DELETE FROM deps WHERE src = OLD.id OR dst = OLD.id;
             DELETE FROM stale WHERE doc = OLD.id;
         END;",
    )
}

/// Records that `dependent` depends on `source`. Idempotent.
pub fn link(c: &Connection, source: i64, dependent: i64) -> Result<()> {
    c.execute(
        "INSERT OR IGNORE INTO deps(src, dst) VALUES (?1, ?2)",
        params![source, dependent],
    )?;
    Ok(())
}

/// Clears all stale marks for `doc`.
#[cfg(test)]
pub fn ack(c: &Connection, doc: i64) -> Result<()> {
    c.execute("DELETE FROM stale WHERE doc = ?1", params![doc])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE docs (
                 id      INTEGER PRIMARY KEY AUTOINCREMENT,
                 path    TEXT,
                 version INTEGER
             );",
        )
        .unwrap();
        init(&c).unwrap();
        c
    }

    fn insert_doc(c: &Connection, path: &str, version: i64) -> i64 {
        c.execute(
            "INSERT INTO docs(path, version) VALUES (?1, ?2)",
            params![path, version],
        )
        .unwrap();
        c.last_insert_rowid()
    }

    fn stale_rows(c: &Connection) -> Vec<(i64, i64, Option<i64>)> {
        let mut stmt = c
            .prepare("SELECT doc, src, version FROM stale ORDER BY doc, src")
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<Vec<_>>>()
            .unwrap()
    }

    #[test]
    fn version_propagation_and_ack() {
        let c = setup();
        let a = insert_doc(&c, "a.md", 1);
        let b = insert_doc(&c, "b.md", 1);
        let d = insert_doc(&c, "d.md", 1);
        link(&c, a, b).unwrap();
        link(&c, b, d).unwrap();
        link(&c, a, b).unwrap(); // idempotent

        // Insert leaves stale empty.
        assert!(stale_rows(&c).is_empty());

        // Rename does not propagate.
        c.execute("UPDATE docs SET path = 'a2.md' WHERE id = ?1", params![a])
            .unwrap();
        assert!(stale_rows(&c).is_empty());

        // No-op version update does not propagate.
        c.execute("UPDATE docs SET version = 1 WHERE id = ?1", params![a])
            .unwrap();
        assert!(stale_rows(&c).is_empty());

        // Version bump propagates transitively.
        c.execute("UPDATE docs SET version = 2 WHERE id = ?1", params![a])
            .unwrap();
        assert_eq!(stale_rows(&c), vec![(b, a, Some(2)), (d, a, Some(2))]);

        // Subsequent bump updates recorded version in place.
        c.execute("UPDATE docs SET version = 3 WHERE id = ?1", params![a])
            .unwrap();
        assert_eq!(stale_rows(&c), vec![(b, a, Some(3)), (d, a, Some(3))]);

        ack(&c, b).unwrap();
        assert_eq!(stale_rows(&c), vec![(d, a, Some(3))]);
    }

    #[test]
    fn cycle_safe_and_delete_propagation() {
        let c = setup();
        let a = insert_doc(&c, "a.md", 1);
        let b = insert_doc(&c, "b.md", 1);
        let d = insert_doc(&c, "d.md", 1);
        link(&c, a, b).unwrap();
        link(&c, b, d).unwrap();
        link(&c, d, a).unwrap(); // cycle: a -> b -> d -> a
        link(&c, a, a).unwrap(); // self-loop

        c.execute("UPDATE docs SET version = 2 WHERE id = ?1", params![a])
            .unwrap();
        assert_eq!(stale_rows(&c), vec![(b, a, Some(2)), (d, a, Some(2))]);

        // Delete propagates to surviving dependents and cleans up edges + deleted doc's stale rows.
        c.execute("DELETE FROM docs WHERE id = ?1", params![b])
            .unwrap();
        assert_eq!(
            stale_rows(&c),
            vec![(a, b, Some(1)), (d, a, Some(2)), (d, b, Some(1))]
        );

        let remaining_edges: i64 = c
            .query_row(
                "SELECT COUNT(*) FROM deps WHERE src = ?1 OR dst = ?1",
                params![b],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(remaining_edges, 0);
    }
}
