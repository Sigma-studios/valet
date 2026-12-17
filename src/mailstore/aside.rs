//! Attachments set aside while a message is written: those unticked in the
//! compose form, out of the draft saved but still offered, in case they're
//! ticked again. The draft they came from may be gone by then (each save
//! replaces it), so their bytes are kept here until the message goes, is
//! discarded, or is left for a week.

use anyhow::Result;
use rusqlite::{OptionalExtension, params};

use super::{MailStore, now};

/// How long an attachment set aside is kept, in seconds.
const KEPT: i64 = 7 * 24 * 3600;

impl MailStore {
    /// Keeps an attachment aside; its id.
    pub fn set_aside(&self, name: &str, ctype: &str, data: &[u8]) -> Result<i64> {
        let c = self.db();
        c.execute("DELETE FROM aside WHERE at < ?1", [now() - KEPT])?;
        c.execute("INSERT INTO aside (name, ctype, data, at) VALUES (?1, ?2, ?3, ?4)", params![name, ctype, data, now()])?;
        Ok(c.last_insert_rowid())
    }

    /// An attachment set aside: its name, content type and bytes.
    pub fn aside(&self, id: i64) -> Option<(String, String, Vec<u8>)> {
        let c = self.db();
        c.query_row("SELECT name, ctype, data FROM aside WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()
            .unwrap_or(None)
    }

    /// The name of an attachment set aside.
    pub fn aside_name(&self, id: i64) -> Option<String> {
        let c = self.db();
        c.query_row("SELECT name FROM aside WHERE id = ?1", [id], |r| r.get(0)).optional().unwrap_or(None)
    }

    pub fn forget_aside(&self, ids: &[i64]) {
        let c = self.db();
        for id in ids {
            let _ = c.execute("DELETE FROM aside WHERE id = ?1", [id]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kept_until_forgotten_or_old() {
        let s = MailStore::memory();
        let a = s.set_aside("a.pdf", "application/pdf", b"%PDF").unwrap();
        assert_eq!(s.aside(a), Some(("a.pdf".into(), "application/pdf".into(), b"%PDF".to_vec())));
        assert_eq!(s.aside_name(a).as_deref(), Some("a.pdf"));
        s.db().execute("UPDATE aside SET at = ?1 WHERE id = ?2", params![now() - KEPT - 1, a]).unwrap();
        let b = s.set_aside("b.txt", "text/plain", b"b").unwrap();
        assert_eq!(s.aside(a), None, "a week old, gone with the next one set aside");
        s.forget_aside(&[b]);
        assert_eq!(s.aside(b), None);
    }
}
