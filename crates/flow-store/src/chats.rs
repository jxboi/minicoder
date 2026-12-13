//! The transcript, saved references and outstanding proposal travel together.
//! Committing a turn and the objects it creates is one SQLite transaction.
use super::{Result, Store, now_ms};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

pub(crate) const MIGRATION: &str = "
CREATE TABLE chats (
    id TEXT PRIMARY KEY,
    transcript TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);";

impl Store {
    pub(crate) fn begin_if_needed(&self) -> Result<Option<Transaction<'_>>> {
        Ok(self
            .conn
            .is_autocommit()
            .then(|| self.conn.unchecked_transaction())
            .transpose()?)
    }

    pub fn chat_transaction<T>(&self, f: impl FnOnce(&Store) -> Result<T>) -> Result<T> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let value = f(self)?;
        tx.commit()?;
        Ok(value)
    }

    pub fn chats(&self) -> Result<Vec<String>> {
        let mut q = self
            .conn
            .prepare("SELECT transcript FROM chats ORDER BY updated_at DESC, rowid DESC")?;
        Ok(q.query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn chat(&self, id: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT transcript FROM chats WHERE id=?1", [id], |r| {
                r.get(0)
            })
            .optional()?)
    }

    pub fn save_chat(&self, id: &str, transcript: &str) -> Result<()> {
        self.conn.execute("INSERT INTO chats VALUES (?1,?2,?3) ON CONFLICT(id) DO UPDATE SET transcript=excluded.transcript, updated_at=excluded.updated_at", params![id, transcript, now_ms()])?;
        Ok(())
    }

    pub fn delete_chat(&self, id: &str) -> Result<()> {
        self.conn.execute("DELETE FROM chats WHERE id=?1", [id])?;
        Ok(())
    }
}
