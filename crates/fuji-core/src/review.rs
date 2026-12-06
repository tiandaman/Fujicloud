//! Changes from other PCs, held for a look before they're applied.
//!
//! When a scan finds that another PC (or Lightroom) changed a photo's
//! rating, pick, colour label, favourite or albums in its sidecar, or that
//! a photo's file has gone (deleted elsewhere), and reviewing is on, the
//! change is held here instead of applied. Each can then be applied, or
//! rejected: a rejected change keeps this PC's marks, and a rejected
//! deletion brings the file back from the library folder's trash.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use crate::db::Library;
use crate::xmp::Tags;
use crate::{Error, Kind};

pub(crate) const TABLES: &str = r#"
CREATE TABLE IF NOT EXISTS sync_review (
    photo_id  INTEGER PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
    removed   INTEGER NOT NULL,
    rating    INTEGER NOT NULL DEFAULT 0,
    label     TEXT,
    flag      INTEGER NOT NULL DEFAULT 0,
    favorite  INTEGER NOT NULL DEFAULT 0,
    albums    TEXT NOT NULL DEFAULT '[]',
    xmp_mtime INTEGER NOT NULL DEFAULT 0,
    found_at  INTEGER NOT NULL DEFAULT (unixepoch())
);
"#;

/// Columns added since: which PC made the change, and when.
pub(crate) fn migrate(conn: &rusqlite::Connection) -> Result<(), Error> {
    let have: Vec<String> = conn
        .prepare("SELECT name FROM pragma_table_info('sync_review')")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for (name, decl) in [("by_name", "TEXT"), ("by_at", "INTEGER")] {
        if !have.iter().any(|c| c == name) {
            conn.execute_batch(&format!("ALTER TABLE sync_review ADD COLUMN {name} {decl}"))?;
        }
    }
    Ok(())
}

/// What someone sets on a photo themselves.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Marks {
    pub rating: i32,
    /// `1` pick, `-1` reject.
    pub flag: i32,
    pub label: Option<String>,
    pub favorite: bool,
    pub albums: Vec<String>,
}

impl Marks {
    pub fn of(tags: &Tags) -> Marks {
        let mut albums: Vec<String> = tags.albums.iter().map(|a| a.trim().to_owned()).collect();
        albums.sort_by_key(|a| a.to_lowercase());
        albums.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        Marks {
            rating: tags.rating.clamp(0, 5),
            flag: tags.flag.clamp(-1, 1),
            label: tags.label.clone().filter(|l| !l.trim().is_empty()),
            favorite: tags.favorite,
            albums,
        }
    }

    /// Two PCs' marks brought together, field by field. `base` is what both
    /// last agreed on; whatever `latest` changed since wins, and the rest
    /// is as `other` has it. So stars set on one PC and an album added on
    /// another both survive; where both changed the same thing, the latest
    /// does. Albums merge by album: `latest`'s additions and removals are
    /// made to `other`'s list.
    pub fn merge3(base: &Marks, latest: &Marks, other: &Marks) -> Marks {
        fn pick<T: PartialEq + Clone>(base: &T, latest: &T, other: &T) -> T {
            if latest != base { latest } else { other }.clone()
        }
        let has = |list: &[String], a: &str| list.iter().any(|b| b.eq_ignore_ascii_case(a));
        let mut albums: Vec<String> = other
            .albums
            .iter()
            // Taken out by `latest`.
            .filter(|a| !(has(&base.albums, a) && !has(&latest.albums, a)))
            .cloned()
            .collect();
        for a in &latest.albums {
            if !has(&base.albums, a) && !has(&albums, a) {
                albums.push(a.clone());
            }
        }
        albums.sort_by_key(|a| a.to_lowercase());
        Marks {
            rating: pick(&base.rating, &latest.rating, &other.rating),
            flag: pick(&base.flag, &latest.flag, &other.flag),
            label: pick(&base.label, &latest.label, &other.label),
            favorite: pick(&base.favorite, &latest.favorite, &other.favorite),
            albums,
        }
    }

    /// These marks on a photo's tags.
    pub(crate) fn onto(&self, tags: Tags) -> Tags {
        Tags {
            rating: self.rating,
            flag: self.flag,
            label: self.label.clone(),
            favorite: self.favorite,
            albums: self.albums.clone(),
            ..tags
        }
    }
}

/// One held change, for the overview.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    pub id: i64,
    pub name: String,
    pub folder: String,
    pub kind: Kind,
    pub taken_at: Option<i64>,
    /// The file is gone: deleted, or moved away, on another PC.
    pub removed: bool,
    /// For a deletion: the file is in the library folder's trash, so
    /// rejecting it can put it back.
    pub restorable: bool,
    /// The marks here now.
    pub before: Marks,
    /// What it would be with the other PC's changes (none for a deletion).
    pub after: Option<Marks>,
    /// Which PC made the change, and when (Unix seconds), where known.
    pub by: Option<String>,
    pub at: Option<i64>,
    /// The other halves of a RAW+JPEG pair, which share its sidecar and so
    /// this change: decided along with it.
    pub twins: Vec<i64>,
}

/// What resolving held changes is doing: looking in the library folder's
/// trash for what can be put back, then making the changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Step {
    Checking,
    Applying,
}

/// Told how far resolving has got: the step, done so far, and in all.
pub type Progress<'a> = &'a (dyn Fn(Step, usize, usize) + Sync);

/// What resolving a set of changes did.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Resolved {
    pub applied: usize,
    pub kept: usize,
    pub restored: usize,
    /// Names of deleted photos that couldn't be brought back (not in the
    /// library folder's trash); they stay to be decided.
    pub failed: Vec<String>,
}

impl Library {
    /// Whether scans hold changes from other PCs for review rather than
    /// applying them.
    pub fn set_review(&self, on: bool) {
        self.review.store(on, std::sync::atomic::Ordering::Relaxed);
    }

    /// This PC's name, recorded with the changes it makes (by default the
    /// computer's own name).
    pub fn set_device(&self, name: &str) {
        *self.device.lock() = name.to_owned();
    }

    pub fn reviewing(&self) -> bool {
        self.review.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Photos whose files are gone, held rather than forgotten. Photos held
    /// earlier in `source_id` whose files are back are let go.
    /// Marks photos as being deleted by this PC (`on`), or done with.
    pub fn deleting(&self, ids: &[i64], on: bool) {
        let mut deleting = self.deleting.lock();
        for id in ids {
            if on {
                deleting.insert(*id);
            } else {
                deleting.remove(id);
            }
        }
    }

    /// How many are now waiting to be asked about.
    pub fn hold_removed(&self, source_id: i64, gone: &[i64]) -> Result<usize, Error> {
        // Being deleted here: the deletion forgets them itself.
        let gone: Vec<i64> = {
            let deleting = self.deleting.lock();
            gone.iter()
                .copied()
                .filter(|id| !deleting.contains(id))
                .collect()
        };
        let gone = &gone[..];
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                // (Not for a photo deleted meanwhile, as the folder was looked over.)
                "INSERT INTO sync_review (photo_id, removed) SELECT ?1, 1
                 WHERE EXISTS (SELECT 1 FROM photos WHERE id = ?1)
                 ON CONFLICT(photo_id) DO UPDATE SET removed = 1",
            )?;
            for id in gone {
                stmt.execute([id])?;
            }
            let held: Vec<i64> = tx
                .prepare_cached(
                    "SELECT r.photo_id FROM sync_review r JOIN photos p ON p.id = r.photo_id
                     WHERE r.removed = 1 AND p.source_id = ?1",
                )?
                .query_map([source_id], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            let mut back = tx.prepare_cached("DELETE FROM sync_review WHERE photo_id = ?1")?;
            for id in held.iter().filter(|id| !gone.contains(id)) {
                back.execute([id])?;
            }
        }
        tx.commit()?;
        drop(conn);
        let mine = self.let_go_own_deletions(source_id)?;
        Ok(gone.len().saturating_sub(mine))
    }

    /// Photos held as deleted elsewhere that this PC deleted itself (its
    /// name is on them in the library folder's trash): there's nothing to
    /// ask, so they're forgotten. How many.
    pub fn let_go_own_deletions(&self, source_id: i64) -> Result<usize, Error> {
        let held: Vec<(i64, PathBuf)> = {
            let conn = self.conn.lock();
            let mut stmt = conn.prepare_cached(
                "SELECT p.id, p.path FROM sync_review r JOIN photos p ON p.id = r.photo_id
                 WHERE r.removed = 1 AND p.source_id = ?1",
            )?;
            let rows = stmt.query_map([source_id], |r| {
                Ok((r.get(0)?, PathBuf::from(r.get::<_, String>(1)?)))
            })?;
            rows.collect::<Result<_, _>>()?
        };
        if held.is_empty() {
            return Ok(0);
        }
        let Some(root) = self
            .roots()?
            .into_iter()
            .find(|(s, _)| *s == source_id)
            .map(|(_, r)| r)
        else {
            return Ok(0);
        };
        let me = self.device.lock().clone();
        let log = crate::discard::deletions(&root);
        let mine: Vec<i64> = held
            .into_iter()
            .filter(|(_, path)| log.get(path).is_some_and(|(by, _)| *by == me))
            .map(|(id, _)| id)
            .collect();
        if !mine.is_empty() {
            log::info!(
                "{} photos this PC deleted were waiting for review; let go",
                mine.len()
            );
            self.remove_photos(&mine)?;
        }
        Ok(mine.len())
    }

    /// Changes another PC saved in sidecars, held: `(photo, their tags,
    /// the sidecar's modified time)`.
    pub fn hold_changes(&self, items: &[(i64, Tags, i64)]) -> Result<(), Error> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO sync_review (photo_id, removed, rating, label, flag, favorite, albums,
                                          xmp_mtime, by_name, by_at)
                 SELECT ?1, 0, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9
                 WHERE EXISTS (SELECT 1 FROM photos WHERE id = ?1)
                 ON CONFLICT(photo_id) DO UPDATE SET removed = 0, rating = ?2, label = ?3,
                   flag = ?4, favorite = ?5, albums = ?6, xmp_mtime = ?7, by_name = ?8, by_at = ?9
                 WHERE removed = 0",
            )?;
            let now = crate::db::unix_now_ms();
            for (id, tags, mtime) in items {
                let mtime = crate::db::settled_time(*mtime, now);
                let m = Marks::of(tags);
                stmt.execute(params![
                    id,
                    m.rating,
                    m.label,
                    m.flag,
                    m.favorite as i64,
                    serde_json::to_string(&m.albums).unwrap_or_else(|_| "[]".into()),
                    mtime,
                    tags.by.as_ref().map(|b| &b.0),
                    tags.by.as_ref().map(|b| b.1)
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Forgets held sidecar changes to these photos: a change made here
    /// since has been saved over them.
    pub(crate) fn drop_held_changes(&self, ids: &[i64]) -> Result<(), Error> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        {
            let mut stmt =
                tx.prepare_cached("DELETE FROM sync_review WHERE photo_id = ?1 AND removed = 0")?;
            for id in ids {
                stmt.execute([id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Whether the library's database reads back sound: none if so, else
    /// what SQLite found wrong. (Reads the whole database: a moment.)
    pub fn quick_check(&self) -> Result<Option<String>, Error> {
        let conn = self.conn.lock();
        let found: Vec<String> = conn
            .prepare("PRAGMA quick_check(5)")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        Ok((found != ["ok"]).then(|| found.join("; ")))
    }

    /// How many photos there are, and how many sidecars are owed a save.
    pub fn counts(&self) -> Result<(usize, usize), Error> {
        let conn = self.conn.lock();
        Ok(conn.query_row(
            "SELECT count(*), coalesce(sum(xmp_dirty <> 0), 0) FROM photos",
            [],
            |r| Ok((r.get::<_, i64>(0)? as usize, r.get::<_, i64>(1)? as usize)),
        )?)
    }

    /// How many changes are waiting.
    pub fn held_count(&self) -> Result<usize, Error> {
        let conn = self.conn.lock();
        Ok(conn.query_row("SELECT count(*) FROM sync_review", [], |r| {
            r.get::<_, i64>(0)
        })? as usize)
    }

    /// The marks set on a photo here.
    pub fn marks(&self, id: i64) -> Result<Marks, Error> {
        let conn = self.conn.lock();
        let mut marks = conn
            .query_row(
                "SELECT rating, flag, label, favorite FROM photos WHERE id = ?1",
                [id],
                |r| {
                    Ok(Marks {
                        rating: r.get(0)?,
                        flag: r.get(1)?,
                        label: r.get(2)?,
                        favorite: r.get::<_, i64>(3)? != 0,
                        albums: Vec::new(),
                    })
                },
            )
            .optional()?
            .ok_or(Error::NotFound(id))?;
        marks.albums = conn
            .prepare_cached(
                "SELECT a.name FROM albums a JOIN album_photos ap ON ap.album_id = a.id
                 WHERE ap.photo_id = ?1 ORDER BY lower(a.name)",
            )?
            .query_map([id], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(marks)
    }

    /// Every held change, newest photo first.
    pub fn held_changes(&self) -> Result<Vec<Change>, Error> {
        Ok(self.held_page(usize::MAX)?.0)
    }

    /// The photos with a held change (both halves of a pair).
    pub fn held_ids(&self) -> Result<Vec<i64>, Error> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached("SELECT photo_id FROM sync_review")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The first `limit` held changes, newest photo first, and how many
    /// there are in all. (Each one shown is looked up in the library
    /// folder's trash, which on a network share takes a moment.)
    pub fn held_page(&self, limit: usize) -> Result<(Vec<Change>, usize), Error> {
        let rows: Vec<(Change, (Marks, Option<Marks>))> = {
            let conn = self.conn.lock();
            let mut stmt = conn.prepare_cached(
                "SELECT p.id, p.name, p.folder, p.kind, p.taken_at, r.removed,
                        r.rating, r.flag, r.label, r.favorite, r.albums, r.by_name, r.by_at,
                        p.xmp_base
                 FROM sync_review r JOIN photos p ON p.id = r.photo_id
                 ORDER BY p.taken_at DESC, p.name",
            )?;
            stmt.query_map([], |r| {
                let change = Change {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    folder: r.get(2)?,
                    kind: Kind::parse(&r.get::<_, String>(3)?).unwrap_or(Kind::Jpeg),
                    taken_at: r.get(4)?,
                    removed: r.get::<_, i64>(5)? != 0,
                    restorable: false,
                    before: Marks::default(),
                    after: None,
                    by: r.get(11)?,
                    at: r.get(12)?,
                    twins: Vec::new(),
                };
                let base: Option<Marks> = r
                    .get::<_, Option<String>>(13)?
                    .and_then(|j| serde_json::from_str(&j).ok());
                let after = Marks {
                    rating: r.get(6)?,
                    flag: r.get(7)?,
                    label: r.get(8)?,
                    favorite: r.get::<_, i64>(9)? != 0,
                    albums: serde_json::from_str(&r.get::<_, String>(10)?).unwrap_or_default(),
                };
                Ok((change, (after, base)))
            })?
            .collect::<Result<_, _>>()?
        };
        // A pair's halves share a sidecar, so one change: shown once, on
        // the picture rather than the RAW.
        let changed: Vec<i64> = rows
            .iter()
            .filter(|(c, _)| !c.removed)
            .map(|(c, _)| c.id)
            .collect();
        let mut merged = std::collections::HashSet::new();
        let mut rows = rows;
        rows.sort_by_key(|(c, _)| (c.removed, is_raw(c.kind), c.id));
        let mut kept = Vec::with_capacity(rows.len());
        for (mut change, after) in rows {
            if merged.contains(&change.id) {
                continue;
            }
            if !change.removed {
                change.twins = self
                    .with_pairs(&[change.id])?
                    .into_iter()
                    .filter(|t| *t != change.id && changed.contains(t))
                    .collect();
                merged.extend(change.twins.iter().copied());
            }
            kept.push((change, after));
        }
        kept.sort_by(|(a, _), (b, _)| {
            b.taken_at
                .cmp(&a.taken_at)
                .then_with(|| a.name.cmp(&b.name))
        });
        let total = kept.len();
        kept.truncate(limit);
        let roots = self.roots()?;
        let removed: Vec<i64> = kept
            .iter()
            .filter(|(c, _)| c.removed)
            .map(|(c, _)| c.id)
            .collect();
        let restorable = self.in_trash(&removed, &roots, &|_, _, _| {})?;
        let mut out = Vec::with_capacity(kept.len());
        let mut log = HashMap::new();
        for (mut change, (theirs, base)) in kept {
            change.before = self.marks(change.id)?;
            if change.removed {
                change.restorable = restorable.contains(&change.id);
                // Who deleted it, if this app did.
                if let Ok(info) = self.file_info(change.id)
                    && let Some((_, root)) = roots.iter().find(|(s, _)| *s == info.source_id)
                    && let Some((by, at)) = log
                        .entry(root.clone())
                        .or_insert_with(|| crate::discard::deletions(root))
                        .get(&info.path)
                {
                    (change.by, change.at) = (Some(by.clone()), Some(*at));
                }
            } else {
                // Only what the other PC changed since both last agreed.
                change.after = Some(match &base {
                    Some(base) => Marks::merge3(base, &theirs, &change.before),
                    None => theirs,
                });
            }
            out.push(change);
        }
        Ok((out, total))
    }

    /// Keeps this PC as it is for every held change: marks stay, and photos
    /// deleted elsewhere are put back from the library folder's trash. One
    /// that isn't in the trash is gone for good, with nothing to put back:
    /// it's taken out of the library rather than left as a photo that can't
    /// be shown.
    pub fn keep_all_held(&self) -> Result<Resolved, Error> {
        self.keep_all_held_with(&|_, _, _| {})
    }

    /// [`Self::keep_all_held`], saying how far it has got.
    pub fn keep_all_held_with(&self, progress: Progress) -> Result<Resolved, Error> {
        let roots = self.roots()?;
        let held = self.held_ids()?;
        let removed: Vec<i64> = held
            .iter()
            .copied()
            .filter(|&id| self.held_removed(id).unwrap_or(false))
            .collect();
        let restorable = self.in_trash(&removed, &roots, progress)?;
        let (gone, keep): (Vec<i64>, Vec<i64>) = held
            .into_iter()
            .partition(|id| removed.contains(id) && !restorable.contains(id));
        self.resolve_held_with(&gone, &keep, progress)
    }

    /// Applies these held changes (`apply`) and rejects those (`reject`).
    pub fn resolve_held(&self, apply: &[i64], reject: &[i64]) -> Result<Resolved, Error> {
        self.resolve_held_with(apply, reject, &|_, _, _| {})
    }

    /// [`Self::resolve_held`], saying how far it has got.
    pub fn resolve_held_with(
        &self,
        apply: &[i64],
        reject: &[i64],
        progress: Progress,
    ) -> Result<Resolved, Error> {
        let mut done = Resolved::default();
        let roots = self.roots()?;
        let accept: HashSet<i64> = apply.iter().copied().collect();
        let total = apply.len() + reject.len();
        // Photos deleted for good, taken out together at the end (one
        // write rather than one each).
        let mut remove = Vec::new();
        // Deletions turned down first: a RAW put back then shares in a
        // change taken for its JPEG.
        for (n, &id) in reject.iter().chain(apply).enumerate() {
            if n.is_multiple_of(10) {
                progress(Step::Applying, n, total);
            }
            let accepted = accept.contains(&id);
            let held = {
                let conn = self.conn.lock();
                conn.query_row(
                    "SELECT r.removed, r.rating, r.flag, r.label, r.favorite, r.albums, r.xmp_mtime
                     FROM sync_review r WHERE r.photo_id = ?1",
                    [id],
                    |r| {
                        Ok((
                            r.get::<_, i64>(0)? != 0,
                            Tags {
                                rating: r.get(1)?,
                                flag: r.get(2)?,
                                label: r.get(3)?,
                                favorite: r.get::<_, i64>(4)? != 0,
                                albums: serde_json::from_str(&r.get::<_, String>(5)?)
                                    .unwrap_or_default(),
                                ..Tags::default()
                            },
                            r.get::<_, i64>(6)?,
                        ))
                    },
                )
                .optional()?
            };
            let Some((removed, tags, mtime)) = held else {
                continue;
            };
            match (removed, accepted) {
                (true, true) => {
                    remove.push(id);
                    done.applied += 1;
                    continue;
                }
                (true, false) => match self.restore(id, &roots) {
                    Ok(true) => done.restored += 1,
                    Ok(false) | Err(_) => {
                        let name = self.file_info(id).map(|f| {
                            f.path
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default()
                        });
                        done.failed.push(name.unwrap_or_default());
                        continue;
                    }
                },
                (false, _) => {
                    // The whole pair shares the sidecar, so the decision.
                    let pair: Vec<i64> = self
                        .with_pairs(&[id])?
                        .into_iter()
                        .filter(|t| *t == id || !self.held_removed(*t).unwrap_or(true))
                        .collect();
                    // What the file holds becomes what both sides last
                    // agreed on; taken, their changes are made here too,
                    // kept, the marks here stay (and this version of the
                    // file isn't asked about again).
                    let theirs = Marks::of(&tags);
                    let mut items = Vec::new();
                    for &t in &pair {
                        let marks = if accepted {
                            let (_, _, base) = self.sidecar_state(&[t])?;
                            Some(match base {
                                Some(base) => Marks::merge3(&base, &theirs, &self.marks(t)?),
                                None => theirs.clone(),
                            })
                        } else {
                            None
                        };
                        items.push(crate::db::Settle {
                            id: t,
                            marks,
                            mtime,
                            base: theirs.clone(),
                            force: true,
                        });
                    }
                    self.settle(&items)?;
                    if accepted {
                        done.applied += 1;
                    } else {
                        done.kept += 1;
                    }
                    let conn = self.conn.lock();
                    for t in &pair {
                        conn.execute(
                            "DELETE FROM sync_review WHERE photo_id = ?1 AND removed = 0",
                            [t],
                        )?;
                    }
                    continue;
                }
            }
            let conn = self.conn.lock();
            conn.execute("DELETE FROM sync_review WHERE photo_id = ?1", [id])?;
        }
        self.remove_photos(&remove)?;
        progress(Step::Applying, total, total);
        Ok(done)
    }

    /// Which of these deleted photos are in their library folder's trash,
    /// so can be put back. Each look is a round trip to the share: a folder
    /// with nothing in the trash rules out all its photos with one look, and
    /// the rest are looked up several at a time.
    fn in_trash(
        &self,
        ids: &[i64],
        roots: &[(i64, PathBuf)],
        progress: Progress,
    ) -> Result<HashSet<i64>, Error> {
        use rayon::prelude::*;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let total = ids.len();
        progress(Step::Checking, 0, total);
        let files: Vec<(i64, &Path, PathBuf, u64, PathBuf)> = ids
            .iter()
            .filter_map(|&id| {
                let info = self.file_info(id).ok()?;
                let (_, root) = roots.iter().find(|(s, _)| *s == info.source_id)?;
                let folder = crate::discard::trash_dir(root)
                    .join(info.path.parent()?.strip_prefix(root).ok()?);
                Some((id, root.as_path(), info.path, info.size, folder))
            })
            .collect();
        let folders: HashSet<&PathBuf> = files.iter().map(|f| &f.4).collect();
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(8)
            .build()
            .map_err(|e| Error::Model(e.to_string()))?;
        let looked = AtomicUsize::new(total - files.len());
        Ok(pool.install(|| {
            let present: HashSet<&PathBuf> =
                folders.into_par_iter().filter(|f| f.is_dir()).collect();
            files
                .par_iter()
                .filter_map(|(id, root, path, size, folder)| {
                    let found = present.contains(folder)
                        && crate::discard::find_in_trash(root, path, Some(*size)).is_some();
                    let n = looked.fetch_add(1, Ordering::Relaxed) + 1;
                    if n.is_multiple_of(10) || n == total {
                        progress(Step::Checking, n, total);
                    }
                    found.then_some(*id)
                })
                .collect()
        }))
    }

    fn held_removed(&self, id: i64) -> Result<bool, Error> {
        let conn = self.conn.lock();
        Ok(conn
            .query_row(
                "SELECT removed FROM sync_review WHERE photo_id = ?1",
                [id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            == Some(1))
    }

    fn roots(&self) -> Result<Vec<(i64, PathBuf)>, Error> {
        Ok(self
            .sources()?
            .into_iter()
            .map(|s| (s.id, PathBuf::from(s.path)))
            .collect())
    }

    /// Where a deleted photo's file is in its library folder's trash.
    /// Puts a deleted photo's file (and its sidecar) back from the trash.
    fn restore(&self, id: i64, roots: &[(i64, PathBuf)]) -> Result<bool, Error> {
        let info = self.file_info(id)?;
        let Some((_, root)) = roots.iter().find(|(s, _)| *s == info.source_id) else {
            return Ok(false);
        };
        let Some(copy) = crate::discard::find_in_trash(root, &info.path, Some(info.size)) else {
            return Ok(false);
        };
        if info.path.exists() {
            return Ok(true);
        }
        move_back(&copy, &info.path)?;
        let sidecar = crate::xmp::sidecar_path(&info.path, info.kind);
        if !sidecar.exists()
            && let Some(copy) = crate::discard::find_in_trash(root, &sidecar, None)
        {
            move_back(&copy, &sidecar)?;
        }
        Ok(true)
    }
}

fn is_raw(kind: Kind) -> bool {
    matches!(kind, Kind::Raf | Kind::Dng)
}

fn move_back(from: &Path, to: &Path) -> Result<(), Error> {
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::rename(from, to)?;
    Ok(())
}
