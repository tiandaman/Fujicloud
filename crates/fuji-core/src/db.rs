//! The library index: a single SQLite file in WAL mode.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::edit::Edit;
use crate::fuji::Recipe;
use crate::geo::Place;
use crate::xmp::Tags;
use crate::{Error, Kind, PhotoMeta};

const TABLES: &str = r#"
CREATE TABLE IF NOT EXISTS sources (
    id    INTEGER PRIMARY KEY,
    path  TEXT NOT NULL UNIQUE,
    label TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS photos (
    id            INTEGER PRIMARY KEY,
    source_id     INTEGER NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    path          TEXT NOT NULL UNIQUE,
    folder        TEXT NOT NULL,
    name          TEXT NOT NULL,
    kind          TEXT NOT NULL,
    pair_key      TEXT NOT NULL,
    size          INTEGER NOT NULL,
    mtime         INTEGER NOT NULL,
    taken_at      INTEGER,
    width         INTEGER NOT NULL DEFAULT 0,
    height        INTEGER NOT NULL DEFAULT 0,
    orientation   INTEGER NOT NULL DEFAULT 1,
    camera        TEXT,
    lens          TEXT,
    focal_length  REAL,
    aperture      REAL,
    shutter       REAL,
    iso           INTEGER,
    exposure_comp REAL,
    film_sim      TEXT,
    grain         TEXT,
    dynamic_range TEXT,
    rating        INTEGER NOT NULL DEFAULT 0,
    flag          INTEGER NOT NULL DEFAULT 0,
    label         TEXT,
    added_at      INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE TABLE IF NOT EXISTS recipes (
    key  TEXT PRIMARY KEY,
    name TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS embeddings (
    photo_id INTEGER PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
    model    TEXT NOT NULL,
    vec      BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS albums (
    id         INTEGER PRIMARY KEY,
    name       TEXT NOT NULL UNIQUE COLLATE NOCASE,
    created_at INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE TABLE IF NOT EXISTS imported (
    path  TEXT PRIMARY KEY,
    size  INTEGER NOT NULL,
    mtime INTEGER NOT NULL,
    dest  TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS album_photos (
    album_id INTEGER NOT NULL REFERENCES albums(id) ON DELETE CASCADE,
    photo_id INTEGER NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
    added_at INTEGER NOT NULL DEFAULT (unixepoch()),
    PRIMARY KEY (album_id, photo_id)
);
"#;

/// Columns added after the first release. Libraries created before them get
/// the columns and a metadata re-read on the next scan.
const ADDED_COLUMNS: &[(&str, &str)] = &[
    ("recipe", "TEXT"),
    ("recipe_key", "TEXT"),
    ("lat", "REAL"),
    ("lon", "REAL"),
    ("altitude", "REAL"),
    ("gps_estimated", "INTEGER NOT NULL DEFAULT 0"),
    ("town", "TEXT"),
    ("region", "TEXT"),
    ("country", "TEXT"),
    ("edit_of", "INTEGER"),
    // Minutes east of UTC of the camera's clock, when the file says.
    ("utc_offset", "INTEGER"),
];

/// Columns added later that hold user data or only matter for new kinds of
/// file, so existing rows don't need their metadata read again.
const ADDED_USER_COLUMNS: &[(&str, &str)] = &[
    ("favorite", "INTEGER NOT NULL DEFAULT 0"),
    // The sidecar's modified time when we last read or wrote it.
    ("xmp_mtime", "INTEGER"),
    // Changed here but not yet saved to the sidecar (e.g. the share was off).
    ("xmp_dirty", "INTEGER NOT NULL DEFAULT 0"),
    // Videos: length in seconds.
    ("duration", "REAL"),
    // The marks the sidecar held at `xmp_mtime` (JSON): what both sides
    // last agreed on, for telling who changed which since.
    ("xmp_base", "TEXT"),
    // Crop, straightening and brightness (JSON, see `edit::Edit`), measured
    // on the upright picture.
    ("edit", "TEXT"),
    // Edited here and not yet in the sidecar: what's in the file mustn't
    // replace it meanwhile.
    ("edit_dirty", "INTEGER NOT NULL DEFAULT 0"),
];

const INDEXES: &str = r#"
CREATE INDEX IF NOT EXISTS photos_source ON photos(source_id);
CREATE INDEX IF NOT EXISTS photos_pair ON photos(pair_key);
CREATE INDEX IF NOT EXISTS photos_recipe ON photos(recipe_key);
"#;

/// Shots this close in time to a geotagged one inherit its location.
const LOCATION_WINDOW_SECS: i64 = 30 * 60;
/// Between two geotagged shots at most this far either side of it…
const STAY_WINDOW_SECS: i64 = 4 * 3600;
/// …and this close together, you stayed in the area: so did the camera.
const STAY_KM: f64 = 1.0;

/// Kilometres between two points (haversine).
fn km_between(a: (f64, f64), b: (f64, f64)) -> f64 {
    let (la1, la2) = (a.0.to_radians(), b.0.to_radians());
    let (dla, dlo) = ((b.0 - a.0).to_radians(), (b.1 - a.1).to_radians());
    let h = (dla / 2.0).sin().powi(2) + la1.cos() * la2.cos() * (dlo / 2.0).sin().powi(2);
    2.0 * 6371.0 * h.sqrt().asin()
}

/// Latitude, longitude, town, region and country.
type Located = (f64, f64, Option<String>, Option<String>, Option<String>);

/// A geotagged shot to borrow a location from, at a time on some clock.
type Anchor<'a> = (i64, &'a Located);

/// The location for a shot at `t`, from `anchors` sorted by time on the same
/// clock: the nearest one within half an hour, or, further away, the nearer
/// of two either side that are close together (you stayed put).
fn borrow<'a>(anchors: &[Anchor<'a>], t: i64) -> Option<&'a Located> {
    let i = anchors.partition_point(|(at, _)| *at < t);
    let before = i.checked_sub(1).and_then(|j| anchors.get(j));
    let after = anchors.get(i);
    let nearest = [before, after]
        .into_iter()
        .flatten()
        .min_by_key(|(at, _)| (at - t).abs())?;
    if (nearest.0 - t).abs() <= LOCATION_WINDOW_SECS {
        return Some(nearest.1);
    }
    let (b, a) = (before?, after?);
    (t - b.0 <= STAY_WINDOW_SECS
        && a.0 - t <= STAY_WINDOW_SECS
        && km_between((b.1.0, b.1.1), (a.1.0, a.1.1)) <= STAY_KM)
        .then_some(nearest.1)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceRow {
    pub id: i64,
    pub path: String,
    pub label: String,
    pub count: i64,
}

/// The compact row the grid needs for every photo. Sorting, filtering and
/// grouping all happen client-side on this list, so it stays lean.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhotoRow {
    pub id: i64,
    pub source_id: i64,
    pub name: String,
    pub folder: String,
    pub kind: Kind,
    pub size: i64,
    pub mtime: i64,
    pub taken_at: Option<i64>,
    pub width: u32,
    pub height: u32,
    pub camera: Option<String>,
    pub lens: Option<String>,
    pub focal_length: Option<f64>,
    pub aperture: Option<f64>,
    pub shutter: Option<f64>,
    pub iso: Option<u32>,
    pub film_sim: Option<String>,
    pub rating: i32,
    pub flag: i32,
    pub label: Option<String>,
    pub added_at: i64,
    /// The other half of a RAW+JPEG pair shot together, if present.
    pub pair_id: Option<i64>,
    pub recipe_key: Option<String>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    /// The position was borrowed from a geotagged shot taken around the same time.
    pub gps_estimated: bool,
    pub town: Option<String>,
    pub region: Option<String>,
    pub country: Option<String>,
    /// For an edit (a Photoshop save or export), the camera original.
    pub edit_of: Option<i64>,
    pub favorite: bool,
    /// Videos: length in seconds.
    pub duration: Option<f64>,
    /// Its crop, straightening and brightness, if it has any. `width` and
    /// `height` are then the edited picture's.
    pub edit: Option<Edit>,
}

/// Everything about one photo, for the info panel.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhotoDetail {
    #[serde(flatten)]
    pub row: PhotoRow,
    pub path: String,
    pub orientation: u16,
    pub exposure_comp: Option<f64>,
    pub altitude: Option<f64>,
    pub recipe: Option<Recipe>,
}

/// A recipe seen in the library, with how many photos used it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecipeRow {
    pub key: String,
    pub name: Option<String>,
    pub recipe: Recipe,
    pub count: i64,
}

/// An album and the photos in it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumRow {
    pub id: i64,
    pub name: String,
    pub created_at: i64,
    pub ids: Vec<i64>,
}

/// A photo's sidecar bookkeeping, for syncing between laptops.
#[derive(Debug, Clone)]
pub struct SidecarRow {
    pub id: i64,
    pub path: PathBuf,
    pub kind: Kind,
    pub sidecar: PathBuf,
    pub xmp_mtime: Option<i64>,
    pub dirty: bool,
    /// The marks the sidecar held when last settled with.
    pub base: Option<crate::review::Marks>,
}

/// Settling a photo with its sidecar: the marks to take (if any), and the
/// file's state (its modified time and the marks in it) to remember.
pub(crate) struct Settle {
    pub id: i64,
    pub marks: Option<crate::review::Marks>,
    pub mtime: i64,
    pub base: crate::review::Marks,
    /// Even over a change made here that isn't saved yet.
    pub force: bool,
}

/// How long (milliseconds) after a sidecar was written its time can't be
/// trusted to change if it's written again, on a drive that keeps times
/// only to the second or two: exFAT and FAT, and some network shares.
const RACY_MS: i64 = 3000;

/// `IMG_4799.JPG` → ("IMG", 4799): a camera's or phone's numbered name.
/// iPhone edited copies (`IMG_E4799`) and app copies (`IMG_4799 (1)`) are
/// numbered with their original.
fn sequence_number(name: &str) -> Option<(String, i64)> {
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    let stem = stem.split(" (").next().unwrap_or(stem);
    let letters: String = stem
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect();
    if letters.is_empty() || letters.len() > 5 {
        return None;
    }
    let rest = stem[letters.len()..].trim_start_matches('_');
    let rest = rest.strip_prefix('E').unwrap_or(rest);
    if !(3..=6).contains(&rest.len()) || !rest.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((letters.to_ascii_uppercase(), rest.parse().ok()?))
}

pub(crate) fn unix_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// The time (milliseconds) to remember a sidecar by. On a drive with
/// coarse times, one written only just now could be written again by
/// another PC without its time changing; remembering it as a moment older
/// has the next scan read it once more, which costs little and misses
/// nothing.
pub(crate) fn settled_time(mtime: i64, now: i64) -> i64 {
    let coarse = mtime % 1000 == 0;
    if mtime > 0 && coarse && (now - mtime).abs() <= RACY_MS {
        mtime - 1
    } else {
        mtime
    }
}

#[derive(Debug, Clone)]
pub struct FileInfo {
    pub path: PathBuf,
    pub kind: Kind,
    pub size: u64,
    pub mtime: i64,
    pub source_id: i64,
}

/// A file found on disk, ready to be indexed.
pub struct NewPhoto {
    pub path: PathBuf,
    pub kind: Kind,
    pub size: u64,
    pub mtime: i64,
    pub meta: PhotoMeta,
    pub place: Option<Place>,
}

/// What a write touched, so the caller can mirror it into XMP sidecars.
#[derive(Debug, Clone)]
pub struct Touched {
    pub id: i64,
    pub path: PathBuf,
    pub kind: Kind,
    pub rating: i32,
    pub label: Option<String>,
}

pub struct Library {
    pub(crate) conn: Mutex<Connection>,
    /// The face and pet models this PC searches with (see
    /// [`Library::use_model`]).
    pub(crate) active_models: Mutex<[Option<String>; 2]>,
    /// Hold changes from other PCs for review (see [`crate::review`]).
    pub(crate) review: std::sync::atomic::AtomicBool,
    /// Pets are filed under a named one more readily (see `people::BOLD_PET`).
    pub(crate) bold_pets: std::sync::atomic::AtomicBool,
    /// This PC's name, recorded with the changes it makes.
    pub(crate) device: Mutex<String>,
    /// Photos this PC is deleting right now: a scan that finds their files
    /// already gone mustn't take that for another PC's doing.
    pub(crate) deleting: Mutex<std::collections::HashSet<i64>>,
}

impl Library {
    pub fn open(path: &Path) -> Result<Self, Error> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self, Error> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self, Error> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA temp_store = MEMORY;
             PRAGMA mmap_size = 268435456;",
        )?;
        conn.execute_batch(TABLES)?;
        conn.execute_batch(crate::people::TABLES)?;
        conn.execute_batch(crate::review::TABLES)?;
        conn.execute_batch(crate::written::TABLES)?;
        conn.execute_batch(crate::junk::TABLES)?;
        crate::review::migrate(&conn)?;
        crate::written::migrate(&conn)?;
        crate::people::migrate(&conn)?;
        migrate(&conn)?;
        conn.execute_batch(INDEXES)?;
        Ok(Self {
            conn: Mutex::new(conn),
            active_models: Mutex::new([None, None]),
            review: std::sync::atomic::AtomicBool::new(false),
            bold_pets: std::sync::atomic::AtomicBool::new(false),
            device: Mutex::new(crate::device_name()),
            deleting: Mutex::new(Default::default()),
        })
    }

    // ---- sources ---------------------------------------------------------

    pub fn add_source(&self, path: &Path) -> Result<SourceRow, Error> {
        let path_str = path.to_string_lossy().into_owned();
        let label = default_label(path);
        let conn = self.conn.lock();
        conn.execute(
            "INSERT OR IGNORE INTO sources (path, label) VALUES (?1, ?2)",
            params![path_str, label],
        )?;
        let id: i64 =
            conn.query_row("SELECT id FROM sources WHERE path = ?1", [&path_str], |r| {
                r.get(0)
            })?;
        drop(conn);
        self.sources()?
            .into_iter()
            .find(|s| s.id == id)
            .ok_or_else(|| Error::NotFound(id))
    }

    pub fn rename_source(&self, id: i64, label: &str) -> Result<(), Error> {
        self.conn.lock().execute(
            "UPDATE sources SET label = ?2 WHERE id = ?1",
            params![id, label],
        )?;
        Ok(())
    }

    pub fn remove_source(&self, id: i64) -> Result<(), Error> {
        self.conn
            .lock()
            .execute("DELETE FROM sources WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn sources(&self) -> Result<Vec<SourceRow>, Error> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT s.id, s.path, s.label, (SELECT count(*) FROM photos p WHERE p.source_id = s.id)
             FROM sources s ORDER BY s.label COLLATE NOCASE",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(SourceRow {
                id: r.get(0)?,
                path: r.get(1)?,
                label: r.get(2)?,
                count: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The source whose folder contains `path`, preferring the deepest match.
    pub fn source_for(&self, path: &Path) -> Result<Option<SourceRow>, Error> {
        Ok(self
            .sources()?
            .into_iter()
            .filter(|s| path.starts_with(&s.path))
            .max_by_key(|s| s.path.len()))
    }

    // ---- indexing --------------------------------------------------------

    pub fn contains(&self, path: &Path) -> Result<bool, Error> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached("SELECT 1 FROM photos WHERE path = ?1")?;
        Ok(stmt.exists([path.to_string_lossy()])?)
    }

    /// `path → (id, size, mtime)` for everything indexed under a source.
    pub fn index_of(&self, source_id: i64) -> Result<HashMap<String, (i64, u64, i64)>, Error> {
        let conn = self.conn.lock();
        let mut stmt =
            conn.prepare_cached("SELECT path, id, size, mtime FROM photos WHERE source_id = ?1")?;
        let rows = stmt.query_map([source_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                (r.get(1)?, r.get::<_, i64>(2)? as u64, r.get(3)?),
            ))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Photos dated by their file's time alone (no date of their own) that
    /// their name or folders date better: see [`crate::pathdate`]. For
    /// libraries indexed before folder dates were read; nothing is read from
    /// disk. Returns how many were re-dated.
    pub fn redate_from_names(&self, source_id: i64, root: &Path) -> Result<usize, Error> {
        let undated: Vec<(i64, String, i64)> = {
            let conn = self.conn.lock();
            let mut stmt = conn.prepare_cached(
                "SELECT id, path, mtime FROM photos WHERE source_id = ?1 AND taken_at = mtime",
            )?;
            stmt.query_map([source_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<Result<_, _>>()?
        };
        let better: Vec<(i64, i64)> = undated
            .into_iter()
            .filter_map(|(id, path, mtime)| {
                let t = crate::pathdate::taken_at(Path::new(&path), Some(root), mtime)?;
                (t != mtime).then_some((id, t))
            })
            .collect();
        if better.is_empty() {
            return Ok(0);
        }
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached("UPDATE photos SET taken_at = ?2 WHERE id = ?1")?;
            for (id, t) in &better {
                stmt.execute(params![id, t])?;
            }
        }
        tx.commit()?;
        Ok(better.len())
    }

    /// Photos dated by their file's time alone (the day they were copied or
    /// synced): the date written into the file itself, where it has one
    /// that the first look missed. Reads each such photo's first megabyte.
    /// Returns how many were re-dated.
    pub fn redate_from_files(&self, source_id: i64) -> Result<usize, Error> {
        let undated: Vec<(i64, String)> = {
            let conn = self.conn.lock();
            let mut stmt = conn.prepare_cached(
                "SELECT id, path FROM photos
                 WHERE source_id = ?1 AND taken_at = mtime AND kind <> 'video'",
            )?;
            stmt.query_map([source_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?
        };
        let better: Vec<(i64, i64)> = undated
            .into_iter()
            .filter_map(|(id, path)| Some((id, crate::meta::embedded_date(Path::new(&path))?)))
            .collect();
        self.set_dates(&better)
    }

    /// Photos still dated by their file's time, named in a camera's or
    /// phone's numbered sequence (IMG_4799, DSCF0012), between neighbours
    /// that know their dates: dated between them. An iPhone's screenshots,
    /// saved pictures and edited copies are numbered in the same run as its
    /// photos, so IMG_4800 between IMG_4799 (2pm) and IMG_4801 (3pm) was
    /// made that afternoon, not the day it was synced. Returns how many.
    pub fn redate_from_neighbours(&self, source_id: i64) -> Result<usize, Error> {
        /// How far along the sequence a neighbour may be.
        const REACH: i64 = 25;
        let rows: Vec<(i64, String, String, i64, i64)> = {
            let conn = self.conn.lock();
            let mut stmt = conn.prepare_cached(
                "SELECT id, folder, name, taken_at, mtime FROM photos WHERE source_id = ?1",
            )?;
            stmt.query_map([source_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<Result<_, _>>()?
        };
        // (folder, prefix) → number → date, for the photos that know theirs.
        let mut known: HashMap<(String, String), std::collections::BTreeMap<i64, i64>> =
            HashMap::new();
        let mut undated = Vec::new();
        for (id, folder, name, taken_at, mtime) in rows {
            let Some((prefix, n)) = sequence_number(&name) else {
                continue;
            };
            if taken_at == mtime {
                undated.push((id, (folder, prefix), n));
            } else {
                known
                    .entry((folder, prefix))
                    .or_default()
                    .entry(n)
                    .or_insert(taken_at);
            }
        }
        let better: Vec<(i64, i64)> = undated
            .into_iter()
            .filter_map(|(id, key, n)| {
                let run = known.get(&key)?;
                let before = run.range(n - REACH..n).next_back();
                let after = run.range(n + 1..=n + REACH).next();
                let t = match (before, after) {
                    (Some((&a, &ta)), Some((&b, &tb))) if ta <= tb => {
                        ta + (tb - ta) * (n - a) / (b - a)
                    }
                    // Out of order (a clock changed): the nearer one.
                    (Some((&a, &ta)), Some((&b, &tb))) => {
                        if n - a <= b - n {
                            ta
                        } else {
                            tb
                        }
                    }
                    // One side only: only right next to it.
                    (Some((&a, &ta)), None) if n - a <= 3 => ta,
                    (None, Some((&b, &tb))) if b - n <= 3 => tb,
                    _ => return None,
                };
                Some((id, t))
            })
            .collect();
        self.set_dates(&better)
    }

    fn set_dates(&self, dates: &[(i64, i64)]) -> Result<usize, Error> {
        if dates.is_empty() {
            return Ok(0);
        }
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached("UPDATE photos SET taken_at = ?2 WHERE id = ?1")?;
            for (id, t) in dates {
                stmt.execute(params![id, t])?;
            }
        }
        tx.commit()?;
        Ok(dates.len())
    }

    /// Inserts or refreshes files. User data (rating, flag, label) survives.
    pub fn upsert(&self, source_id: i64, photos: &[NewPhoto]) -> Result<(), Error> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        // Removed from the library while it was being scanned: what the
        // scan found there is let go.
        let there: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM sources WHERE id = ?1)",
            [source_id],
            |r| r.get(0),
        )?;
        if !there {
            return Ok(());
        }
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO photos (source_id, path, folder, name, kind, pair_key, size, mtime, taken_at,
                    width, height, orientation, camera, lens, focal_length, aperture, shutter, iso,
                    exposure_comp, film_sim, grain, dynamic_range, recipe, recipe_key,
                    lat, lon, altitude, gps_estimated, town, region, country, duration, utc_offset)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18,
                    ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, 0, ?28, ?29, ?30, ?31, ?32)
                 ON CONFLICT(path) DO UPDATE SET
                    source_id = excluded.source_id, size = excluded.size, mtime = excluded.mtime,
                    taken_at = excluded.taken_at, width = excluded.width, height = excluded.height,
                    orientation = excluded.orientation, camera = excluded.camera, lens = excluded.lens,
                    focal_length = excluded.focal_length, aperture = excluded.aperture,
                    shutter = excluded.shutter, iso = excluded.iso, exposure_comp = excluded.exposure_comp,
                    film_sim = excluded.film_sim, grain = excluded.grain, dynamic_range = excluded.dynamic_range,
                    recipe = excluded.recipe, recipe_key = excluded.recipe_key,
                    lat = excluded.lat, lon = excluded.lon, altitude = excluded.altitude,
                    gps_estimated = 0, town = excluded.town, region = excluded.region,
                    country = excluded.country, duration = excluded.duration,
                    utc_offset = excluded.utc_offset",
            )?;
            for p in photos {
                let m = &p.meta;
                let folder = p
                    .path
                    .parent()
                    .map(|f| f.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let name = p
                    .path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let recipe_json = m
                    .recipe
                    .as_ref()
                    .and_then(|r| serde_json::to_string(r).ok());
                let recipe_key = m.recipe.as_ref().and_then(Recipe::key);
                stmt.execute(params![
                    source_id,
                    p.path.to_string_lossy(),
                    folder,
                    name,
                    p.kind.as_str(),
                    pair_key(&p.path, p.kind),
                    p.size as i64,
                    p.mtime,
                    m.taken_at,
                    m.width,
                    m.height,
                    m.orientation,
                    m.camera,
                    m.lens,
                    m.focal_length,
                    m.aperture,
                    m.shutter,
                    m.iso,
                    m.exposure_comp,
                    m.film_sim,
                    m.grain,
                    m.dynamic_range,
                    recipe_json,
                    recipe_key,
                    m.lat,
                    m.lon,
                    m.altitude,
                    p.place.as_ref().and_then(|pl| pl.town.clone()),
                    p.place.as_ref().and_then(|pl| pl.region.clone()),
                    p.place.as_ref().map(|pl| pl.country.clone()),
                    m.duration,
                    m.utc_offset,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn remove_photos(&self, ids: &[i64]) -> Result<(), Error> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached("DELETE FROM photos WHERE id = ?1")?;
            for id in ids {
                stmt.execute([id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    // ---- queries ---------------------------------------------------------

    pub fn photos(&self) -> Result<Vec<PhotoRow>, Error> {
        let conn = self.conn.lock();
        // Not those whose files went elsewhere, while that's held for review.
        let mut stmt = conn.prepare_cached(&format!(
            "{ROW_SELECT} FROM photos p
             WHERE p.id NOT IN (SELECT photo_id FROM sync_review WHERE removed = 1)"
        ))?;
        let rows = stmt.query_map([], row_from)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn photo(&self, id: i64) -> Result<PhotoDetail, Error> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(&format!(
            "{ROW_SELECT}, p.path, p.orientation, p.exposure_comp, p.altitude, p.recipe FROM photos p WHERE p.id = ?1"
        ))?;
        stmt.query_row([id], |r| {
            Ok(PhotoDetail {
                row: row_from(r)?,
                path: r.get(ROW_COLUMNS)?,
                orientation: r.get(ROW_COLUMNS + 1)?,
                exposure_comp: r.get(ROW_COLUMNS + 2)?,
                altitude: r.get(ROW_COLUMNS + 3)?,
                recipe: r
                    .get::<_, Option<String>>(ROW_COLUMNS + 4)?
                    .and_then(|json| serde_json::from_str(&json).ok()),
            })
        })
        .optional()?
        .ok_or(Error::NotFound(id))
    }

    /// The minimum needed to serve image bytes: `(path, kind, size, mtime)`.
    pub fn file_of(&self, id: i64) -> Result<(PathBuf, Kind, u64, i64), Error> {
        let conn = self.conn.lock();
        let mut stmt =
            conn.prepare_cached("SELECT path, kind, size, mtime FROM photos WHERE id = ?1")?;
        stmt.query_row([id], |r| {
            Ok((
                PathBuf::from(r.get::<_, String>(0)?),
                Kind::parse(&r.get::<_, String>(1)?).unwrap_or(Kind::Jpeg),
                r.get::<_, i64>(2)? as u64,
                r.get(3)?,
            ))
        })
        .optional()?
        .ok_or(Error::NotFound(id))
    }

    // ---- culling ---------------------------------------------------------

    /// Rates photos. Both halves of a RAW+JPEG pair always move together.
    pub fn set_rating(&self, ids: &[i64], rating: i32) -> Result<Vec<Touched>, Error> {
        self.update_with_pairs(
            ids,
            "rating = ?2",
            rusqlite::types::Value::Integer(rating.clamp(0, 5) as i64),
        )
    }

    /// `1` pick, `-1` reject, `0` clear.
    pub fn set_flag(&self, ids: &[i64], flag: i32) -> Result<Vec<Touched>, Error> {
        self.update_with_pairs(
            ids,
            "flag = ?2",
            rusqlite::types::Value::Integer(flag.clamp(-1, 1) as i64),
        )
    }

    pub fn set_label(&self, ids: &[i64], label: Option<&str>) -> Result<Vec<Touched>, Error> {
        let value = match label {
            Some(l) => rusqlite::types::Value::Text(l.to_owned()),
            None => rusqlite::types::Value::Null,
        };
        self.update_with_pairs(ids, "label = ?2", value)
    }

    fn update_with_pairs(
        &self,
        ids: &[i64],
        set: &str,
        value: rusqlite::types::Value,
    ) -> Result<Vec<Touched>, Error> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let mut touched = Vec::new();
        {
            let mut update = tx.prepare(&format!(
                "UPDATE photos SET {set}, xmp_dirty = 1 WHERE pair_key = (SELECT pair_key FROM photos WHERE id = ?1)"
            ))?;
            let mut select = tx.prepare_cached(
                "SELECT id, path, kind, rating, label FROM photos
                 WHERE pair_key = (SELECT pair_key FROM photos WHERE id = ?1)",
            )?;
            for &id in ids {
                update.execute(params![id, value])?;
                let rows = select.query_map([id], |r| {
                    Ok(Touched {
                        id: r.get(0)?,
                        path: PathBuf::from(r.get::<_, String>(1)?),
                        kind: Kind::parse(&r.get::<_, String>(2)?).unwrap_or(Kind::Jpeg),
                        rating: r.get(3)?,
                        label: r.get(4)?,
                    })
                })?;
                for row in rows {
                    let row = row?;
                    if !touched.iter().any(|t: &Touched| t.id == row.id) {
                        touched.push(row);
                    }
                }
            }
        }
        tx.commit()?;
        Ok(touched)
    }

    pub fn set_favorite(&self, ids: &[i64], favorite: bool) -> Result<Vec<Touched>, Error> {
        self.update_with_pairs(
            ids,
            "favorite = ?2",
            rusqlite::types::Value::Integer(favorite as i64),
        )
    }

    /// `ids` plus the other halves of any RAW+JPEG (or Live Photo) pairs.
    pub fn with_pairs(&self, ids: &[i64]) -> Result<Vec<i64>, Error> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT id FROM photos WHERE pair_key = (SELECT pair_key FROM photos WHERE id = ?1)",
        )?;
        let mut out = Vec::new();
        for &id in ids {
            for row in stmt.query_map([id], |r| r.get::<_, i64>(0))? {
                let row = row?;
                if !out.contains(&row) {
                    out.push(row);
                }
            }
        }
        Ok(out)
    }

    // ---- albums ------------------------------------------------------------

    pub fn albums(&self) -> Result<Vec<AlbumRow>, Error> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT a.id, a.name, a.created_at,
                    (SELECT group_concat(ap.photo_id) FROM album_photos ap WHERE ap.album_id = a.id)
             FROM albums a ORDER BY a.name COLLATE NOCASE",
        )?;
        let rows = stmt.query_map([], |r| {
            let ids: Option<String> = r.get(3)?;
            Ok(AlbumRow {
                id: r.get(0)?,
                name: r.get(1)?,
                created_at: r.get(2)?,
                ids: ids
                    .unwrap_or_default()
                    .split(',')
                    .filter_map(|v| v.parse().ok())
                    .collect(),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Creates an album, or returns the one that already has this name.
    pub fn create_album(&self, name: &str) -> Result<i64, Error> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT OR IGNORE INTO albums (name) VALUES (?1)",
            [name.trim()],
        )?;
        Ok(conn.query_row(
            "SELECT id FROM albums WHERE name = ?1",
            [name.trim()],
            |r| r.get(0),
        )?)
    }

    /// Returns the album's photos, whose sidecars need the new name.
    pub fn rename_album(&self, id: i64, name: &str) -> Result<Vec<i64>, Error> {
        self.conn.lock().execute(
            "UPDATE albums SET name = ?2 WHERE id = ?1",
            params![id, name.trim()],
        )?;
        let members = self.album_members(id)?;
        self.mark_unsaved(&members, true)?;
        Ok(members)
    }

    /// Returns the photos that were in it, whose sidecars need updating.
    pub fn delete_album(&self, id: i64) -> Result<Vec<i64>, Error> {
        let members = self.album_members(id)?;
        self.conn
            .lock()
            .execute("DELETE FROM albums WHERE id = ?1", [id])?;
        self.mark_unsaved(&members, true)?;
        Ok(members)
    }

    /// Adds photos (with their pair halves); returns the ones affected.
    pub fn add_to_album(&self, album: i64, ids: &[i64]) -> Result<Vec<i64>, Error> {
        let ids = self.with_pairs(ids)?;
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR IGNORE INTO album_photos (album_id, photo_id)
                 SELECT ?1, ?2 WHERE EXISTS (SELECT 1 FROM photos WHERE id = ?2)",
            )?;
            for id in &ids {
                stmt.execute(params![album, id])?;
            }
        }
        tx.commit()?;
        drop(conn);
        self.mark_unsaved(&ids, true)?;
        Ok(ids)
    }

    pub fn remove_from_album(&self, album: i64, ids: &[i64]) -> Result<Vec<i64>, Error> {
        let ids = self.with_pairs(ids)?;
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx
                .prepare_cached("DELETE FROM album_photos WHERE album_id = ?1 AND photo_id = ?2")?;
            for id in &ids {
                stmt.execute(params![album, id])?;
            }
        }
        tx.commit()?;
        drop(conn);
        self.mark_unsaved(&ids, true)?;
        Ok(ids)
    }

    fn album_members(&self, album: i64) -> Result<Vec<i64>, Error> {
        let conn = self.conn.lock();
        let mut stmt =
            conn.prepare_cached("SELECT photo_id FROM album_photos WHERE album_id = ?1")?;
        let rows = stmt.query_map([album], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    // ---- imports ----------------------------------------------------------

    /// Whether this inbox file (as it is now) was already copied in.
    pub fn was_imported(&self, path: &Path, size: u64, mtime: i64) -> Result<bool, Error> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT 1 FROM imported WHERE path = ?1 AND size = ?2 AND mtime = ?3",
        )?;
        Ok(stmt.exists(params![path.to_string_lossy(), size as i64, mtime])?)
    }

    pub fn mark_imported(
        &self,
        path: &Path,
        size: u64,
        mtime: i64,
        dest: &Path,
    ) -> Result<(), Error> {
        self.conn.lock().execute(
            "INSERT OR REPLACE INTO imported (path, size, mtime, dest) VALUES (?1, ?2, ?3, ?4)",
            params![
                path.to_string_lossy(),
                size as i64,
                mtime,
                dest.to_string_lossy()
            ],
        )?;
        Ok(())
    }

    // ---- sidecar sync --------------------------------------------------------

    /// What a photo's sidecar should say.
    pub fn tags(&self, id: i64) -> Result<Tags, Error> {
        let conn = self.conn.lock();
        let mut tags = conn
            .query_row(
                "SELECT rating, label, flag, favorite FROM photos WHERE id = ?1",
                [id],
                |r| {
                    Ok(Tags {
                        rating: r.get(0)?,
                        label: r.get(1)?,
                        flag: r.get(2)?,
                        favorite: r.get::<_, i64>(3)? != 0,
                        ..Tags::default()
                    })
                },
            )
            .optional()?
            .ok_or(Error::NotFound(id))?;
        let mut stmt = conn.prepare_cached(
            "SELECT a.name FROM albums a JOIN album_photos ap ON ap.album_id = a.id
             WHERE ap.photo_id = ?1 ORDER BY a.name COLLATE NOCASE",
        )?;
        tags.albums = stmt
            .query_map([id], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        tags.smart = conn
            .query_row(
                "SELECT model, vec FROM embeddings WHERE photo_id = ?1 ORDER BY rowid DESC LIMIT 1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        drop(stmt);
        drop(conn);
        // What the models found, so other PCs needn't look again.
        tags.faces = self.found(id, crate::people::Subject::Person)?;
        tags.pets = self.found(id, crate::people::Subject::Pet)?;
        tags.text = self.text_of(id)?;
        tags.edit = self.stored_edit(id)?;
        Ok(tags)
    }

    // ---- edits -----------------------------------------------------------------

    /// A photo's edit, if it was ever given one (an undone edit counts: the
    /// sidecar is to say so), with what turns it upright and its size.
    fn edit_and_frame(&self, id: i64) -> Result<(Option<Edit>, u16, u32, u32), Error> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT edit, orientation, width, height FROM photos WHERE id = ?1",
            [id],
            |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?
                        .and_then(|j| serde_json::from_str(&j).ok()),
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                ))
            },
        )
        .optional()?
        .ok_or(Error::NotFound(id))
    }

    /// The edit as the sidecar keeps it (see [`Edit::to_stored`]).
    fn stored_edit(&self, id: i64) -> Result<Option<Edit>, Error> {
        let (edit, orientation, width, height) = self.edit_and_frame(id)?;
        Ok(edit.map(|e| e.to_stored(orientation, width, height)))
    }

    /// A photo's edit (none if it has none, or it changes nothing).
    pub fn edit(&self, id: i64) -> Result<Option<Edit>, Error> {
        Ok(self.edit_and_frame(id)?.0.filter(|e| !e.is_neutral()))
    }

    /// Edits these photos (or with a neutral edit, undoes it). Their
    /// sidecars are owed a save.
    pub fn set_edit(&self, ids: &[i64], edit: &Edit) -> Result<(), Error> {
        let json = serde_json::to_string(&edit.clean()).expect("an edit is plain numbers");
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "UPDATE photos SET edit = ?2, edit_dirty = 1,
                 xmp_dirty = CASE WHEN xmp_dirty = 1 THEN 1 ELSE 2 END WHERE id = ?1",
            )?;
            for id in ids {
                stmt.execute(params![id, json])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// An edit read from a photo's sidecar (made on another PC, or in
    /// Lightroom), unless one made here is still to be saved. Whether it
    /// changed anything.
    pub fn import_edit(&self, id: i64, stored: &Edit) -> Result<bool, Error> {
        let (mine, orientation, width, height) = self.edit_and_frame(id)?;
        let theirs = stored.from_stored(orientation, width, height);
        let same = |a: &Edit, b: &Edit| {
            let crops = match (a.crop, b.crop) {
                (Some(x), Some(y)) => x.iter().zip(y).all(|(p, q)| (p - q).abs() < 1e-4),
                (None, None) => true,
                _ => false,
            };
            crops && (a.angle - b.angle).abs() < 0.01 && (a.exposure - b.exposure).abs() < 0.005
        };
        if mine.as_ref().is_some_and(|m| same(m, &theirs)) {
            return Ok(false);
        }
        let json = serde_json::to_string(&theirs).expect("an edit is plain numbers");
        let conn = self.conn.lock();
        let n = conn.execute(
            "UPDATE photos SET edit = ?2 WHERE id = ?1 AND edit_dirty = 0",
            params![id, json],
        )?;
        Ok(n > 0)
    }

    /// Every photo in a source with where its sidecar lives, when we last
    /// saw it change, and whether a change made here is still unsaved.
    pub fn sidecars(&self, source_id: i64) -> Result<Vec<SidecarRow>, Error> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT id, path, kind, xmp_mtime, xmp_dirty, xmp_base FROM photos WHERE source_id = ?1
             AND id NOT IN (SELECT photo_id FROM sync_review WHERE removed = 1)",
        )?;
        let rows = stmt.query_map([source_id], |r| {
            let path = PathBuf::from(r.get::<_, String>(1)?);
            let kind = Kind::parse(&r.get::<_, String>(2)?).unwrap_or(Kind::Jpeg);
            Ok(SidecarRow {
                id: r.get(0)?,
                sidecar: crate::xmp::sidecar_path(&path, kind),
                path,
                kind,
                xmp_mtime: r.get(3)?,
                dirty: r.get::<_, i64>(4)? == 1,
                base: r
                    .get::<_, Option<String>>(5)?
                    .and_then(|j| serde_json::from_str(&j).ok()),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Settles photos with their sidecars: takes the marks given, and
    /// remembers the file's state. A photo with an unsaved change made here
    /// keeps it unless forced (but one never synced takes what it's given:
    /// both sides merged). Returns how many took marks.
    pub(crate) fn settle(&self, items: &[Settle]) -> Result<usize, Error> {
        let now = unix_now_ms();
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let mut applied = 0;
        {
            let mut update = tx.prepare_cached(
                "UPDATE photos SET rating = ?2, label = ?3, flag = ?4, favorite = ?5,
                        xmp_mtime = ?6, xmp_base = ?7
                 WHERE id = ?1 AND (?8 OR xmp_dirty <> 1 OR xmp_mtime IS NULL)",
            )?;
            let mut seen =
                tx.prepare_cached("UPDATE photos SET xmp_mtime = ?2, xmp_base = ?3 WHERE id = ?1")?;
            let mut clear = tx.prepare_cached("DELETE FROM album_photos WHERE photo_id = ?1")?;
            let mut album = tx.prepare_cached("INSERT OR IGNORE INTO albums (name) VALUES (?1)")?;
            let mut join = tx.prepare_cached(
                "INSERT OR IGNORE INTO album_photos (album_id, photo_id)
                 SELECT id, ?2 FROM albums WHERE name = ?1
                   AND EXISTS (SELECT 1 FROM photos WHERE id = ?2)",
            )?;
            for item in items {
                let base = serde_json::to_string(&item.base).unwrap_or_default();
                let mtime = settled_time(item.mtime, now);
                let Some(marks) = &item.marks else {
                    seen.execute(params![item.id, mtime, base])?;
                    continue;
                };
                let changed = update.execute(params![
                    item.id,
                    marks.rating.clamp(0, 5),
                    marks.label,
                    marks.flag.clamp(-1, 1),
                    marks.favorite as i64,
                    mtime,
                    base,
                    item.force
                ])?;
                if changed == 0 {
                    continue;
                }
                applied += 1;
                clear.execute([item.id])?;
                for name in &marks.albums {
                    album.execute([name.trim()])?;
                    join.execute(params![name.trim(), item.id])?;
                }
            }
        }
        tx.commit()?;
        Ok(applied)
    }

    /// These photos' sidecars are saved (nothing more is owed).
    pub(crate) fn clear_unsaved(&self, ids: &[i64]) -> Result<(), Error> {
        let conn = self.conn.lock();
        let mut stmt =
            conn.prepare_cached("UPDATE photos SET xmp_dirty = 0, edit_dirty = 0 WHERE id = ?1")?;
        for id in ids {
            stmt.execute([id])?;
        }
        Ok(())
    }

    /// Records that these photos' sidecars are owed a save. With `marks`,
    /// the stars, pick, label, favourite or albums were changed here, and
    /// win over what the sidecar says; without, only what the models found
    /// is new, and the sidecar's marks are left as they are.
    pub fn mark_unsaved(&self, ids: &[i64], marks: bool) -> Result<(), Error> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "UPDATE photos SET xmp_dirty = CASE WHEN ?2 OR xmp_dirty = 1 THEN 1 ELSE 2 END
                 WHERE id = ?1",
            )?;
            for id in ids {
                stmt.execute(params![id, marks])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Photos whose sidecars are owed a save (the share was off, say).
    pub fn unsaved_sidecars(&self) -> Result<Vec<i64>, Error> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached("SELECT id FROM photos WHERE xmp_dirty <> 0")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Whether any of these photos' marks were changed here since their
    /// sidecar was saved; and when the first one's sidecar was last settled
    /// with, and the marks it held then.
    pub(crate) fn sidecar_state(
        &self,
        ids: &[i64],
    ) -> Result<(bool, Option<i64>, Option<crate::review::Marks>), Error> {
        let conn = self.conn.lock();
        let mut stmt =
            conn.prepare_cached("SELECT xmp_dirty, xmp_mtime, xmp_base FROM photos WHERE id = ?1")?;
        let mut marks = false;
        let mut seen = None;
        let mut base = None;
        for (i, id) in ids.iter().enumerate() {
            if let Some((dirty, mtime, json)) = stmt
                .query_row([id], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, Option<i64>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                })
                .optional()?
            {
                marks |= dirty == 1;
                if i == 0 {
                    seen = mtime;
                    base = json.and_then(|j| serde_json::from_str(&j).ok());
                }
            }
        }
        Ok((marks, seen, base))
    }

    /// Where a photo's file is and which source it belongs to.
    pub fn file_info(&self, id: i64) -> Result<FileInfo, Error> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT path, kind, size, mtime, source_id FROM photos WHERE id = ?1",
        )?;
        stmt.query_row([id], |r| {
            Ok(FileInfo {
                path: PathBuf::from(r.get::<_, String>(0)?),
                kind: Kind::parse(&r.get::<_, String>(1)?).unwrap_or(Kind::Jpeg),
                size: r.get::<_, i64>(2)? as u64,
                mtime: r.get(3)?,
                source_id: r.get(4)?,
            })
        })
        .optional()?
        .ok_or(Error::NotFound(id))
    }

    // ---- recipes -----------------------------------------------------------

    /// Every recipe in the library, most used first. RAW+JPEG pairs count once.
    pub fn recipes(&self) -> Result<Vec<RecipeRow>, Error> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT p.recipe_key, count(DISTINCT p.pair_key), max(p.recipe), r.name
             FROM photos p LEFT JOIN recipes r ON r.key = p.recipe_key
             WHERE p.recipe_key IS NOT NULL AND p.flag <> -1
             GROUP BY p.recipe_key
             ORDER BY 2 DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (key, count, json, name) = row?;
            if let Ok(recipe) = serde_json::from_str(&json) {
                out.push(RecipeRow {
                    key,
                    name,
                    recipe,
                    count,
                });
            }
        }
        Ok(out)
    }

    /// Names a recipe ("My Kodachrome"); `None` goes back to the default name.
    pub fn name_recipe(&self, key: &str, name: Option<&str>) -> Result<(), Error> {
        let conn = self.conn.lock();
        match name.map(str::trim).filter(|n| !n.is_empty()) {
            Some(name) => conn.execute(
                "INSERT INTO recipes (key, name) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET name = excluded.name",
                params![key, name],
            )?,
            None => conn.execute("DELETE FROM recipes WHERE key = ?1", [key])?,
        };
        Ok(())
    }

    // ---- places ------------------------------------------------------------

    /// Gives photos without GPS (most camera shots) a location borrowed from
    /// geotagged ones (the phone's): the nearest in time within half an hour
    /// (location sync can lag or drop out), or, when geotagged shots either
    /// side within a few hours were taken close together, theirs. Clocks
    /// are compared in UTC where both files say their offset, so a camera
    /// left on home time abroad still matches. Clears estimates that no
    /// longer have a source. Returns how many photos have an estimated
    /// location.
    pub fn infer_locations(&self) -> Result<usize, Error> {
        type Loc = Located;
        let mut conn = self.conn.lock();
        type Row = (i64, Option<i64>, Option<i32>, Option<Loc>, bool);
        let rows: Vec<Row> = conn
            .prepare(
                "SELECT id, taken_at, utc_offset, lat, lon, town, region, country, gps_estimated
                 FROM photos",
            )?
            .query_map([], |r| {
                let lat: Option<f64> = r.get(3)?;
                let lon: Option<f64> = r.get(4)?;
                let loc = lat.zip(lon).map(|(lat, lon)| {
                    (
                        lat,
                        lon,
                        r.get(5).ok().flatten(),
                        r.get(6).ok().flatten(),
                        r.get(7).ok().flatten(),
                    )
                });
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    loc,
                    r.get::<_, i64>(8)? != 0,
                ))
            })?
            .collect::<Result<_, _>>()?;

        // Geotagged shots by wall-clock time, and by UTC where known.
        let sources = || {
            rows.iter()
                .filter(|(_, _, _, loc, est)| !est && loc.is_some())
                .filter_map(|(_, t, off, loc, _)| Some((t.as_ref().copied()?, *off, loc.as_ref()?)))
        };
        let mut by_clock: Vec<(i64, &Loc)> = sources().map(|(t, _, loc)| (t, loc)).collect();
        let mut by_utc: Vec<(i64, &Loc)> = sources()
            .filter_map(|(t, off, loc)| Some((t - off? as i64 * 60, loc)))
            .collect();
        let mut zoneless: Vec<(i64, &Loc)> = sources()
            .filter(|(_, off, _)| off.is_none())
            .map(|(t, _, loc)| (t, loc))
            .collect();
        by_clock.sort_by_key(|(t, _)| *t);
        by_utc.sort_by_key(|(t, _)| *t);
        zoneless.sort_by_key(|(t, _)| *t);
        let nearest = |t: i64, offset: Option<i32>| -> Option<&Loc> {
            match offset {
                // Against shots that say their zone, in UTC; against ones
                // that don't, on the wall clock.
                Some(off) => borrow(&by_utc, t - off as i64 * 60).or_else(|| borrow(&zoneless, t)),
                None => borrow(&by_clock, t),
            }
        };

        let tx = conn.transaction()?;
        let mut estimated = 0;
        {
            let mut set = tx.prepare(
                "UPDATE photos SET lat = ?2, lon = ?3, town = ?4, region = ?5, country = ?6, gps_estimated = 1
                 WHERE id = ?1",
            )?;
            let mut clear = tx.prepare(
                "UPDATE photos SET lat = NULL, lon = NULL, town = NULL, region = NULL, country = NULL,
                 gps_estimated = 0 WHERE id = ?1",
            )?;
            for (id, taken, offset, loc, est) in &rows {
                if loc.is_some() && !est {
                    continue;
                }
                match taken.and_then(|t| nearest(t, *offset)) {
                    Some((lat, lon, town, region, country)) => {
                        set.execute(params![id, lat, lon, town, region, country])?;
                        estimated += 1;
                    }
                    None if *est => {
                        clear.execute([id])?;
                    }
                    None => {}
                }
            }
        }
        tx.commit()?;
        Ok(estimated)
    }

    // ---- edits ---------------------------------------------------------------

    /// Links edits to the camera file they were made from, so they can be
    /// compared before/after. An edit sits in the same folder as its original
    /// or one below it (e.g. `Edits/`), and its name starts with the
    /// original's: `DSCF1234.psd`, `DSCF1234.tif`, `DSCF1234-Edit.jpg`,
    /// `DSCF1234_v2.tif`. Edits inherit the original's capture date, camera
    /// settings and place, which Photoshop saves don't always carry. Returns
    /// how many edits are linked.
    pub fn link_edits(&self) -> Result<usize, Error> {
        let mut conn = self.conn.lock();
        let rows: Vec<(i64, String, String, String, Option<i64>)> = conn
            .prepare("SELECT id, folder, name, kind, edit_of FROM photos")?
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<Result<_, _>>()?;

        let stem = |name: &str| {
            Path::new(name)
                .file_stem()
                .map(|s| s.to_string_lossy().to_lowercase())
                .unwrap_or_default()
        };
        let folder_key = |f: &str| f.to_lowercase();
        // Camera originals by (folder, stem); the JPEG is the better "before"
        // than the RAF because it carries the film simulation.
        let mut originals: HashMap<(String, String), (i64, bool)> = HashMap::new();
        for (id, folder, name, kind, _) in &rows {
            let is_jpeg = kind == "jpeg";
            if is_jpeg || matches!(kind.as_str(), "raf" | "heif" | "dng") {
                originals
                    .entry((folder_key(folder), stem(name)))
                    .and_modify(|e| {
                        if is_jpeg && !e.1 {
                            *e = (*id, true);
                        }
                    })
                    .or_insert((*id, is_jpeg));
            }
        }

        let mut links = Vec::new();
        for (id, folder, name, kind, current) in &rows {
            let Some(k) = Kind::parse(kind) else { continue };
            if !(k.is_edit_format() || k == Kind::Jpeg) {
                continue;
            }
            let full = stem(name);
            // Candidate base names, longest first: "dscf1-edit-2" → "dscf1-edit" → "dscf1".
            let mut bases = Vec::new();
            if k.is_edit_format() {
                bases.push(full.clone());
            }
            let mut rest = full.as_str();
            while let Some(i) = rest.rfind(['-', '_', ' ']) {
                rest = &rest[..i];
                if !rest.is_empty() {
                    bases.push(rest.to_owned());
                }
            }
            let here = folder_key(folder);
            let above = Path::new(folder)
                .parent()
                .map(|p| folder_key(&p.to_string_lossy()));
            let original = bases.iter().find_map(|base| {
                originals
                    .get(&(here.clone(), base.clone()))
                    .or_else(|| {
                        above
                            .as_ref()
                            .and_then(|a| originals.get(&(a.clone(), base.clone())))
                    })
                    .map(|o| o.0)
                    .filter(|o| o != id)
            });
            if original != *current {
                links.push((*id, original));
            }
        }

        let tx = conn.transaction()?;
        {
            let mut set = tx.prepare("UPDATE photos SET edit_of = ?2 WHERE id = ?1")?;
            for (id, original) in &links {
                set.execute(params![id, original])?;
            }
            // Photoshop files carry no metadata we read; JPEG exports may have
            // had it stripped. Either way, borrow the original's.
            tx.execute_batch(
                "UPDATE photos AS e SET
                    taken_at = o.taken_at, camera = o.camera, lens = o.lens,
                    focal_length = o.focal_length, aperture = o.aperture, shutter = o.shutter,
                    iso = o.iso, lat = o.lat, lon = o.lon, gps_estimated = o.gps_estimated,
                    town = o.town, region = o.region, country = o.country, utc_offset = o.utc_offset
                 FROM photos AS o
                 WHERE e.edit_of = o.id AND (e.kind IN ('tiff', 'psd') OR e.camera IS NULL)",
            )?;
        }
        tx.commit()?;
        Ok(conn.query_row(
            "SELECT count(*) FROM photos WHERE edit_of IS NOT NULL",
            [],
            |r| r.get::<_, i64>(0),
        )? as usize)
    }

    // ---- smart search embeddings --------------------------------------------

    /// Photos still needing an embedding for `model`, newest first. A RAW or
    /// Live Photo movie stacked under its picture is skipped: the picture
    /// stands for both.
    pub fn missing_embeddings(&self, model: &str) -> Result<Vec<i64>, Error> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT p.id FROM photos p
             WHERE NOT EXISTS (SELECT 1 FROM embeddings e WHERE e.photo_id = p.id AND e.model = ?1)
               AND NOT (p.kind IN ('raf', 'dng', 'video') AND EXISTS
                    (SELECT 1 FROM photos j WHERE j.pair_key = p.pair_key
                       AND j.kind IN ('jpeg', 'heif', 'png')))
             ORDER BY p.taken_at DESC",
        )?;
        let rows = stmt.query_map([model], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Stores embeddings packed by [`crate::search::quantize`].
    pub fn store_embeddings(&self, model: &str, items: &[(i64, Vec<u8>)]) -> Result<(), Error> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO embeddings (photo_id, model, vec) SELECT ?1, ?2, ?3
                 WHERE EXISTS (SELECT 1 FROM photos WHERE id = ?1)",
            )?;
            for (id, blob) in items {
                stmt.execute(params![id, model, blob])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Another PC's smart search description of a photo, unless this one
    /// has its own for that model, or the photo is the hidden half of a pair.
    pub fn import_embedding(&self, id: i64, model: &str, vector: &[u8]) -> Result<bool, Error> {
        let conn = self.conn.lock();
        let n = conn.execute(
            "INSERT OR IGNORE INTO embeddings (photo_id, model, vec)
             SELECT p.id, ?2, ?3 FROM photos p WHERE p.id = ?1
               AND NOT (p.kind IN ('raf', 'dng', 'video') AND EXISTS
                    (SELECT 1 FROM photos j WHERE j.pair_key = p.pair_key
                       AND j.kind IN ('jpeg', 'heif', 'png')))",
            params![id, model, vector],
        )?;
        Ok(n > 0)
    }

    /// `(photo id, packed embedding)` for every indexed photo.
    pub fn embeddings(&self, model: &str) -> Result<Vec<(i64, Vec<u8>)>, Error> {
        let conn = self.conn.lock();
        let mut stmt =
            conn.prepare_cached("SELECT photo_id, vec FROM embeddings WHERE model = ?1")?;
        let rows = stmt.query_map([model], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn embedding_count(&self, model: &str) -> Result<i64, Error> {
        let conn = self.conn.lock();
        Ok(conn.query_row(
            "SELECT count(*) FROM embeddings WHERE model = ?1",
            [model],
            |r| r.get(0),
        )?)
    }
}

const ROW_COLUMNS: usize = 33;
const ROW_SELECT: &str =
    "SELECT p.id, p.source_id, p.name, p.folder, p.kind, p.size, p.mtime, p.taken_at,
    p.width, p.height, p.camera, p.lens, p.focal_length, p.aperture, p.shutter, p.iso, p.film_sim,
    p.rating, p.flag, p.label, p.added_at,
    (SELECT q.id FROM photos q WHERE q.pair_key = p.pair_key AND q.id <> p.id LIMIT 1),
    p.recipe_key, p.lat, p.lon, p.gps_estimated, p.town, p.region, p.country, p.edit_of,
    p.favorite, p.duration, p.edit";

fn row_from(r: &rusqlite::Row) -> rusqlite::Result<PhotoRow> {
    let mut row = plain_row_from(r)?;
    // Laid out as it's shown: cropped.
    if let Some(edit) = &row.edit
        && row.width > 0
        && row.height > 0
    {
        (row.width, row.height) = edit.size(row.width, row.height);
    }
    Ok(row)
}

fn plain_row_from(r: &rusqlite::Row) -> rusqlite::Result<PhotoRow> {
    Ok(PhotoRow {
        id: r.get(0)?,
        source_id: r.get(1)?,
        name: r.get(2)?,
        folder: r.get(3)?,
        kind: Kind::parse(&r.get::<_, String>(4)?).unwrap_or(Kind::Jpeg),
        size: r.get(5)?,
        mtime: r.get(6)?,
        taken_at: r.get(7)?,
        width: r.get(8)?,
        height: r.get(9)?,
        camera: r.get(10)?,
        lens: r.get(11)?,
        focal_length: r.get(12)?,
        aperture: r.get(13)?,
        shutter: r.get(14)?,
        iso: r.get(15)?,
        film_sim: r.get(16)?,
        rating: r.get(17)?,
        flag: r.get(18)?,
        label: r.get(19)?,
        added_at: r.get(20)?,
        pair_id: r.get(21)?,
        recipe_key: r.get(22)?,
        lat: r.get(23)?,
        lon: r.get(24)?,
        gps_estimated: r.get::<_, i64>(25)? != 0,
        town: r.get(26)?,
        region: r.get(27)?,
        country: r.get(28)?,
        edit_of: r.get(29)?,
        favorite: r.get::<_, i64>(30)? != 0,
        duration: r.get(31)?,
        edit: edit_from(r.get(32)?),
    })
}

/// An edit as kept: none if it changes nothing.
fn edit_from(json: Option<String>) -> Option<Edit> {
    json.and_then(|j| serde_json::from_str::<Edit>(&j).ok())
        .filter(|e| !e.is_neutral())
}

fn migrate(conn: &Connection) -> Result<(), Error> {
    let existing: Vec<String> = conn
        .prepare("SELECT name FROM pragma_table_info('photos')")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let mut added = false;
    for (name, decl) in ADDED_COLUMNS {
        if !existing.iter().any(|c| c == name) {
            conn.execute_batch(&format!("ALTER TABLE photos ADD COLUMN {name} {decl}"))?;
            added = true;
        }
    }
    if added {
        // Make the next scan re-read every file's metadata to fill them in.
        conn.execute_batch("UPDATE photos SET mtime = -1")?;
    }
    for (name, decl) in ADDED_USER_COLUMNS {
        if !existing.iter().any(|c| c == name) {
            conn.execute_batch(&format!("ALTER TABLE photos ADD COLUMN {name} {decl}"))?;
        }
    }
    tidy_phone_names(conn)
}

/// Photos read by earlier versions say "Apple iPhone 15 Pro" and "iPhone 15
/// Pro back triple camera 6.86mm f/1.78"; today's say "iPhone 15 Pro".
fn tidy_phone_names(conn: &Connection) -> Result<(), Error> {
    for make in ["Apple ", "Google "] {
        conn.execute(
            "UPDATE photos SET camera = substr(camera, ?2) WHERE camera LIKE ?1 || '%'",
            params![make, make.len() as i64 + 1],
        )?;
    }
    let lenses: Vec<String> = conn
        .prepare(
            "SELECT DISTINCT lens FROM photos
             WHERE lens LIKE '% camera%' AND (lens LIKE '% back %' OR lens LIKE '% front %')",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for lens in lenses {
        let tidy = crate::meta::phone_lens(&lens);
        if tidy != lens {
            conn.execute(
                "UPDATE photos SET lens = ?2 WHERE lens = ?1",
                params![lens, tidy],
            )?;
        }
    }
    Ok(())
}

/// Files the camera shot together share a folder and stem (`DSCF1234.RAF`
/// and `.JPG` or `.HIF`). Edits such as `DSCF1234.psd` share the stem too but
/// are separate photos (linked by `edit_of`), so they get a key of their own.
fn pair_key(path: &Path, kind: Kind) -> String {
    if kind.is_edit_format() {
        path.to_string_lossy().to_lowercase()
    } else {
        path.with_extension("").to_string_lossy().to_lowercase()
    }
}

fn default_label(path: &Path) -> String {
    // `\\SHIELD\Samsung_T7` → "Samsung_T7"; `D:\` → "D:\".
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo(path: &str, kind: Kind) -> NewPhoto {
        NewPhoto {
            path: PathBuf::from(path),
            kind,
            size: 10,
            mtime: 1,
            meta: PhotoMeta {
                width: 600,
                height: 400,
                film_sim: Some("Velvia".into()),
                ..Default::default()
            },
            place: None,
        }
    }

    #[test]
    fn pairs_and_ratings_move_together() {
        let lib = Library::open_in_memory().unwrap();
        let src = lib.add_source(Path::new("/lib")).unwrap();
        lib.upsert(
            src.id,
            &[
                photo("/lib/a/DSCF0001.JPG", Kind::Jpeg),
                photo("/lib/a/DSCF0001.RAF", Kind::Raf),
                photo("/lib/a/DSCF0002.JPG", Kind::Jpeg),
            ],
        )
        .unwrap();

        let rows = lib.photos().unwrap();
        assert_eq!(rows.len(), 3);
        let jpg = rows.iter().find(|r| r.name == "DSCF0001.JPG").unwrap();
        let raf = rows.iter().find(|r| r.name == "DSCF0001.RAF").unwrap();
        assert_eq!(jpg.pair_id, Some(raf.id));
        assert_eq!(raf.pair_id, Some(jpg.id));

        let touched = lib.set_rating(&[jpg.id], 4).unwrap();
        assert_eq!(touched.len(), 2);
        assert!(
            lib.photos()
                .unwrap()
                .iter()
                .filter(|r| r.name.starts_with("DSCF0001"))
                .all(|r| r.rating == 4)
        );

        // Re-indexing keeps the rating.
        lib.upsert(src.id, &[photo("/lib/a/DSCF0001.JPG", Kind::Jpeg)])
            .unwrap();
        assert_eq!(lib.photo(jpg.id).unwrap().row.rating, 4);

        assert_eq!(lib.sources().unwrap()[0].count, 3);
        lib.remove_source(src.id).unwrap();
        assert!(lib.photos().unwrap().is_empty());
        // A scan still under way when it was removed finds nothing to add to.
        lib.upsert(src.id, &[photo("/lib/a/DSCF0002.JPG", Kind::Jpeg)])
            .unwrap();
        assert!(lib.photos().unwrap().is_empty());
    }

    fn shot(path: &str, taken: i64, gps: Option<(f64, f64)>, recipe: Option<Recipe>) -> NewPhoto {
        let mut p = photo(path, Kind::Jpeg);
        p.meta.taken_at = Some(taken);
        p.meta.lat = gps.map(|g| g.0);
        p.meta.lon = gps.map(|g| g.1);
        p.place = gps.and_then(|(lat, lon)| crate::geo::reverse(lat, lon));
        p.meta.recipe = recipe;
        p
    }

    #[test]
    fn recipes_are_grouped_and_nameable() {
        let lib = Library::open_in_memory().unwrap();
        let src = lib.add_source(Path::new("/lib")).unwrap();
        let chrome = Recipe {
            film_sim: Some("Classic Chrome".into()),
            clarity: Some(2),
            ..Default::default()
        };
        let acros = Recipe {
            film_sim: Some("Acros".into()),
            ..Default::default()
        };
        lib.upsert(
            src.id,
            &[
                shot("/lib/1.JPG", 0, None, Some(chrome.clone())),
                shot("/lib/2.JPG", 0, None, Some(chrome.clone())),
                shot("/lib/3.JPG", 0, None, Some(acros)),
                shot("/lib/4.JPG", 0, None, None),
            ],
        )
        .unwrap();
        let recipes = lib.recipes().unwrap();
        assert_eq!(recipes.len(), 2);
        assert_eq!(
            (recipes[0].count, recipes[0].recipe.clone()),
            (2, chrome.clone())
        );

        let key = chrome.key().unwrap();
        lib.name_recipe(&key, Some("  Kodachrome-ish ")).unwrap();
        assert_eq!(
            lib.recipes().unwrap()[0].name.as_deref(),
            Some("Kodachrome-ish")
        );
        lib.name_recipe(&key, None).unwrap();
        assert_eq!(lib.recipes().unwrap()[0].name, None);

        let id = lib
            .photos()
            .unwrap()
            .into_iter()
            .find(|p| p.name == "1.JPG")
            .unwrap()
            .id;
        assert_eq!(lib.photo(id).unwrap().recipe, Some(chrome));
    }

    #[test]
    fn locations_are_borrowed_from_nearby_shots() {
        let lib = Library::open_in_memory().unwrap();
        let src = lib.add_source(Path::new("/lib")).unwrap();
        let kyoto = Some((35.0116, 135.7681));
        lib.upsert(
            src.id,
            &[
                shot("/lib/a.JPG", 10_000, kyoto, None),
                shot("/lib/b.JPG", 10_600, None, None), // 10 min later
                shot("/lib/c.JPG", 20_000, None, None), // hours later
            ],
        )
        .unwrap();
        assert_eq!(lib.infer_locations().unwrap(), 1);
        let rows = lib.photos().unwrap();
        let get = |n: &str| rows.iter().find(|r| r.name == n).unwrap().clone();
        assert!(!get("a.JPG").gps_estimated);
        assert_eq!(get("a.JPG").town.as_deref(), Some("Kyoto"));
        assert!(get("b.JPG").gps_estimated);
        assert_eq!(get("b.JPG").country.as_deref(), Some("JP"));
        assert_eq!(get("c.JPG").lat, None);

        // The source photo disappears: the estimate goes with it.
        lib.remove_photos(&[get("a.JPG").id]).unwrap();
        assert_eq!(lib.infer_locations().unwrap(), 0);
        assert_eq!(
            lib.photos()
                .unwrap()
                .iter()
                .filter(|r| r.lat.is_some())
                .count(),
            0
        );
    }

    /// A camera without GPS between two phone shots taken in one place, hours
    /// apart: it was there too. Between two places, it can't be told.
    #[test]
    fn a_stay_between_two_phone_shots_places_the_camera() {
        let lib = Library::open_in_memory().unwrap();
        let src = lib.add_source(Path::new("/lib")).unwrap();
        let (harbour, nearby) = (Some((64.1500, -21.9500)), Some((64.1530, -21.9450)));
        let vik = Some((63.4186, -19.0060));
        let h = 3600;
        lib.upsert(
            src.id,
            &[
                // A stay: phone shots 2.5 h apart, 400 m apart.
                shot("/lib/phone1.JPG", 10 * h, harbour, None),
                shot("/lib/fuji1.JPG", 11 * h, None, None),
                shot("/lib/fuji2.JPG", 12 * h, None, None),
                shot("/lib/phone2.JPG", 10 * h + 9000, nearby, None),
                // A drive: phone shots far apart; the camera in between can't be placed.
                shot("/lib/phone3.JPG", 20 * h, harbour, None),
                shot("/lib/fuji3.JPG", 21 * h, None, None),
                shot("/lib/phone4.JPG", 22 * h, vik, None),
                // Long after anything: no.
                shot("/lib/fuji4.JPG", 30 * h, None, None),
            ],
        )
        .unwrap();
        lib.infer_locations().unwrap();
        let rows = lib.photos().unwrap();
        let get = |n: &str| rows.iter().find(|r| r.name == n).unwrap().clone();
        assert_eq!(get("fuji1.JPG").lat, Some(64.15), "nearer the first shot");
        assert_eq!(get("fuji2.JPG").lat, Some(64.153), "nearer the second");
        assert!(get("fuji1.JPG").gps_estimated);
        assert_eq!(get("fuji3.JPG").lat, None);
        assert_eq!(get("fuji4.JPG").lat, None);
    }

    /// Abroad with the camera still on home time: matched in UTC when both
    /// files say their offset.
    #[test]
    fn clocks_in_different_zones_are_matched_in_utc() {
        let lib = Library::open_in_memory().unwrap();
        let src = lib.add_source(Path::new("/lib")).unwrap();
        let tokyo = Some((35.6762, 139.6503));
        let mut phone = shot("/lib/IMG_1.HEIC", 100_000 + 14 * 3600, tokyo, None);
        phone.meta.utc_offset = Some(9 * 60);
        // 05:00 UTC on a camera set to Los Angeles (−7 h): 22:00 the day before.
        let mut fuji = shot("/lib/DSCF1.JPG", 100_000 - 2 * 3600 + 10 * 60, None, None);
        fuji.meta.utc_offset = Some(-7 * 60);
        // The same wall-clock time without a zone: 16 h from the phone shot.
        let zoneless = shot("/lib/DSCF2.JPG", 100_000 - 2 * 3600 + 10 * 60, None, None);
        lib.upsert(src.id, &[phone, fuji, zoneless]).unwrap();
        assert_eq!(lib.infer_locations().unwrap(), 1);
        let rows = lib.photos().unwrap();
        let get = |n: &str| rows.iter().find(|r| r.name == n).unwrap().clone();
        assert_eq!(get("DSCF1.JPG").lat, Some(35.6762));
        assert_eq!(get("DSCF1.JPG").country.as_deref(), Some("JP"));
        assert_eq!(get("DSCF2.JPG").lat, None);
    }

    #[test]
    fn embeddings_round_trip_and_skip_stacked_raws() {
        let lib = Library::open_in_memory().unwrap();
        let src = lib.add_source(Path::new("/lib")).unwrap();
        lib.upsert(
            src.id,
            &[
                photo("/lib/DSCF1.JPG", Kind::Jpeg),
                photo("/lib/DSCF1.RAF", Kind::Raf),
                photo("/lib/DSCF2.RAF", Kind::Raf),
            ],
        )
        .unwrap();
        let missing = lib.missing_embeddings("m").unwrap();
        assert_eq!(missing.len(), 2, "the RAF twin of DSCF1.JPG is skipped");
        lib.store_embeddings("m", &[(missing[0], vec![1, 2, 3, 4, 5])])
            .unwrap();
        assert_eq!(
            lib.embeddings("m").unwrap(),
            vec![(missing[0], vec![1, 2, 3, 4, 5])]
        );
        assert_eq!(lib.embedding_count("m").unwrap(), 1);
        assert_eq!(lib.missing_embeddings("m").unwrap().len(), 1);
        assert_eq!(lib.missing_embeddings("other-model").unwrap().len(), 2);
    }

    #[test]
    fn edits_are_linked_to_their_originals() {
        let lib = Library::open_in_memory().unwrap();
        let src = lib.add_source(Path::new("/lib")).unwrap();
        let mut original = photo("/lib/day/DSCF0001.JPG", Kind::Jpeg);
        original.meta.taken_at = Some(1_000);
        original.meta.camera = Some("X-T5".into());
        let files = [
            original,
            photo("/lib/day/DSCF0001.RAF", Kind::Raf),
            photo("/lib/day/DSCF0001.psd", Kind::Psd),
            photo("/lib/day/Edits/DSCF0001-Edit.jpg", Kind::Jpeg),
            photo("/lib/day/DSCF0002.RAF", Kind::Raf),
            photo("/lib/day/DSCF0002_v2-final.tif", Kind::Tiff),
            photo("/lib/day/DSCF0003.JPG", Kind::Jpeg),
            photo("/lib/day/holiday-best.jpg", Kind::Jpeg),
        ];
        lib.upsert(src.id, &files).unwrap();
        assert_eq!(lib.link_edits().unwrap(), 3);

        let rows = lib.photos().unwrap();
        let get = |n: &str| rows.iter().find(|r| r.name == n).unwrap().clone();
        let jpg = get("DSCF0001.JPG");
        // The JPEG (with its film simulation) is the "before", not the RAF.
        assert_eq!(get("DSCF0001.psd").edit_of, Some(jpg.id));
        assert_eq!(get("DSCF0001-Edit.jpg").edit_of, Some(jpg.id));
        assert_eq!(
            get("DSCF0002_v2-final.tif").edit_of,
            Some(get("DSCF0002.RAF").id)
        );
        for n in [
            "DSCF0001.JPG",
            "DSCF0001.RAF",
            "DSCF0002.RAF",
            "DSCF0003.JPG",
            "holiday-best.jpg",
        ] {
            assert_eq!(get(n).edit_of, None, "{n}");
        }
        // A Photoshop save doesn't steal the RAW+JPEG pairing.
        assert_eq!(jpg.pair_id, Some(get("DSCF0001.RAF").id));
        assert_eq!(get("DSCF0001.psd").pair_id, None);
        // Edits borrow the original's capture details.
        assert_eq!(get("DSCF0001.psd").taken_at, Some(1_000));
        assert_eq!(get("DSCF0001.psd").camera.as_deref(), Some("X-T5"));

        // The original goes away: the link goes too.
        lib.remove_photos(&[jpg.id, get("DSCF0001.RAF").id])
            .unwrap();
        lib.link_edits().unwrap();
        assert_eq!(
            lib.photos()
                .unwrap()
                .iter()
                .filter(|r| r.edit_of.is_some())
                .count(),
            1
        );
    }

    #[test]
    fn phones_are_named_by_model_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        {
            let lib = Library::open(&path).unwrap();
            let src = lib.add_source(Path::new("/lib")).unwrap();
            let shot = |name: &str, camera: &str, lens: &str| NewPhoto {
                path: PathBuf::from(format!("/lib/{name}")),
                kind: Kind::Heif,
                size: 1,
                mtime: 1,
                meta: crate::meta::PhotoMeta {
                    camera: Some(camera.into()),
                    lens: Some(lens.into()),
                    ..Default::default()
                },
                place: None,
            };
            // As earlier versions stored them.
            lib.upsert(
                src.id,
                &[
                    shot(
                        "IMG_1.HEIC",
                        "Apple iPhone 15 Pro",
                        "iPhone 15 Pro back triple camera 6.86mm f/1.78",
                    ),
                    shot(
                        "IMG_2.HEIC",
                        "Apple iPhone 15 Pro",
                        "iPhone 15 Pro front camera 2.69mm f/1.9",
                    ),
                    shot("DSCF3.JPG", "X-T5", "XF23mmF1.4 R LM WR"),
                ],
            )
            .unwrap();
        }
        let lib = Library::open(&path).unwrap();
        let names: Vec<(String, String)> = lib
            .photos()
            .unwrap()
            .into_iter()
            .map(|p| (p.camera.unwrap(), p.lens.unwrap()))
            .collect();
        assert_eq!(
            names,
            [
                ("iPhone 15 Pro".into(), "iPhone 15 Pro".into()),
                ("iPhone 15 Pro".into(), "iPhone 15 Pro".into()),
                ("X-T5".into(), "XF23mmF1.4 R LM WR".into()),
            ]
        );
        assert_eq!(
            crate::meta::phone_lens("Pixel 7 back camera 6.81mm f/1.85"),
            "Pixel 7"
        );
        assert_eq!(
            crate::meta::phone_lens("XF16-80mmF4 R OIS WR"),
            "XF16-80mmF4 R OIS WR"
        );
    }

    #[test]
    fn upgrades_a_first_release_library() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        {
            // The schema as shipped in the first release.
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE sources (id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE, label TEXT NOT NULL);
                 CREATE TABLE photos (id INTEGER PRIMARY KEY, source_id INTEGER NOT NULL, path TEXT NOT NULL UNIQUE,
                    folder TEXT NOT NULL, name TEXT NOT NULL, kind TEXT NOT NULL, pair_key TEXT NOT NULL,
                    size INTEGER NOT NULL, mtime INTEGER NOT NULL, taken_at INTEGER,
                    width INTEGER NOT NULL DEFAULT 0, height INTEGER NOT NULL DEFAULT 0,
                    orientation INTEGER NOT NULL DEFAULT 1, camera TEXT, lens TEXT, focal_length REAL,
                    aperture REAL, shutter REAL, iso INTEGER, exposure_comp REAL, film_sim TEXT, grain TEXT,
                    dynamic_range TEXT, rating INTEGER NOT NULL DEFAULT 0, flag INTEGER NOT NULL DEFAULT 0,
                    label TEXT, added_at INTEGER NOT NULL DEFAULT (unixepoch()));
                 INSERT INTO sources VALUES (1, '/lib', 'lib');
                 INSERT INTO photos (source_id, path, folder, name, kind, pair_key, size, mtime, rating)
                    VALUES (1, '/lib/a.JPG', '/lib', 'a.JPG', 'jpeg', '/lib/a', 10, 123, 5);",
            )
            .unwrap();
        }
        let lib = Library::open(&path).unwrap();
        let rows = lib.photos().unwrap();
        assert_eq!(rows[0].rating, 5, "user data survives");
        assert_eq!(rows[0].mtime, -1, "forces a metadata re-read");
        assert_eq!(lib.index_of(1).unwrap()["/lib/a.JPG"].2, -1);
        // Opening again is a no-op.
        drop(lib);
        assert_eq!(Library::open(&path).unwrap().photos().unwrap()[0].mtime, -1);
    }
}

#[cfg(test)]
mod racy_tests {
    use super::settled_time;

    #[test]
    fn coarse_recent_times_are_read_again() {
        let now = 1_700_000_003_500;
        // exFAT: whole seconds, written just now.
        assert_eq!(settled_time(1_700_000_002_000, now), 1_700_000_001_999);
        // The same drive, written a while ago.
        assert_eq!(settled_time(1_699_999_990_000, now), 1_699_999_990_000);
        // NTFS: times to the millisecond change with every write.
        assert_eq!(settled_time(1_700_000_002_417, now), 1_700_000_002_417);
        // No sidecar.
        assert_eq!(settled_time(0, now), 0);
    }
}

#[cfg(test)]
mod neighbour_tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn undated_photos_take_their_neighbours_dates() {
        assert_eq!(sequence_number("IMG_4799.JPG"), Some(("IMG".into(), 4799)));
        assert_eq!(
            sequence_number("IMG_E4799.HEIC"),
            Some(("IMG".into(), 4799))
        );
        assert_eq!(
            sequence_number("IMG_4799 (1).png"),
            Some(("IMG".into(), 4799))
        );
        assert_eq!(sequence_number("DSCF0012.RAF"), Some(("DSCF".into(), 12)));
        assert_eq!(sequence_number("cachedImage.png"), None);
        assert_eq!(sequence_number("joined_video_b2020a.MP4"), None);

        let lib = Library::open_in_memory().unwrap();
        let src = lib.add_source(Path::new("/lib")).unwrap();
        let synced = 1_800_000_000; // the day iCloud copied them
        let photo = |name: &str, taken_at: Option<i64>| NewPhoto {
            path: PathBuf::from(format!("/lib/{name}")),
            kind: Kind::Jpeg,
            size: 1,
            mtime: synced,
            meta: crate::meta::PhotoMeta {
                taken_at: Some(taken_at.unwrap_or(synced)),
                ..Default::default()
            },
            place: None,
        };
        let (two, three) = (1_600_000_000 + 14 * 3600, 1_600_000_000 + 15 * 3600);
        lib.upsert(
            src.id,
            &[
                photo("IMG_4799.JPG", Some(two)),
                photo("IMG_4800.PNG", None),
                photo("IMG_4801.JPG", Some(three)),
                photo("IMG_4900.PNG", None),
                photo("cachedImage.png", None),
            ],
        )
        .unwrap();
        assert_eq!(lib.redate_from_neighbours(src.id).unwrap(), 1);
        let when = |name: &str| {
            lib.photos()
                .unwrap()
                .into_iter()
                .find(|p| p.name == name)
                .unwrap()
                .taken_at
        };
        assert_eq!(when("IMG_4800.PNG"), Some(two + (three - two) / 2));
        // Too far from any dated neighbour, or no number: as it was.
        assert_eq!(when("IMG_4900.PNG"), Some(synced));
        assert_eq!(when("cachedImage.png"), Some(synced));
    }
}
