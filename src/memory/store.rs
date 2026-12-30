// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! Short-lived connections, only opened off the GPUI thread. No transcript table.

use std::{fs, io::Write, path::PathBuf, time::Duration};

use anyhow::{Context as _, Result, ensure};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};

use super::{Book, Candidate, Fact, Kind, PROJECT_TTL, normalized, valid_text};

pub(crate) const LIMIT: usize = 128;
const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS settings (
    id INTEGER PRIMARY KEY CHECK(id=1), enabled INTEGER NOT NULL, revision INTEGER NOT NULL
);
INSERT OR IGNORE INTO settings VALUES (1,0,0);
CREATE TABLE IF NOT EXISTS facts (
    topic TEXT PRIMARY KEY NOT NULL, kind TEXT NOT NULL, body TEXT NOT NULL,
    source TEXT NOT NULL, updated INTEGER NOT NULL, pending TEXT, proposed INTEGER
);";

#[derive(Clone)]
pub(crate) struct Store(Option<PathBuf>);

pub(crate) enum Change {
    Read,
    Enable(bool),
    Learn(Vec<Candidate>),
    Edit(String, String),
    Resolve(String, bool),
    Delete(String),
    Clear,
    Export,
}

impl Store {
    #[cfg(test)]
    pub(crate) fn local() -> Self {
        // Even interactive test windows must never consult a developer's database.
        Self(None)
    }

    #[cfg(not(test))]
    pub(crate) fn local() -> Self {
        let root = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute());
        Self(root.map(|root| root.join("Sovpet").join("memory.sqlite3")))
    }

    #[cfg(test)]
    pub(crate) fn test(root: &std::path::Path) -> Self {
        Self(Some(root.join("memory.sqlite3")))
    }

    fn connect(&self, flags: OpenFlags) -> Result<Connection> {
        let path = self.0.as_ref().context("no application directory")?;
        let db = Connection::open_with_flags(path, flags | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        db.busy_timeout(Duration::from_millis(750))?;
        db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA secure_delete=ON;")?;
        Ok(db)
    }

    pub(crate) fn current(&self, revision: i64) -> bool {
        self.connect(OpenFlags::SQLITE_OPEN_READ_ONLY)
            .ok()
            .and_then(|db| {
                db.query_row(
                    "SELECT revision FROM settings WHERE id=1 AND enabled=1",
                    [],
                    |r| r.get::<_, i64>(0),
                )
                .ok()
            })
            == Some(revision)
    }

    // All mutations check the revision under a write lock. A late result or a
    // stale management window cannot silently undo another process's deletion.
    pub(crate) fn apply(&self, revision: i64, change: Change, at: i64) -> Result<Book> {
        let path = self.0.as_ref().context("no application directory")?;
        let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE;
        if matches!(change, Change::Enable(true)) {
            fs::create_dir_all(path.parent().context("invalid path")?)?;
            flags |= OpenFlags::SQLITE_OPEN_CREATE;
        } else if matches!(change, Change::Read) && !path.try_exists()? {
            return Ok(Book::default());
        }
        let mut db = self.connect(flags)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if matches!(change, Change::Enable(true)) {
            tx.execute_batch(SCHEMA)?;
        }
        let (enabled, version) = tx.query_row(
            "SELECT enabled, revision FROM settings WHERE id=1",
            [],
            |r| Ok((r.get::<_, bool>(0)?, r.get::<_, i64>(1)?)),
        )?;
        ensure!(
            matches!(change, Change::Read) || version == revision,
            "outdated memory view"
        );
        let expired = tx.execute(
            "DELETE FROM facts WHERE kind='项目' AND updated<=?1",
            [at - PROJECT_TTL],
        )?;
        let export = matches!(change, Change::Export);
        let mut changed = !matches!(change, Change::Read | Change::Export);
        match change {
            Change::Read | Change::Export => {}
            Change::Enable(on) => {
                tx.execute("UPDATE settings SET enabled=?1 WHERE id=1", [on])?;
            }
            Change::Learn(candidates) => {
                ensure!(enabled);
                changed = false;
                for item in candidates.into_iter().take(2) {
                    changed |= learn(&tx, item, at)?;
                }
            }
            Change::Edit(topic, text) => {
                ensure!(valid_text(text.trim()));
                let rows = tx.execute(
                    "UPDATE facts SET body=?1, source='手动纠正', updated=?2,
                     pending=NULL, proposed=NULL WHERE topic=?3",
                    params![text.trim(), at, topic],
                )?;
                ensure!(rows == 1);
            }
            Change::Resolve(topic, accept) => {
                let rows = tx.execute(
                    "UPDATE facts SET body=CASE WHEN ?1 THEN pending ELSE body END,
                     source='本人确认', updated=?2, pending=NULL, proposed=NULL
                     WHERE topic=?3 AND pending IS NOT NULL",
                    params![accept, at, topic],
                )?;
                ensure!(rows == 1);
            }
            Change::Delete(topic) => {
                ensure!(tx.execute("DELETE FROM facts WHERE topic=?1", [topic])? == 1);
            }
            Change::Clear => {
                tx.execute("DELETE FROM facts", [])?;
            }
        }
        if changed || expired != 0 {
            tx.execute(
                "UPDATE settings SET revision=?1 WHERE id=1",
                [fastrand::i64(1..)],
            )?;
        }
        let mut book = tx.query_row(
            "SELECT enabled,revision FROM settings WHERE id=1",
            [],
            |r| {
                Ok(Book {
                    enabled: r.get(0)?,
                    revision: r.get(1)?,
                    facts: Vec::new(),
                })
            },
        )?;
        book.facts = read_facts(&tx)?;
        tx.commit()?;
        if export {
            let bytes = serde_json::to_vec_pretty(&book.facts)?;
            let mut file =
                fs::File::create_new(path.with_file_name(format!("memory-export-{at}.json")))?;
            file.write_all(&bytes)?;
            file.sync_all()?;
        }
        Ok(book)
    }
}

// Read inside the transaction so the second candidate sees any changes made
// by the first one, including duplicates and the capacity limit.
fn learn(db: &Connection, item: Candidate, at: i64) -> Result<bool> {
    let facts = read_facts(db)?;
    let body = normalized(&item.text);
    if let Some(fact) = facts.iter().find(|f| f.topic == item.topic) {
        // Never replace a pending alternative or silently change its retention period.
        if fact.pending.is_some() || fact.kind != item.kind {
            return Ok(false);
        }
        if normalized(&fact.text) == body {
            if fact.kind != Kind::Project {
                return Ok(false);
            }
            db.execute(
                "UPDATE facts SET updated=?1 WHERE topic=?2",
                params![at, fact.topic],
            )?;
        } else {
            db.execute(
                "UPDATE facts SET pending=?1, proposed=?2 WHERE topic=?3",
                params![item.text, at, fact.topic],
            )?;
        }
        return Ok(true);
    }
    if facts.len() >= LIMIT
        || facts.iter().any(|f| {
            normalized(&f.text) == body
                || f.pending.as_deref().is_some_and(|p| normalized(p) == body)
        })
    {
        return Ok(false);
    }
    db.execute(
        "INSERT INTO facts(topic,kind,body,source,updated) VALUES(?1,?2,?3,'本人原话 · 模型选取',?4)",
        params![item.topic, item.kind.label(), item.text, at],
    )?;
    Ok(true)
}

fn read_facts(db: &Connection) -> Result<Vec<Fact>> {
    let mut q = db.prepare(
        "SELECT topic,kind,body,source,updated,datetime(updated,'unixepoch','localtime'),pending,proposed
         FROM facts ORDER BY updated DESC, topic LIMIT ?1",
    )?;
    let facts = q
        .query_map([LIMIT as i64 + 1], |r| {
            let label: String = r.get(1)?;
            let kind = [Kind::Name, Kind::Preference, Kind::Style, Kind::Project]
                .into_iter()
                .find(|k| k.label() == label)
                .ok_or(rusqlite::Error::InvalidQuery)?;
            Ok(Fact {
                topic: r.get(0)?,
                kind,
                text: r.get(2)?,
                source: r.get(3)?,
                updated: r.get(4)?,
                local_time: r.get(5)?,
                pending: r.get(6)?,
                proposed: r.get(7)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    // Older data must remain manageable if the filtering rules change.
    // Recall revalidates the text before quoting it in a new request.
    ensure!(facts.len() <= LIMIT);
    Ok(facts)
}
