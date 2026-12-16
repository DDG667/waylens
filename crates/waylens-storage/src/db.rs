use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use waylens_core::GlossaryEntry;

#[derive(Debug, Clone, Copy)]
pub struct CachePut<'a> {
    pub backend_id: &'a str,
    pub source_lang: &'a str,
    pub target_lang: &'a str,
    pub glossary_sig: &'a str,
    pub text: &'a str,
    pub translated_text: &'a str,
    pub detected_source_lang: Option<&'a str>,
}

#[derive(Debug, Clone, Copy)]
pub struct NewHistory<'a> {
    pub source_text: &'a str,
    pub translated_text: &'a str,
    pub source_lang: &'a str,
    pub target_lang: &'a str,
    pub backend_id: &'a str,
    pub mode: &'a str,
    pub is_vlm: bool,
}

#[derive(Debug, Clone)]
pub struct HistoryRecord {
    pub id: i64,
    pub source_text: String,
    pub translated_text: String,
    pub source_lang: String,
    pub target_lang: String,
    pub backend_id: String,
    pub mode: String,
    pub is_vlm: bool,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlossaryProfile {
    pub id: i64,
    pub name: String,
    pub is_active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlossaryTermRecord {
    pub id: i64,
    pub profile_id: i64,
    pub source_term: String,
    pub target_term: String,
    pub note: Option<String>,
    pub enabled: bool,
}

pub struct StorageDb {
    conn: Mutex<Connection>,
}

impl StorageDb {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("failed to open SQLite DB at {}", path.display()))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let db = Self {
            conn: Mutex::new(conn),
        };
        db.init_schema()?;
        Ok(db)
    }

    fn init_schema(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS translation_cache (
                cache_key TEXT PRIMARY KEY,
                backend_id TEXT NOT NULL,
                source_lang TEXT NOT NULL,
                target_lang TEXT NOT NULL,
                source_text TEXT NOT NULL,
                translated_text TEXT NOT NULL,
                detected_source_lang TEXT,
                created_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                source_text TEXT NOT NULL,
                translated_text TEXT NOT NULL,
                source_lang TEXT NOT NULL,
                target_lang TEXT NOT NULL,
                backend_id TEXT NOT NULL,
                mode TEXT NOT NULL,
                is_vlm INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS glossary_profiles (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL UNIQUE,
                is_active INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS glossary_terms (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                profile_id INTEGER NOT NULL REFERENCES glossary_profiles(id) ON DELETE CASCADE,
                source_term TEXT NOT NULL,
                target_term TEXT NOT NULL,
                note TEXT,
                enabled INTEGER NOT NULL DEFAULT 1
            );
            ",
        )?;
        Ok(())
    }

    pub fn cache_get(
        &self,
        backend_id: &str,
        source_lang: &str,
        target_lang: &str,
        glossary_sig: &str,
        text: &str,
    ) -> Result<Option<(String, Option<String>)>> {
        let key = make_cache_key(backend_id, source_lang, target_lang, glossary_sig, text);
        let conn = self.conn.lock().unwrap();
        let row = conn
            .query_row(
                "SELECT translated_text, detected_source_lang FROM translation_cache WHERE cache_key = ?1",
                params![key],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .optional()?;
        Ok(row)
    }

    pub fn cache_put(&self, entry: CachePut<'_>) -> Result<()> {
        let key = make_cache_key(
            entry.backend_id,
            entry.source_lang,
            entry.target_lang,
            entry.glossary_sig,
            entry.text,
        );
        let now = unix_now();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO translation_cache
             (cache_key, backend_id, source_lang, target_lang, source_text, translated_text, detected_source_lang, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                key,
                entry.backend_id,
                entry.source_lang,
                entry.target_lang,
                entry.text,
                entry.translated_text,
                entry.detected_source_lang,
                now
            ],
        )?;
        Ok(())
    }

    pub fn cache_count(&self) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        let cnt: i64 = conn.query_row("SELECT COUNT(*) FROM translation_cache", [], |r| r.get(0))?;
        Ok(cnt.max(0) as usize)
    }

    pub fn cache_clear(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM translation_cache", [])?;
        Ok(())
    }

    pub fn history_insert(&self, entry: NewHistory<'_>) -> Result<()> {
        let now = unix_now();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO history
             (source_text, translated_text, source_lang, target_lang, backend_id, mode, is_vlm, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                entry.source_text,
                entry.translated_text,
                entry.source_lang,
                entry.target_lang,
                entry.backend_id,
                entry.mode,
                if entry.is_vlm { 1i64 } else { 0i64 },
                now
            ],
        )?;
        Ok(())
    }

    pub fn history_recent(&self, limit: usize) -> Result<Vec<HistoryRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, source_text, translated_text, source_lang, target_lang, backend_id, mode, is_vlm, created_at
             FROM history ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![limit as i64], map_history_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn history_search(&self, query: &str, limit: usize) -> Result<Vec<HistoryRecord>> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return self.history_recent(limit);
        }
        let pattern = format!("%{trimmed}%");
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, source_text, translated_text, source_lang, target_lang, backend_id, mode, is_vlm, created_at
             FROM history
             WHERE source_text LIKE ?1 OR translated_text LIKE ?1
             ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![pattern, limit as i64], map_history_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn history_delete(&self, id: i64) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM history WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn history_clear(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM history", [])?;
        Ok(())
    }

    pub fn history_prune_older_than(&self, days: u32) -> Result<usize> {
        if days == 0 {
            return Ok(0);
        }
        let cutoff = unix_now().saturating_sub((days as i64) * 86_400);
        let conn = self.conn.lock().unwrap();
        let deleted = conn.execute("DELETE FROM history WHERE created_at < ?1", params![cutoff])?;
        Ok(deleted)
    }

    pub fn glossary_list_profiles(&self) -> Result<Vec<GlossaryProfile>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, name, is_active FROM glossary_profiles ORDER BY id ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(GlossaryProfile {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    is_active: r.get::<_, i64>(2)? != 0,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn glossary_create_profile(&self, name: &str) -> Result<i64> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            anyhow::bail!("glossary profile name cannot be empty");
        }
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO glossary_profiles (name, is_active) VALUES (?1, 0)",
            params![trimmed],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn glossary_delete_profile(&self, id: i64) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM glossary_profiles WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn glossary_set_active_profile(&self, id: Option<i64>) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute("UPDATE glossary_profiles SET is_active = 0", [])?;
        if let Some(pid) = id {
            tx.execute(
                "UPDATE glossary_profiles SET is_active = 1 WHERE id = ?1",
                params![pid],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn glossary_list_terms(&self, profile_id: i64) -> Result<Vec<GlossaryTermRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, profile_id, source_term, target_term, note, enabled
             FROM glossary_terms WHERE profile_id = ?1 ORDER BY id ASC",
        )?;
        let rows = stmt
            .query_map(params![profile_id], |r| {
                Ok(GlossaryTermRecord {
                    id: r.get(0)?,
                    profile_id: r.get(1)?,
                    source_term: r.get(2)?,
                    target_term: r.get(3)?,
                    note: r.get(4)?,
                    enabled: r.get::<_, i64>(5)? != 0,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn glossary_add_term(
        &self,
        profile_id: i64,
        source: &str,
        target: &str,
        note: Option<&str>,
    ) -> Result<i64> {
        let src = source.trim();
        let tgt = target.trim();
        if src.is_empty() || tgt.is_empty() {
            anyhow::bail!("glossary source and target terms cannot be empty");
        }
        let clean_note = note.map(str::trim).filter(|s| !s.is_empty());
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO glossary_terms (profile_id, source_term, target_term, note, enabled)
             VALUES (?1, ?2, ?3, ?4, 1)",
            params![profile_id, src, tgt, clean_note],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn glossary_delete_term(&self, term_id: i64) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM glossary_terms WHERE id = ?1", params![term_id])?;
        Ok(())
    }

    pub fn active_glossary_terms(&self) -> Result<Vec<GlossaryEntry>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT t.source_term, t.target_term, t.note
             FROM glossary_terms t
             JOIN glossary_profiles p ON p.id = t.profile_id
             WHERE p.is_active = 1 AND t.enabled = 1
             ORDER BY t.id ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(GlossaryEntry {
                    source_term: r.get(0)?,
                    target_term: r.get(1)?,
                    note: r.get(2)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// SHA-256 digest of all active enabled glossary terms for cache invalidation.
    pub fn active_glossary_signature(&self) -> Result<String> {
        let terms = self.active_glossary_terms()?;
        let mut h = Sha256::new();
        for t in terms {
            h.update(t.source_term.as_bytes());
            h.update(b"\0");
            h.update(t.target_term.as_bytes());
            h.update(b"\0");
            if let Some(note) = &t.note {
                h.update(note.as_bytes());
            }
            h.update(b"\n");
        }
        Ok(hex::encode(h.finalize()))
    }
}

fn map_history_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<HistoryRecord> {
    Ok(HistoryRecord {
        id: r.get(0)?,
        source_text: r.get(1)?,
        translated_text: r.get(2)?,
        source_lang: r.get(3)?,
        target_lang: r.get(4)?,
        backend_id: r.get(5)?,
        mode: r.get(6)?,
        is_vlm: r.get::<_, i64>(7)? != 0,
        created_at: r.get(8)?,
    })
}

fn make_cache_key(
    backend_id: &str,
    source_lang: &str,
    target_lang: &str,
    glossary_sig: &str,
    text: &str,
) -> String {
    let mut h = Sha256::new();
    h.update(backend_id.as_bytes());
    h.update(b"\0");
    h.update(source_lang.as_bytes());
    h.update(b"\0");
    h.update(target_lang.as_bytes());
    h.update(b"\0");
    h.update(glossary_sig.as_bytes());
    h.update(b"\0");
    h.update(text.as_bytes());
    hex::encode(h.finalize())
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn cache_and_history_roundtrip() {
        let dir = tempdir().unwrap();
        let db = StorageDb::open(&dir.path().join("waylens.db")).unwrap();

        assert!(
            db.cache_get("free-google", "en", "zh-CN", "", "Hello")
                .unwrap()
                .is_none()
        );
        db.cache_put(CachePut {
            backend_id: "free-google",
            source_lang: "en",
            target_lang: "zh-CN",
            glossary_sig: "",
            text: "Hello",
            translated_text: "你好",
            detected_source_lang: Some("en"),
        })
        .unwrap();
        assert_eq!(db.cache_count().unwrap(), 1);

        let hit = db
            .cache_get("free-google", "en", "zh-CN", "", "Hello")
            .unwrap()
            .unwrap();
        assert_eq!(hit.0, "你好");
        assert_eq!(hit.1.as_deref(), Some("en"));

        db.cache_clear().unwrap();
        assert_eq!(db.cache_count().unwrap(), 0);

        db.history_insert(NewHistory {
            source_text: "Hello",
            translated_text: "你好",
            source_lang: "en",
            target_lang: "zh-CN",
            backend_id: "free-google",
            mode: "capture",
            is_vlm: false,
        })
        .unwrap();
        db.history_insert(NewHistory {
            source_text: "Goodbye",
            translated_text: "再见",
            source_lang: "en",
            target_lang: "zh-CN",
            backend_id: "free-google",
            mode: "watch",
            is_vlm: false,
        })
        .unwrap();
        let recent = db.history_recent(10).unwrap();
        assert_eq!(recent.len(), 2);

        let filtered = db.history_search("再见", 10).unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].source_text, "Goodbye");

        db.history_delete(filtered[0].id).unwrap();
        assert_eq!(db.history_recent(10).unwrap().len(), 1);

        db.history_clear().unwrap();
        assert_eq!(db.history_recent(10).unwrap().len(), 0);
    }

    #[test]
    fn glossary_crud_and_signature_invalidation() {
        let dir = tempdir().unwrap();
        let db = StorageDb::open(&dir.path().join("waylens.db")).unwrap();

        let sig_empty = db.active_glossary_signature().unwrap();
        let pid = db.glossary_create_profile("VisualNovel").unwrap();
        db.glossary_set_active_profile(Some(pid)).unwrap();

        let profiles = db.glossary_list_profiles().unwrap();
        assert_eq!(profiles.len(), 1);
        assert!(profiles[0].is_active);

        let tid = db
            .glossary_add_term(pid, "桜", "小樱", Some("女主"))
            .unwrap();
        assert_eq!(db.glossary_list_terms(pid).unwrap().len(), 1);
        assert_eq!(db.active_glossary_terms().unwrap().len(), 1);

        let sig_with_term = db.active_glossary_signature().unwrap();
        assert_ne!(sig_empty, sig_with_term);

        db.glossary_delete_term(tid).unwrap();
        assert_eq!(db.active_glossary_signature().unwrap(), sig_empty);

        db.glossary_delete_profile(pid).unwrap();
        assert!(db.glossary_list_profiles().unwrap().is_empty());
    }
}
