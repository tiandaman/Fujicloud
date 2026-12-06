mod backup;
mod cpu;
mod faces;
mod lanes;
mod logfile;
mod movies;
mod network;
mod pets;
mod protocol;
mod quiet;
mod reach;
mod settings;
mod sidecars;
mod smart;
mod sync;
mod texts;
mod tray;
mod update;
mod watch;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use fuji_core::db::{AlbumRow, PhotoDetail, PhotoRow, RecipeRow, SourceRow, Touched};
use fuji_core::hardware::{Choice, Hardware, Level};
use fuji_core::people::{FaceRow, PersonRow, Subject};
use fuji_core::thumbs::{self, Size};
use fuji_core::{Kind, Library, discard, dupes, export, ingest, meta, scan, xmp};
use parking_lot::{Mutex, RwLock};
use serde::Serialize;
use settings::Settings;
use tauri::{AppHandle, Emitter, Manager, State};

pub struct AppState {
    pub lib: Library,
    pub cache: thumbs::Cache,
    pub queue: Arc<protocol::Queue>,
    pub settings: RwLock<Settings>,
    settings_path: PathBuf,
    effects: AtomicBool,
    scanning: AtomicBool,
    warming: AtomicBool,
    sync: Mutex<Option<sync::InboxSync>>,
    pub models_dir: PathBuf,
    pub smart: smart::Smart,
    pub reach: reach::Reach,
    pub backup: backup::Backup,
    pub network: network::Network,
    pub faces: faces::Faces,
    pub pets: pets::Pets,
    pub texts: texts::Texts,
    /// The processors, memory and graphics card found at start.
    pub hardware: Hardware,
    /// What the trash held when last listed (source, photo): `/x/<n>`
    /// serves the nth one's thumbnail.
    pub trash: Mutex<Vec<(i64, discard::Trashed)>>,
    /// The movie being converted while the viewer plays it.
    pub movies: movies::Streams,
}

impl AppState {
    /// How big a model each analysis uses on this PC.
    pub fn level(&self) -> Level {
        self.hardware.level(self.settings.read().models)
    }
}

type Shared<'a> = State<'a, Arc<AppState>>;
type CmdResult<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Refuses to touch a file whose source is offline (it would hang for half
/// a minute and then fail anyway).
fn reachable(state: &AppState, path: &Path) -> CmdResult<()> {
    if !state.reach.covers(path) {
        return Ok(());
    }
    let label = state
        .lib
        .source_for(path)
        .ok()
        .flatten()
        .map_or_else(|| "its folder".to_owned(), |s| s.label);
    Err(format!(
        "{label} can't be reached right now. Is the drive, or the device it's on, switched on?"
    ))
}

// ---- library ---------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Bootstrap {
    /// e.g. "0.2.29": installers built by CI carry their build number.
    version: String,
    sources: Vec<SourceInfo>,
    settings: Settings,
    effects: bool,
    editor: Option<String>,
    smart: smart::Status,
    backup: backup::Status,
    network: network::Status,
    faces: faces::Status,
    pets: pets::Status,
    texts: texts::Status,
    models: Models,
}

/// The PC's hardware and the size of model it gets.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Models {
    hardware: Hardware,
    level: Level,
    /// What Automatic would choose here.
    recommended: Level,
    /// Where each analysis runs on this PC.
    split: cpu::Split,
}

fn models(state: &AppState) -> Models {
    Models {
        hardware: state.hardware.clone(),
        level: state.level(),
        recommended: state.hardware.level(Choice::Auto),
        split: cpu::split(state),
    }
}

// Off the window's own thread, like every command the window waits on as it
// opens: the library may be busy with a scan or a search, and the window
// must stay responsive meanwhile.
#[tauri::command(async)]
fn bootstrap(app: AppHandle, state: Shared) -> CmdResult<Bootstrap> {
    log::info!("window opened");
    let settings = state.settings.read().clone();
    let editor = settings
        .editor_path
        .clone()
        .or_else(settings::find_photoshop);
    Ok(Bootstrap {
        version: app.package_info().version.to_string(),
        sources: sources(&state)?,
        settings,
        effects: state.effects.load(Ordering::Relaxed),
        editor: editor.map(|p| p.to_string_lossy().into_owned()),
        smart: state.smart.status(&state),
        backup: state.backup.status(&state),
        network: state.network.status(&state),
        faces: state.faces.status(&state),
        pets: state.pets.status(&state),
        texts: state.texts.status(&state),
        models: models(&state),
    })
}

#[tauri::command]
async fn list_photos(state: Shared<'_>) -> CmdResult<Vec<PhotoRow>> {
    state.lib.photos().map_err(err)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SourceInfo {
    #[serde(flatten)]
    row: SourceRow,
    /// Can't be reached right now; its photos browse from the cache.
    offline: bool,
}

fn sources(state: &AppState) -> CmdResult<Vec<SourceInfo>> {
    Ok(state
        .lib
        .sources()
        .map_err(err)?
        .into_iter()
        .map(|row| SourceInfo {
            offline: state.reach.is_offline(row.id),
            row,
        })
        .collect())
}

#[tauri::command(async)]
fn list_sources(state: Shared) -> CmdResult<Vec<SourceInfo>> {
    sources(&state)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DetailWithExif {
    #[serde(flatten)]
    detail: PhotoDetail,
    exif: Vec<(String, String)>,
}

#[tauri::command]
async fn photo_detail(state: Shared<'_>, id: i64) -> CmdResult<DetailWithExif> {
    let detail = state.lib.photo(id).map_err(err)?;
    let path = PathBuf::from(&detail.path);
    let kind = detail.row.kind;
    if state.reach.covers(&path) {
        return Ok(DetailWithExif {
            detail,
            exif: Vec::new(),
        });
    }
    // Reading EXIF touches the network share, so keep it off the IPC thread.
    let exif = tauri::async_runtime::spawn_blocking(move || {
        meta::all_fields(&path, kind).unwrap_or_default()
    })
    .await
    .map_err(err)?;
    Ok(DetailWithExif { detail, exif })
}

#[tauri::command]
fn add_source(app: AppHandle, state: Shared, path: String) -> CmdResult<SourceInfo> {
    let path = PathBuf::from(path.trim());
    if !path.is_dir() {
        return Err(format!(
            "Can't reach {}. Is the drive shared and online?",
            path.display()
        ));
    }
    let row = state.lib.add_source(&path).map_err(err)?;
    spawn_scan(app, state.inner().clone());
    Ok(SourceInfo {
        row,
        offline: false,
    })
}

#[tauri::command]
fn remove_source(app: AppHandle, state: Shared, id: i64) -> CmdResult<()> {
    state.lib.remove_source(id).map_err(err)?;
    let _ = app.emit("library-changed", ());
    Ok(())
}

#[tauri::command]
fn rename_source(state: Shared, id: i64, label: String) -> CmdResult<()> {
    state.lib.rename_source(id, label.trim()).map_err(err)
}

/// Looks at whether each drive answers now, rather than at the next round.
#[tauri::command]
fn check_drives() {
    reach::look_now();
}

#[tauri::command]
fn rescan(app: AppHandle, state: Shared) {
    spawn_scan(app, state.inner().clone());
}

/// Rescans every source in the background, then warms the thumbnail cache.
pub(crate) fn spawn_scan(app: AppHandle, state: Arc<AppState>) {
    scan_sources(app, state, false);
}

/// Looks over every source as [`spawn_scan`] does, without a progress bar:
/// the regular look for what other PCs changed on the Shield.
pub(crate) fn spawn_quiet_scan(app: AppHandle, state: Arc<AppState>) {
    scan_sources(app, state, true);
}

fn scan_sources(app: AppHandle, state: Arc<AppState>, quiet: bool) {
    if state.scanning.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(move || {
        let sources = state.lib.sources().unwrap_or_default();
        let mut last_refresh = Instant::now();
        for source in &sources {
            // An offline source keeps its photos; it's rescanned when it's back.
            if !reach::check(&app, &state, source.id, Path::new(&source.path)) {
                continue;
            }
            let progress = |p: scan::Progress| {
                if !quiet {
                    let _ = app.emit("scan", (&source.label, &p));
                }
            };
            let refresh = Mutex::new(&mut last_refresh);
            let sidecars = state.settings.read().write_xmp;
            let started = Instant::now();
            let had = source.count;
            let result = fuji_core::guard(|| {
                scan::scan_source(&state.lib, source, sidecars, &|p| {
                    progress(p);
                    // Let the grid fill in progressively on big first scans.
                    let mut last = refresh.lock();
                    if last.elapsed() > Duration::from_millis(1500) {
                        **last = Instant::now();
                        let _ = app.emit("library-changed", ());
                    }
                })
            });
            match result {
                // A regular look that found nothing quickly isn't worth a line.
                Ok(summary)
                    if quiet
                        && summary == scan::Summary::default()
                        && started.elapsed() < Duration::from_secs(15) => {}
                Ok(summary) => {
                    log::info!(
                        "scanned {} in {}: {summary:?}",
                        source.label,
                        reach::span(started.elapsed())
                    );
                    // New photos, from another PC or copied in by hand:
                    // the window says so, unless it's the first look at
                    // a folder just added.
                    if summary.added > 0 && had > 0 {
                        let _ = app.emit("photos-arrived", (&source.label, summary.added));
                    }
                }
                Err(e) => {
                    let _ = app.emit("scan-error", format!("{}: {e}", source.label));
                }
            }
        }
        state.scanning.store(false, Ordering::Release);
        let _ = app.emit("scan-done", ());
        // Changes from other PCs waiting for a look.
        if let Ok(n) = state.lib.held_count()
            && n > 0
        {
            let _ = app.emit("sync-review", n);
        }
        let _ = app.emit("library-changed", ());
        smart::spawn(app.clone(), state.clone());
        faces::spawn(app.clone(), state.clone());
        pets::spawn(app.clone(), state.clone());
        texts::spawn(app.clone(), state.clone());
        spawn_warm(app, state);
    });
}

#[derive(Clone, Serialize)]
struct Warm {
    done: usize,
    total: usize,
}

/// Pre-builds grid thumbnails on the low-priority lane so scrolling is
/// instant even through parts of the library you haven't visited yet.
fn spawn_warm(app: AppHandle, state: Arc<AppState>) {
    if state.warming.swap(true, Ordering::AcqRel) {
        return;
    }
    let photos = state.lib.photos().unwrap_or_default();
    let missing: Vec<i64> = photos
        .iter()
        // A RAW or Live Photo movie stacked under its picture isn't shown in
        // the grid; build its thumbnail on demand rather than pulling it
        // over the network now.
        .filter(|p| !((p.kind.is_raw() || p.kind == Kind::Video) && p.pair_id.is_some()))
        .filter(|p| {
            let path = PathBuf::from(&p.folder).join(&p.name);
            if state.reach.covers(&path) {
                return false;
            }
            let src = thumbs::Source {
                path: &path,
                kind: p.kind,
                size: p.size as u64,
                mtime: p.mtime,
            };
            state.cache.get(&src, Size::Thumb).is_none()
        })
        .map(|p| p.id)
        .collect();
    if missing.is_empty() {
        state.warming.store(false, Ordering::Release);
        return;
    }
    let total = missing.len();
    let done = Arc::new(AtomicUsize::new(0));
    let _ = app.emit("warm", Warm { done: 0, total });
    for id in missing {
        let (app, state, done) = (app.clone(), state.clone(), done.clone());
        state.queue.clone().push(protocol::Lane::Low, move || {
            if let Ok((path, kind, size, mtime)) = state.lib.file_of(id) {
                let src = thumbs::Source {
                    path: &path,
                    kind,
                    size,
                    mtime,
                };
                let _ = state.cache.ensure(&src, Size::Thumb);
            }
            let n = done.fetch_add(1, Ordering::Relaxed) + 1;
            if n % 25 == 0 || n == total {
                let _ = app.emit("warm", Warm { done: n, total });
            }
            if n == total {
                state.warming.store(false, Ordering::Release);
            }
        });
    }
}

// ---- culling ---------------------------------------------------------------

fn mirror_to_xmp(touched: &[Touched]) -> Vec<i64> {
    let ids: Vec<i64> = touched.iter().map(|t| t.id).collect();
    sidecars::save(&ids);
    ids
}

/// Crops, straightens or brightens a photo (and the other half of its
/// RAW+JPEG pair); `None` undoes it. The file is left as it is. Its rows,
/// as they now are.
#[tauri::command]
fn set_edit(
    state: Shared,
    id: i64,
    edit: Option<fuji_core::edit::Edit>,
) -> CmdResult<Vec<fuji_core::db::PhotoRow>> {
    let ids = state.lib.with_pairs(&[id]).map_err(err)?;
    let edit = edit.unwrap_or_default().clean();
    state.lib.set_edit(&ids, &edit).map_err(err)?;
    sidecars::save(&ids);
    ids.iter()
        .map(|&id| state.lib.photo(id).map(|d| d.row).map_err(err))
        .collect()
}

#[tauri::command]
fn set_rating(state: Shared, ids: Vec<i64>, rating: i32) -> CmdResult<Vec<i64>> {
    let touched = state.lib.set_rating(&ids, rating).map_err(err)?;
    Ok(mirror_to_xmp(&touched))
}

#[tauri::command]
fn set_flag(state: Shared, ids: Vec<i64>, flag: i32) -> CmdResult<Vec<i64>> {
    let touched = state.lib.set_flag(&ids, flag).map_err(err)?;
    Ok(mirror_to_xmp(&touched))
}

#[tauri::command]
fn set_label(state: Shared, ids: Vec<i64>, label: Option<String>) -> CmdResult<Vec<i64>> {
    let touched = state.lib.set_label(&ids, label.as_deref()).map_err(err)?;
    Ok(mirror_to_xmp(&touched))
}

#[tauri::command]
fn set_favorite(state: Shared, ids: Vec<i64>, favorite: bool) -> CmdResult<Vec<i64>> {
    let touched = state.lib.set_favorite(&ids, favorite).map_err(err)?;
    Ok(mirror_to_xmp(&touched))
}

// ---- albums ----------------------------------------------------------------

#[tauri::command(async)]
fn list_albums(state: Shared) -> CmdResult<Vec<AlbumRow>> {
    state.lib.albums().map_err(err)
}

/// Creates an album (or finds the one with that name) and adds `ids` to it.
#[tauri::command]
fn create_album(state: Shared, name: String, ids: Vec<i64>) -> CmdResult<i64> {
    let name = name.trim();
    if name.is_empty() {
        return Err("An album needs a name".into());
    }
    let id = state.lib.create_album(name).map_err(err)?;
    sidecars::save(&state.lib.add_to_album(id, &ids).map_err(err)?);
    Ok(id)
}

#[tauri::command]
fn rename_album(state: Shared, id: i64, name: String) -> CmdResult<()> {
    if name.trim().is_empty() {
        return Err("An album needs a name".into());
    }
    sidecars::save(&state.lib.rename_album(id, &name).map_err(err)?);
    Ok(())
}

#[tauri::command]
fn delete_album(state: Shared, id: i64) -> CmdResult<()> {
    sidecars::save(&state.lib.delete_album(id).map_err(err)?);
    Ok(())
}

#[tauri::command]
fn add_to_album(state: Shared, id: i64, ids: Vec<i64>) -> CmdResult<()> {
    sidecars::save(&state.lib.add_to_album(id, &ids).map_err(err)?);
    Ok(())
}

#[tauri::command]
fn remove_from_album(state: Shared, id: i64, ids: Vec<i64>) -> CmdResult<()> {
    sidecars::save(&state.lib.remove_from_album(id, &ids).map_err(err)?);
    Ok(())
}

/// Copies of the same file, and near-identical shots (with smart search).
#[tauri::command]
async fn find_duplicates(app: AppHandle, state: Shared<'_>) -> CmdResult<Vec<dupes::Group>> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _ = app.emit("dupes-progress", DupesProgress::starting());
        let rows = state.lib.photos().map_err(err)?;
        let index = state.smart.vectors(&state);
        let checksum = |path: &Path| {
            // Reading a file on a share that's gone would hang.
            (!state.reach.covers(path))
                .then(|| ingest::checksum(path).ok())
                .flatten()
        };
        let near = smart::model(&state).near_duplicate;
        // Photos smart search finds alike are compared picture to picture,
        // from their thumbnails.
        let look = |id: i64| match smart::thumbnail(&state, id) {
            smart::Thumb::Ready(jpeg) => {
                dupes::Look::of(&fuji_core::thumbs::decode_rendition(&jpeg, 512).ok()?)
            }
            _ => None,
        };
        // Told a few times a second at most, and at each step's end.
        let told = Mutex::new(std::time::Instant::now());
        let progress = |step: dupes::Step, done: usize, total: usize| {
            let mut last = told.lock();
            if done == 0 || done == total || last.elapsed() >= Duration::from_millis(250) {
                *last = std::time::Instant::now();
                let step = match step {
                    dupes::Step::Files => "files",
                    dupes::Step::Pictures => "pictures",
                };
                let _ = app.emit("dupes-progress", DupesProgress { step, done, total });
            }
        };
        Ok(dupes::find(
            &rows,
            index.as_deref().map(|i| (i, near)),
            &look,
            &checksum,
            &progress,
        ))
    })
    .await
    .map_err(err)?
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Deleted {
    /// Photos taken out of the library (RAW+JPEG twins included).
    ids: Vec<i64>,
    /// Where they went: the Recycle Bin, or a library folder's trash.
    places: Vec<String>,
    /// Names of photos that couldn't be moved.
    failed: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Junk {
    id: i64,
    /// `black`, `blank`, `blown`, `blurry` (no sharp edge anywhere), or
    /// `soft` (the smart search model finds it blurry).
    reason: &'static str,
}

#[derive(Clone, Serialize)]
struct JunkProgress {
    /// `measuring` each photo, or `blur`: asking smart search which are
    /// blurred.
    step: &'static str,
    done: usize,
    total: usize,
}

#[derive(Clone, Serialize)]
struct DupesProgress {
    /// `gathering` the library's photos, reading same-size `files`, or
    /// comparing look-alike `pictures`.
    step: &'static str,
    done: usize,
    total: usize,
}

impl DupesProgress {
    fn starting() -> Self {
        Self {
            step: "gathering",
            done: 0,
            total: 0,
        }
    }
}

/// Finds the photos that are probably useless: black, blank, blown-out or
/// blurred. Photos not looked at before are measured now, from their
/// thumbnails (emits `junk-progress`); nothing is changed.
#[tauri::command]
async fn find_junk(app: AppHandle, state: Shared<'_>) -> CmdResult<Vec<Junk>> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        use fuji_core::junk;
        use rayon::prelude::*;
        // One at a time: a second ask waits for the first's work.
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock();
        let todo = state.lib.junk_todo().map_err(err)?;
        let total = todo.len();
        let pool = rayon::ThreadPoolBuilder::new()
            // Asked for and waited on: half the processors.
            .num_threads((state.hardware.processors / 2).max(1))
            .build()
            .map_err(err)?;
        let mut done = 0;
        let _ = app.emit(
            "junk-progress",
            JunkProgress {
                step: "measuring",
                done,
                total,
            },
        );
        for stretch in todo.chunks(200) {
            let found: Vec<(i64, Option<junk::Reason>)> = pool.install(|| {
                stretch
                    .par_iter()
                    .filter_map(|&id| match smart::thumbnail(&state, id) {
                        smart::Thumb::Ready(jpeg) => Some((
                            id,
                            thumbs::decode_rendition(&jpeg, 512)
                                .ok()
                                .and_then(|image| junk::measure(&image))
                                .and_then(|m| junk::verdict(&m)),
                        )),
                        // Looked at once its folder is back.
                        smart::Thumb::Offline => None,
                        smart::Thumb::Failed => Some((id, None)),
                    })
                    .collect()
            });
            state.lib.store_junk(&found).map_err(err)?;
            done += stretch.len();
            let _ = app.emit(
                "junk-progress",
                JunkProgress {
                    step: "measuring",
                    done,
                    total,
                },
            );
        }
        let mut out: Vec<Junk> = state
            .lib
            .junk()
            .map_err(err)?
            .into_iter()
            .map(|(id, reason)| Junk {
                id,
                reason: reason.name(),
            })
            .collect();
        // And those the smart search model finds blurry, of the rest.
        let _ = app.emit(
            "junk-progress",
            JunkProgress {
                step: "blur",
                done: 0,
                total: 0,
            },
        );
        let kept = state.lib.junk_kept().map_err(err)?;
        let have: std::collections::HashSet<i64> = out.iter().map(|j| j.id).collect();
        out.extend(
            state
                .smart
                .blurry(&state)
                .into_iter()
                .filter(|id| !kept.contains(id) && !have.contains(id))
                .map(|id| Junk { id, reason: "soft" }),
        );
        Ok(out)
    })
    .await
    .map_err(err)?
}

/// These photos aren't useless: don't offer them again.
#[tauri::command]
async fn keep_junk(state: Shared<'_>, ids: Vec<i64>) -> CmdResult<()> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.lib.keep_junk(&ids).map_err(err))
        .await
        .map_err(err)?
}

/// Moves photos (and their twins and sidecars) to the Recycle Bin, or for
/// network drives to `.fujicloud-trash` in their library folder.
#[tauri::command]
async fn delete_photos(app: AppHandle, state: Shared<'_>, ids: Vec<i64>) -> CmdResult<Deleted> {
    let state = state.inner().clone();
    let progress = app.clone();
    let last = Mutex::new(std::time::Instant::now() - std::time::Duration::from_secs(1));
    let deleted = tauri::async_runtime::spawn_blocking(move || {
        discard_photos(&state, &ids, &|done, total| {
            let mut last = last.lock();
            if done == 0 || done == total || last.elapsed() > std::time::Duration::from_millis(100)
            {
                *last = std::time::Instant::now();
                let _ = progress.emit("delete-progress", Warm { done, total });
            }
        })
    })
    .await
    .map_err(err)??;
    if !deleted.ids.is_empty() {
        let _ = app.emit("library-changed", ());
    }
    Ok(deleted)
}

/// One photo's files, ready to go.
struct Doomed {
    id: i64,
    name: String,
    path: PathBuf,
    files: Vec<PathBuf>,
    root: PathBuf,
}

/// Photos handed to the Recycle Bin at once: one Windows file operation is
/// much quicker than one per photo, and small enough to show progress.
const RECYCLE_BATCH: usize = 25;

fn discard_photos(
    state: &AppState,
    ids: &[i64],
    progress: &(dyn Fn(usize, usize) + Sync),
) -> CmdResult<Deleted> {
    // Both halves of a pair may be asked for: each only once.
    let mut ids = state.lib.with_pairs(ids).map_err(err)?;
    ids.sort_unstable();
    ids.dedup();
    let sources = state.lib.sources().map_err(err)?;
    let mut deleted = Deleted {
        ids: Vec::new(),
        places: Vec::new(),
        failed: Vec::new(),
    };
    // A scan meanwhile finds these files gone: it's this PC's doing.
    struct Deleting<'a>(&'a Library, Vec<i64>);
    impl Drop for Deleting<'_> {
        fn drop(&mut self) {
            self.0.deleting(&self.1, false);
        }
    }
    state.lib.deleting(&ids, true);
    let _deleting = Deleting(&state.lib, ids.clone());
    let total = ids.len();
    progress(0, total);
    let mut done = 0;
    let mut doomed = Vec::new();
    for id in ids {
        let Ok(info) = state.lib.file_info(id) else {
            done += 1;
            continue;
        };
        let name = info
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let source = sources.iter().find(|s| s.id == info.source_id);
        let (Some(source), false) = (source, state.reach.is_offline(info.source_id)) else {
            deleted
                .failed
                .push(format!("{name} (its folder can't be reached)"));
            done += 1;
            continue;
        };
        // A RAW+JPEG pair shares one sidecar; whichever goes first takes it.
        let sidecar = xmp::sidecar_path(&info.path, info.kind);
        doomed.push(Doomed {
            id,
            name,
            files: vec![info.path.clone(), sidecar],
            path: info.path,
            root: PathBuf::from(&source.path),
        });
    }
    progress(done, total);

    let done = std::cell::Cell::new(done);
    let gone =
        |deleted: &mut Deleted, d: &Doomed, result: Result<String, String>, counted: bool| {
            match result {
                Ok(place) => {
                    if !deleted.places.contains(&place) && place != "nowhere" {
                        deleted.places.push(place);
                    }
                    deleted.ids.push(d.id);
                }
                Err(e) => {
                    log::warn!("couldn't delete {}: {e}", d.path.display());
                    deleted.failed.push(format!("{} ({e})", d.name));
                }
            }
            if !counted {
                done.set(done.get() + 1);
                progress(done.get(), total);
            }
        };

    // Each library folder's own trash, shared by every delete into it.
    let mut folders: std::collections::HashMap<PathBuf, discard::TrashFolder> = Default::default();
    for d in &doomed {
        folders
            .entry(d.root.clone())
            .or_insert_with(|| discard::TrashFolder::new(&d.root));
    }
    let (local, network): (Vec<Doomed>, Vec<Doomed>) =
        doomed.into_iter().partition(|d| recycles(&d.root));
    for batch in local.chunks(RECYCLE_BATCH) {
        let files: Vec<&Path> = batch
            .iter()
            .flat_map(|d| d.files.iter().map(PathBuf::as_path))
            .filter(|f| f.exists())
            .collect();
        if files.is_empty() || trash::delete_all(&files).is_ok() {
            for d in batch {
                gone(&mut deleted, d, Ok("the Recycle Bin".to_owned()), false);
            }
            continue;
        }
        // One of them was turned down: each on its own, to find which.
        for d in batch {
            let result = discard_one(d, &folders[&d.root]);
            gone(&mut deleted, d, result, false);
        }
    }
    // A network drive answers slowly: several at once, each waiting on it.
    let base = done.get();
    let moved = std::sync::atomic::AtomicUsize::new(0);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(16)
        .build()
        .map_err(err)?;
    let results: Vec<Result<String, String>> = pool.install(|| {
        use rayon::prelude::*;
        network
            .par_iter()
            .map(|d| {
                let result = discard_one(d, &folders[&d.root]);
                let n = moved.fetch_add(1, Ordering::Relaxed) + 1;
                progress(base + n, total);
                result
            })
            .collect()
    });
    for (d, result) in network.iter().zip(results) {
        gone(&mut deleted, d, result, true);
    }
    drop(folders); // notes the deletions in each trash
    // Their copies on the network drive go too.
    let mut by_root: std::collections::HashMap<&Path, Vec<PathBuf>> = Default::default();
    for d in local.iter().chain(&network) {
        if deleted.ids.contains(&d.id) {
            by_root
                .entry(d.root.as_path())
                .or_default()
                .extend(d.files.iter().cloned());
        }
    }
    for (root, files) in by_root {
        state.network.deleted(state, root, &files);
    }
    state.lib.remove_photos(&deleted.ids).map_err(err)?;
    log::info!(
        "deleted {} photos to {:?}; {} failed",
        deleted.ids.len(),
        deleted.places,
        deleted.failed.len()
    );
    Ok(deleted)
}

/// Moves one photo's files to the Recycle Bin, or for a network drive (or
/// a file the Recycle Bin won't take), to the library folder's own trash.
/// Where they went.
fn discard_one(d: &Doomed, folder: &discard::TrashFolder) -> Result<String, String> {
    // (Every look at a network drive is a slow round trip: each file is
    // looked for once.)
    let files: Vec<&Path> = d
        .files
        .iter()
        .map(PathBuf::as_path)
        .filter(|f| f.exists())
        .collect();
    let to_folder = || {
        files
            .iter()
            .try_for_each(|f| match folder.take(f) {
                // Gone meanwhile (another PC, or Explorer): nothing to do.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                other => other.map(drop),
            })
            .map(|()| folder.dir().display().to_string())
            .map_err(err)
    };
    if files.is_empty() {
        Ok("nowhere".to_owned()) // already gone
    } else if recycles(&d.root) {
        trash::delete_all(&files)
            .map(|()| "the Recycle Bin".to_owned())
            .or_else(|e| {
                // The Recycle Bin turned it down (a read-only file, one
                // OneDrive or iCloud holds, a very long path): the library
                // folder's own trash still keeps it to bring back.
                log::warn!(
                    "the Recycle Bin wouldn't take {} ({e}); using the library folder's trash",
                    d.path.display()
                );
                for f in &files {
                    make_writable(f);
                }
                trash::delete_all(&files)
                    .map(|()| "the Recycle Bin".to_owned())
                    .or_else(|_| to_folder())
            })
    } else {
        to_folder()
    }
}

/// Clears a file's read-only mark, which stops it being deleted.
fn make_writable(path: &Path) {
    if let Ok(md) = std::fs::metadata(path) {
        let mut perms = md.permissions();
        if perms.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            let _ = std::fs::set_permissions(path, perms);
        }
    }
}

/// Whether Windows keeps files deleted from this folder in the Recycle Bin.
/// Only fixed drives do: from a network share or a USB stick they'd be gone.
#[cfg(windows)]
fn recycles(path: &Path) -> bool {
    let path = path.to_string_lossy();
    let path = path.strip_prefix(r"\\?\").unwrap_or(&path);
    let Some(drive) = path.get(..3).filter(|d| d.ends_with(":\\")) else {
        return false; // \\server\share
    };
    let drive: Vec<u16> = drive.encode_utf16().chain([0]).collect();
    // SAFETY: a NUL-terminated root path like `C:\`.
    let kind = unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(drive.as_ptr()) };
    kind == 3 // DRIVE_FIXED
}

#[cfg(not(windows))]
fn recycles(_: &Path) -> bool {
    true
}

// ---- movies --------------------------------------------------------------------

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct MovieProgress {
    id: i64,
    /// 0–1.
    progress: f32,
    /// Fetching the converter, before converting.
    downloading: bool,
}

/// Converts a movie the window can't play (iPhone HEVC) to H.264, once,
/// with Windows' own codecs or else FFmpeg; `/v/<id>` serves the result.
#[tauri::command]
async fn prepare_movie(app: AppHandle, state: Shared<'_>, id: i64) -> CmdResult<()> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        // One at a time: each one keeps the CPU (or GPU) busy.
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock();
        let (path, kind, size, mtime) = state.lib.file_of(id).map_err(err)?;
        if kind != Kind::Video {
            return Err("Not a movie".to_owned());
        }
        reachable(&state, &path)?;
        let src = thumbs::Source {
            path: &path,
            kind,
            size,
            mtime,
        };
        let dest = state.cache.movie_path(&src);
        if dest.is_file() {
            return Ok(());
        }
        std::fs::create_dir_all(dest.parent().unwrap()).map_err(err)?;
        let part = dest.with_extension("converting.mp4");
        let _ = std::fs::remove_file(&part);
        let last = Mutex::new(Instant::now());
        let report = |progress: f32, downloading: bool| {
            let mut last = last.lock();
            if last.elapsed() > Duration::from_millis(200) || progress >= 1.0 {
                *last = Instant::now();
                let _ = app.emit(
                    "movie-progress",
                    MovieProgress {
                        id,
                        progress,
                        downloading,
                    },
                );
            }
        };
        let result = fuji_core::video::transcode_h264(&path, &part, &|p| report(p, false)).or_else(
            |windows| {
                // No HEVC decoder in Windows (Microsoft's HEVC Video
                // Extensions aren't installed): FFmpeg, fetched once.
                log::info!(
                    "Windows can't convert {} ({windows}); using FFmpeg",
                    path.display()
                );
                let _ = std::fs::remove_file(&part);
                let fresh = fuji_core::ffmpeg::find().is_none();
                let ffmpeg = fuji_core::ffmpeg::download(&state.models_dir, &|done, total| {
                    if total > 0 {
                        report(done as f32 / total as f32, true);
                    }
                })
                .map_err(|e| {
                    fuji_core::Error::Model(format!(
                        "{e}. Check that this PC can reach github.com, then try again."
                    ))
                })?;
                if fresh {
                    // Posters of such movies can be made now too.
                    protocol::forget_failures();
                }
                fuji_core::ffmpeg::transcode(&ffmpeg, &path, &part, &|p| report(p, false))
            },
        );
        match result {
            Ok(()) => std::fs::rename(&part, &dest).map_err(err),
            Err(e) => {
                let _ = std::fs::remove_file(&part);
                log::warn!("converting {}: {e}", path.display());
                Err(e.to_string())
            }
        }
    })
    .await
    .map_err(err)?
}

/// FFmpeg, fetched if it isn't here yet (one fetch at a time).
/// `progress` gets 0–1 while it downloads.
fn converter(state: &AppState, progress: &dyn Fn(f32)) -> CmdResult<PathBuf> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock();
    if let Some(found) = fuji_core::ffmpeg::find() {
        return Ok(found);
    }
    let ffmpeg = fuji_core::ffmpeg::download(&state.models_dir, &|done, total| {
        if total > 0 {
            progress(done as f32 / total as f32);
        }
    })
    .map_err(|e| format!("{e}. Check that this PC can reach github.com, then try again."))?;
    // Posters of movies Windows can't decode can be made now too.
    protocol::forget_failures();
    Ok(ffmpeg)
}

/// Fetches FFmpeg ahead of time, so the first movie that needs it plays
/// at once. The window asks when it finds it can't play HEVC itself.
#[tauri::command]
async fn fetch_converter(state: Shared<'_>) -> CmdResult<()> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || converter(&state, &|_| {}).map(drop))
        .await
        .map_err(err)?
}

/// Gets a movie the window can't play (iPhone HEVC) playing at once.
/// `"converted"`: it's in the cache already, at `/v/<id>`. `"streaming"`:
/// it's being converted now, and `movie_chunk` hands over what's made.
#[tauri::command]
async fn play_movie(app: AppHandle, state: Shared<'_>, id: i64) -> CmdResult<&'static str> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let (path, kind, size, mtime) = state.lib.file_of(id).map_err(err)?;
        if kind != Kind::Video {
            return Err("Not a movie".to_owned());
        }
        let src = thumbs::Source {
            path: &path,
            kind,
            size,
            mtime,
        };
        let dest = state.cache.movie_path(&src);
        if dest.is_file() {
            return Ok("converted");
        }
        if state.movies.has(id) {
            return Ok("streaming");
        }
        reachable(&state, &path)?;
        let last = Mutex::new(Instant::now());
        let ffmpeg = converter(&state, &|progress| {
            let mut last = last.lock();
            if last.elapsed() > Duration::from_millis(200) {
                *last = Instant::now();
                let _ = app.emit(
                    "movie-progress",
                    MovieProgress {
                        id,
                        progress,
                        downloading: true,
                    },
                );
            }
        })?;
        state.movies.start(ffmpeg, id, path, dest);
        Ok("streaming")
    })
    .await
    .map_err(err)?
}

/// One byte of state (see [`movies`]), then the next stretch of the movie
/// being converted, from `offset`.
#[tauri::command(async)]
fn movie_chunk(state: Shared<'_>, id: i64, offset: u64) -> tauri::ipc::Response {
    tauri::ipc::Response::new(state.movies.read(id, offset))
}

/// The viewer has moved on from a movie it was playing as it converted.
#[tauri::command]
fn leave_movie(state: Shared<'_>, id: i64) {
    state.movies.leave(id);
}

// ---- hand-off to other apps -------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Exported {
    /// Files written.
    files: usize,
    /// Names of photos that couldn't be exported.
    failed: Vec<String>,
}

/// Exports photos into `folder` (see [`export::Preset`]), two at a time so
/// big decodes don't swamp memory. Emits `export` progress.
#[tauri::command]
async fn export_photos(
    app: AppHandle,
    state: Shared<'_>,
    ids: Vec<i64>,
    preset: export::Preset,
    location: bool,
    folder: String,
) -> CmdResult<Exported> {
    let state = state.inner().clone();
    let folder = PathBuf::from(folder);
    tauri::async_runtime::spawn_blocking(move || {
        use rayon::prelude::*;
        let rows = state.lib.photos().map_err(err)?;
        let by_id: std::collections::HashMap<i64, &PhotoRow> =
            rows.iter().map(|p| (p.id, p)).collect();
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .map_err(err)?;
        let done = AtomicUsize::new(0);
        let total = ids.len();
        let results: Vec<Result<usize, String>> = pool.install(|| {
            ids.par_iter()
                .map(|id| {
                    let row = by_id.get(id).ok_or_else(|| format!("photo {id}"))?;
                    let path = PathBuf::from(&row.folder).join(&row.name);
                    let name = row.name.clone();
                    reachable(&state, &path).map_err(|_| name.clone())?;
                    let twin = row
                        .pair_id
                        .and_then(|t| by_id.get(&t))
                        .map(|t| PathBuf::from(&t.folder).join(&t.name));
                    let item = export::Item {
                        path,
                        kind: row.kind,
                        info: export::Info::from(*row),
                        twin,
                    };
                    let result = export::export(&item, preset, location, &folder)
                        .map(|files| files.len())
                        .map_err(|e| {
                            log::warn!("export {name}: {e}");
                            name
                        });
                    let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                    let _ = app.emit("export", Warm { done: n, total });
                    result
                })
                .collect()
        });
        Ok(Exported {
            files: results.iter().filter_map(|r| r.as_ref().ok()).sum(),
            failed: results.into_iter().filter_map(Result::err).collect(),
        })
    })
    .await
    .map_err(err)?
}

#[derive(Serialize)]
struct DragFiles {
    paths: Vec<String>,
    /// A thumbnail shown under the pointer while dragging.
    icon: String,
}

/// The files behind photos dragged out of the window, and an image to show.
#[tauri::command]
async fn drag_files(state: Shared<'_>, ids: Vec<i64>) -> CmdResult<DragFiles> {
    let mut paths = Vec::new();
    let mut icon = None;
    for id in ids {
        let (path, kind, size, mtime) = state.lib.file_of(id).map_err(err)?;
        reachable(&state, &path)?;
        if icon.is_none() {
            let src = thumbs::Source {
                path: &path,
                kind,
                size,
                mtime,
            };
            icon = state
                .cache
                .get(&src, Size::Thumb)
                .or_else(|| state.cache.ensure(&src, Size::Thumb).ok());
        }
        paths.push(path.to_string_lossy().into_owned());
    }
    // A small picture to carry under the pointer: the whole 512 px
    // thumbnail covered what was being dropped onto.
    let small = icon.as_ref().and_then(|thumb| {
        let jpeg = std::fs::read(thumb).ok()?;
        let rgb = thumbs::decode_rendition(&jpeg, 128).ok()?;
        let made = thumbs::render_rgb(rgb.data, rgb.width, rgb.height, 128, 85).ok()?;
        let file = std::env::temp_dir().join("fujicloud-drag.jpg");
        std::fs::write(&file, made.jpeg).ok()?;
        Some(file)
    });
    Ok(DragFiles {
        paths,
        icon: small
            .or(icon)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
    })
}

#[tauri::command]
fn open_folder(path: String) -> CmdResult<()> {
    tauri_plugin_opener::open_path(path, None::<&str>).map_err(err)
}

/// Opens photos in Photoshop (Camera Raw for RAFs), falling back to the
/// default app. For RAW+JPEG pairs the RAW is opened if `edit_raw` is set.
#[tauri::command]
fn open_in_editor(state: Shared, ids: Vec<i64>) -> CmdResult<String> {
    let settings = state.settings.read().clone();
    let mut paths = Vec::new();
    for id in ids {
        let detail = state.lib.photo(id).map_err(err)?;
        reachable(&state, Path::new(&detail.path))?;
        let mut path = detail.path.clone();
        if settings.edit_raw
            && !detail.row.kind.is_raw()
            && let Some(pair) = detail.row.pair_id
            && let Ok(other) = state.lib.photo(pair)
            && other.row.kind.is_raw()
        {
            path = other.path;
        }
        paths.push(path);
    }
    match settings.editor_path.or_else(settings::find_photoshop) {
        Some(editor) => {
            std::process::Command::new(&editor)
                .args(&paths)
                .spawn()
                .map_err(err)?;
            Ok(editor
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default())
        }
        None => {
            for p in &paths {
                tauri_plugin_opener::open_path(p, None::<&str>).map_err(err)?;
            }
            Ok("default app".into())
        }
    }
}

/// Why a photo can't be shown, in words; None when it opens after all.
#[tauri::command]
async fn photo_problem(state: Shared<'_>, id: i64) -> CmdResult<Option<String>> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let (path, kind, ..) = state.lib.file_of(id).map_err(err)?;
        if state.reach.covers(&path) {
            return Ok(Some("Its folder can't be reached right now.".to_owned()));
        }
        if !path.exists() {
            return Ok(Some(
                "The file isn't there any more (moved or deleted outside the app).".to_owned(),
            ));
        }
        if kind == Kind::Video {
            return Ok(None);
        }
        let Some(why) = fuji_core::decode::diagnose(&path, kind) else {
            return Ok(None);
        };
        Ok(Some(match complete_copy(&state, id, &path) {
            Some(other) => format!(
                "{why} A complete copy of this photo is in the library: {}. This one can go.",
                other.display()
            ),
            None => format!(
                "{why} If the phone or camera still has it, copying it in again brings the whole photo back."
            ),
        }))
    })
    .await
    .map_err(err)?
}

/// Another photo in the library with the same name before its extension
/// (IMG_4799.JPG and IMG_4799.HEIC) that opens: the whole of a photo that
/// came through incomplete. Only photos of the same day are compared.
fn complete_copy(state: &AppState, id: i64, path: &Path) -> Option<PathBuf> {
    let stem = |p: &Path| {
        p.file_stem()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    };
    let want = stem(path);
    let photos = state.lib.photos().ok()?;
    let day = photos
        .iter()
        .find(|p| p.id == id)
        .and_then(|p| p.taken_at)
        .map(|t| t.div_euclid(86_400));
    photos
        .iter()
        .filter(|p| p.id != id && p.kind != Kind::Video)
        .filter(|p| day.is_none() || p.taken_at.map(|t| t.div_euclid(86_400)) == day)
        .map(|p| (PathBuf::from(&p.folder).join(&p.name), p.kind))
        .filter(|(other, _)| stem(other) == want && !state.reach.covers(other))
        .find(|(other, kind)| other.exists() && fuji_core::decode::diagnose(other, *kind).is_none())
        .map(|(other, _)| other)
}

// Off the window's thread: a deleted photo is looked for over the network.
#[tauri::command(async)]
fn reveal(state: Shared, id: i64) -> CmdResult<()> {
    let detail = state.lib.photo(id).map_err(err)?;
    let path = PathBuf::from(&detail.path);
    reachable(&state, &path)?;
    if path.exists() {
        return tauri_plugin_opener::reveal_item_in_dir(&path).map_err(err);
    }
    // Deleted: its copy in the library folder's trash, if there is one…
    let root = state
        .lib
        .sources()
        .map_err(err)?
        .into_iter()
        .map(|s| PathBuf::from(s.path))
        .find(|root| path.starts_with(root));
    if let Some(copy) = root
        .as_ref()
        .and_then(|root| fuji_core::discard::find_in_trash(root, &path, None))
    {
        return tauri_plugin_opener::reveal_item_in_dir(&copy).map_err(err);
    }
    // …else the folder it was in (or the nearest one still there).
    let folder = path
        .ancestors()
        .skip(1)
        .find(|d| d.is_dir())
        .ok_or("Its folder is gone too.")?;
    tauri_plugin_opener::open_path(folder, None::<&str>).map_err(err)
}

#[tauri::command]
fn open_default(state: Shared, id: i64) -> CmdResult<()> {
    let detail = state.lib.photo(id).map_err(err)?;
    reachable(&state, Path::new(&detail.path))?;
    tauri_plugin_opener::open_path(&detail.path, None::<&str>).map_err(err)
}

// ---- recipes ------------------------------------------------------------------

#[tauri::command]
async fn list_recipes(state: Shared<'_>) -> CmdResult<Vec<RecipeRow>> {
    state.lib.recipes().map_err(err)
}

#[tauri::command]
fn name_recipe(state: Shared, key: String, name: Option<String>) -> CmdResult<()> {
    state.lib.name_recipe(&key, name.as_deref()).map_err(err)
}

// ---- smart search -----------------------------------------------------------

#[tauri::command(async)]
fn smart_status(state: Shared) -> smart::Status {
    state.smart.status(&state)
}

#[tauri::command]
fn set_smart_search(app: AppHandle, state: Shared, enabled: bool) -> CmdResult<smart::Status> {
    {
        let mut settings = state.settings.write();
        settings.smart_search = enabled;
        settings.save(&state.settings_path).map_err(err)?;
    }
    if enabled {
        smart::spawn(app, state.inner().clone());
    } else {
        state.smart.disable(&app, &state);
    }
    Ok(state.smart.status(&state))
}

// ---- people ------------------------------------------------------------------

#[tauri::command(async)]
fn faces_status(state: Shared) -> faces::Status {
    state.faces.status(&state)
}

#[tauri::command]
fn set_faces(app: AppHandle, state: Shared, enabled: bool) -> CmdResult<faces::Status> {
    {
        let mut settings = state.settings.write();
        settings.faces = enabled;
        settings.save(&state.settings_path).map_err(err)?;
    }
    if enabled {
        faces::spawn(app, state.inner().clone());
    } else {
        state.faces.disable(&app, &state);
    }
    Ok(state.faces.status(&state))
}

// ---- pets --------------------------------------------------------------------

#[tauri::command(async)]
fn pets_status(state: Shared) -> pets::Status {
    state.pets.status(&state)
}

#[tauri::command]
fn set_pets(app: AppHandle, state: Shared, enabled: bool) -> CmdResult<pets::Status> {
    {
        let mut settings = state.settings.write();
        settings.pets = enabled;
        settings.save(&state.settings_path).map_err(err)?;
    }
    if enabled {
        pets::spawn(app, state.inner().clone());
    } else {
        state.pets.disable(&app, &state);
    }
    Ok(state.pets.status(&state))
}

#[tauri::command(async)]
fn text_status(state: Shared) -> texts::Status {
    state.texts.status(&state)
}

/// Reading the text in photos, on or off.
#[tauri::command]
fn set_read_text(app: AppHandle, state: Shared, enabled: bool) -> CmdResult<texts::Status> {
    {
        let mut settings = state.settings.write();
        settings.read_text = enabled;
        settings.save(&state.settings_path).map_err(err)?;
    }
    if enabled {
        texts::spawn(app, state.inner().clone());
    } else {
        state.texts.disable(&app, &state);
    }
    Ok(state.texts.status(&state))
}

/// Photos with every word of `query` written in them.
#[tauri::command(async)]
fn search_text(state: Shared, query: String) -> CmdResult<Vec<i64>> {
    state.lib.search_text(&query).map_err(err)
}

#[tauri::command]
async fn list_people(state: Shared<'_>) -> CmdResult<Vec<PersonRow>> {
    state.lib.people().map_err(err)
}

#[tauri::command]
async fn faces_in(state: Shared<'_>, id: i64) -> CmdResult<Vec<FaceRow>> {
    state.lib.faces_in(id).map_err(err)
}

/// Names a person or unnamed group; a name already in use merges the two.
#[tauri::command]
async fn name_person(app: AppHandle, state: Shared<'_>, id: i64, name: String) -> CmdResult<i64> {
    if name.trim().is_empty() {
        return Err("A name can't be empty".into());
    }
    let person = state.lib.name_person(id, &name).map_err(err)?;
    save_person_sidecars(&state, person);
    pets::learn_soon(&app, state.inner());
    Ok(person)
}

/// Re-saves the sidecars of a person's photos, so other PCs learn the name.
fn save_person_sidecars(state: &AppState, person: i64) {
    if let Ok(people) = state.lib.people()
        && let Some(p) = people.iter().find(|p| p.id == person)
    {
        sidecars::save(&p.photo_ids);
    }
}

/// Says who one face is.
#[tauri::command]
async fn name_face(app: AppHandle, state: Shared<'_>, id: i64, name: String) -> CmdResult<i64> {
    if name.trim().is_empty() {
        return Err("A name can't be empty".into());
    }
    let person = state.lib.name_face(id, &name).map_err(err)?;
    save_person_sidecars(&state, person);
    pets::learn_soon(&app, state.inner());
    Ok(person)
}

/// "Not this person" for these photos.
#[tauri::command]
async fn remove_from_person(
    app: AppHandle,
    state: Shared<'_>,
    id: i64,
    photo_ids: Vec<i64>,
) -> CmdResult<()> {
    state.lib.remove_from_person(id, &photo_ids).map_err(err)?;
    sidecars::save(&photo_ids);
    faces::group(&app, &state)?;
    pets::learn_soon(&app, state.inner());
    Ok(())
}

/// "Not this person, it's that one": moves `from`'s faces in these photos to
/// `to`, or to `name` (found or made). Returns who they went to.
#[tauri::command]
async fn move_to_person(
    app: AppHandle,
    state: Shared<'_>,
    from: i64,
    photo_ids: Vec<i64>,
    to: Option<i64>,
    name: Option<String>,
) -> CmdResult<i64> {
    let person = state
        .lib
        .move_to_person(from, &photo_ids, to, name.as_deref())
        .map_err(err)?;
    sidecars::save(&photo_ids);
    faces::group(&app, &state)?;
    pets::learn_soon(&app, state.inner());
    Ok(person)
}

/// One person found as several: moves `from` into `into`.
#[tauri::command]
async fn merge_people(
    app: AppHandle,
    state: Shared<'_>,
    from: Vec<i64>,
    into: i64,
) -> CmdResult<i64> {
    let person = state.lib.merge_people(&from, into).map_err(err)?;
    save_person_sidecars(&state, person);
    pets::learn_soon(&app, state.inner());
    Ok(person)
}

/// Hides strangers, or brings them back.
#[tauri::command]
async fn hide_people(state: Shared<'_>, ids: Vec<i64>, hidden: bool) -> CmdResult<()> {
    state.lib.hide_people(&ids, hidden).map_err(err)
}

/// "I don't know them", from one face in a photo. Returns who's hidden.
#[tauri::command]
async fn hide_face(state: Shared<'_>, id: i64) -> CmdResult<i64> {
    state.lib.hide_face(id).map_err(err)
}

/// Forgets a person's name; their faces are grouped again, unnamed.
#[tauri::command]
async fn delete_person(app: AppHandle, state: Shared<'_>, id: i64) -> CmdResult<()> {
    let photos = state
        .lib
        .people()
        .map_err(err)?
        .into_iter()
        .find(|p| p.id == id);
    state.lib.delete_person(id).map_err(err)?;
    if let Some(p) = photos {
        sidecars::save(&p.photo_ids);
    }
    faces::group(&app, &state)
}

/// Groups the unnamed faces (or pets) again around the people named so far,
/// and takes out of each named person what doesn't look like the ones you
/// confirmed. Returns how many were taken out.
#[tauri::command]
async fn regroup_people(app: AppHandle, state: Shared<'_>, kind: Subject) -> CmdResult<usize> {
    let before = state.lib.people().map_err(err)?;
    let loosened = state.lib.regroup(kind).map_err(err)?;
    let _ = app.emit("people-changed", ());
    // Photos whose names changed tell other PCs.
    let after = state.lib.people().map_err(err)?;
    let mut photos: Vec<i64> = before
        .iter()
        .chain(after.iter())
        .filter(|p| p.kind == kind && p.name.is_some())
        .flat_map(|p| p.photo_ids.iter().copied())
        .collect();
    photos.sort_unstable();
    photos.dedup();
    sidecars::save(&photos);
    Ok(loosened)
}

/// "Match them for me": files unnamed pets' pictures under the named pet
/// each is most like, more readily than usual (or, with `bold` off, goes
/// back to asking when in doubt). Stays that way for new photos. Returns
/// how many pictures moved.
#[tauri::command]
async fn match_pets(app: AppHandle, state: Shared<'_>, bold: bool) -> CmdResult<usize> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        {
            let mut settings = state.settings.write();
            settings.pets_bold = bold;
            settings.save(&state.settings_path).map_err(err)?;
        }
        state.lib.set_bold_pets(bold);
        let named = |people: &[PersonRow]| -> Vec<i64> {
            people
                .iter()
                .filter(|p| p.kind == Subject::Pet && p.name.is_some())
                .flat_map(|p| p.photo_ids.iter().copied())
                .collect()
        };
        let mut photos = named(&state.lib.people().map_err(err)?);
        let moved = state.lib.learn_named(Subject::Pet).map_err(err)?;
        let _ = app.emit("people-changed", ());
        // Photos whose names changed tell other PCs.
        photos.extend(named(&state.lib.people().map_err(err)?));
        photos.sort_unstable();
        photos.dedup();
        sidecars::save(&photos);
        Ok(moved)
    })
    .await
    .map_err(err)?
}

/// Sends every photo through face (or pet) recognition again. With
/// `forget_names`, every group and name of that kind goes too.
#[tauri::command]
async fn reidentify(
    app: AppHandle,
    state: Shared<'_>,
    kind: Subject,
    forget_names: bool,
) -> CmdResult<()> {
    if forget_names {
        state.lib.start_over(kind).map_err(err)?;
    } else {
        state.lib.search_again(kind).map_err(err)?;
    }
    log::info!(
        "{} searched again, forgetting names: {forget_names}",
        kind.as_str()
    );
    let _ = app.emit("people-changed", ());
    match kind {
        Subject::Person => {
            state.faces.forget_failures();
            faces::spawn(app, state.inner().clone());
        }
        Subject::Pet => {
            state.pets.forget_failures();
            state.texts.forget_failures();
            texts::spawn(app.clone(), state.inner().clone());
            pets::spawn(app, state.inner().clone());
        }
    }
    Ok(())
}

/// Chooses how big a model each analysis uses (or leaves it to the PC).
/// A different size describes photos differently, so they're analysed again
/// in the background; names stay, matched to where the faces are.
#[tauri::command]
fn set_models(app: AppHandle, state: Shared, choice: Choice) -> CmdResult<Models> {
    let before = state.level();
    {
        let mut settings = state.settings.write();
        settings.models = choice;
        settings.save(&state.settings_path).map_err(err)?;
    }
    let level = state.level();
    if level != before {
        log::info!("model size {before:?} -> {level:?}");
        use_models(&state);
        state.smart.reset_model();
        state.faces.unload();
        let _ = app.emit("smart", state.smart.status(&state));
        let _ = app.emit("faces", state.faces.status(&state));
        let _ = app.emit("people-changed", ());
        smart::spawn(app.clone(), state.inner().clone());
        faces::spawn(app, state.inner().clone());
    }
    Ok(models(&state))
}

/// Tells the library which face and pet models this PC groups with.
fn use_models(state: &AppState) {
    let level = state.level();
    state
        .lib
        .use_model(fuji_core::people::Subject::Person, faces::model_id(level));
    // Pets: DINOv3-large told cats apart no better than base, at four times
    // the work, so every size uses the same.
    state.lib.use_model(
        fuji_core::people::Subject::Pet,
        fuji_core::animals::MODEL_ID,
    );
}

/// The PC's hardware, and where each analysis runs on it now.
#[tauri::command]
fn get_models(state: Shared) -> Models {
    models(&state)
}

#[tauri::command]
fn update_status(app: AppHandle) -> update::Status {
    update::status(&app)
}

/// Looks for a newer version now (and downloads it).
#[tauri::command]
fn check_for_update(app: AppHandle, state: Shared) -> update::Status {
    update::check_now(app.clone(), state.inner().clone());
    update::status(&app)
}

/// Installs the downloaded update and restarts.
#[tauri::command]
fn install_update(app: AppHandle) -> CmdResult<()> {
    if update::install(&app) {
        Ok(())
    } else {
        Err("There's no update downloaded yet.".into())
    }
}

/// Switches photo analysis between the graphics card and the CPU.
#[tauri::command]
fn set_smart_gpu(app: AppHandle, state: Shared, enabled: bool) -> CmdResult<smart::Status> {
    {
        let mut settings = state.settings.write();
        settings.smart_gpu = enabled;
        settings.save(&state.settings_path).map_err(err)?;
    }
    state.smart.reset_device();
    // Every analysis picks its place afresh: on the card now, or off it.
    cpu::retry_card();
    state.faces.unload();
    state.pets.unload();
    state.texts.unload();
    smart::spawn(app, state.inner().clone());
    Ok(state.smart.status(&state))
}

#[derive(Serialize)]
struct Hit {
    id: i64,
    score: f32,
}

fn hits(found: Vec<(i64, f32)>) -> Vec<Hit> {
    found
        .into_iter()
        .map(|(id, score)| Hit { id, score })
        .collect()
}

/// Photos matching a description, best first. Embedding the query (and, the
/// first time, loading the model) takes a moment, so it runs off the IPC thread.
#[tauri::command]
async fn search_smart(state: Shared<'_>, query: String) -> CmdResult<Vec<Hit>> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.smart.search(&state, &query))
        .await
        .map_err(err)?
        .map(hits)
}

#[tauri::command]
async fn similar_photos(state: Shared<'_>, id: i64) -> CmdResult<Vec<Hit>> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.smart.similar(&state, id))
        .await
        .map_err(err)?
        .map(hits)
}

// ---- library health ---------------------------------------------------------------

/// One analysis: how many photos are still to be looked at, and how many
/// couldn't be read.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Pending {
    todo: usize,
    unreadable: usize,
    /// Which ones (the first few hundred).
    unreadable_ids: Vec<i64>,
}

/// As many photos as Library health lists by name.
const LISTED: usize = 300;

/// A photo's file, for the log: its path, or its number if it's gone.
pub fn name_of(state: &AppState, id: i64) -> String {
    state.lib.file_of(id).map_or_else(
        |_| format!("photo {id}"),
        |(path, ..)| path.display().to_string(),
    )
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Health {
    photos: usize,
    /// What's wrong with the database, if anything (only looked for when
    /// asked to: it reads the whole of it).
    database_problem: Option<String>,
    database_checked: bool,
    /// Sidecars owed a save, and whether sidecars are being written at all.
    sidecars_owed: usize,
    sidecars_on: bool,
    /// Changes from other PCs waiting for a look.
    held: usize,
    /// Library folders that can't be reached right now.
    offline: Vec<String>,
    /// Photos that couldn't be shown this session (damaged, or a kind of
    /// file that can't be read).
    unshown: usize,
    unshown_ids: Vec<i64>,
    /// For each analysis that's on.
    smart: Option<Pending>,
    faces: Option<Pending>,
    pets: Option<Pending>,
    text: Option<Pending>,
    backup: backup::Status,
}

/// How the library is doing. With `deep`, the database is read back too.
#[tauri::command]
async fn library_health(state: Shared<'_>, deep: bool) -> CmdResult<Health> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let lib = &state.lib;
        let settings = state.settings.read().clone();
        let (photos, sidecars_owed) = lib.counts().map_err(err)?;
        let level = state.level();
        // Photos deleted since don't count.
        let present = |ids: Vec<i64>| -> Vec<i64> {
            ids.into_iter()
                .filter(|&id| lib.file_of(id).is_ok())
                .collect()
        };
        let pending = |todo: Result<Vec<i64>, fuji_core::Error>, failed: Vec<i64>| {
            let mut failed = present(failed);
            let unreadable = failed.len();
            failed.truncate(LISTED);
            todo.map(|t| Pending {
                todo: t.len().saturating_sub(unreadable),
                unreadable,
                unreadable_ids: failed,
            })
            .ok()
        };
        let mut unshown_ids = present(protocol::failed_ids());
        let unshown = unshown_ids.len();
        unshown_ids.truncate(LISTED);
        Ok(Health {
            photos,
            database_problem: if deep {
                lib.quick_check().map_err(err)?
            } else {
                None
            },
            database_checked: deep,
            sidecars_owed,
            sidecars_on: settings.write_xmp,
            held: lib.held_count().map_err(err)?,
            offline: lib
                .sources()
                .map_err(err)?
                .into_iter()
                .filter(|s| state.reach.is_offline(s.id))
                .map(|s| s.label)
                .collect(),
            unshown,
            unshown_ids,
            smart: settings
                .smart_search
                .then(|| {
                    pending(
                        lib.missing_embeddings(smart::model(&state).id),
                        state.smart.failed_ids(),
                    )
                })
                .flatten(),
            faces: settings
                .faces
                .then(|| {
                    pending(
                        lib.faces_todo(faces::model_id(level)),
                        state.faces.failed_ids(),
                    )
                })
                .flatten(),
            pets: settings
                .pets
                .then(|| {
                    pending(
                        lib.pets_todo(fuji_core::animals::MODEL_ID),
                        state.pets.failed_ids(),
                    )
                })
                .flatten(),
            text: settings
                .read_text
                .then(|| {
                    pending(
                        lib.text_todo(fuji_core::text::MODEL_ID),
                        state.texts.failed_ids(),
                    )
                })
                .flatten(),
            backup: state.backup.status(&state),
        })
    })
    .await
    .map_err(err)?
}

/// Tries again what was owed or failed: sidecars waiting to be saved, and
/// photos that couldn't be read for a thumbnail or by the models.
#[tauri::command]
fn retry_failed(app: AppHandle, state: Shared) {
    sidecars::flush(&state);
    protocol::forget_failures();
    state.smart.forget_failures();
    state.faces.forget_failures();
    state.pets.forget_failures();
    smart::spawn(app.clone(), state.inner().clone());
    faces::spawn(app.clone(), state.inner().clone());
    pets::spawn(app, state.inner().clone());
}

// ---- trash ------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TrashItem {
    /// Its place in the listing: `/x/<n>` is its thumbnail.
    n: usize,
    source_id: i64,
    #[serde(flatten)]
    item: discard::Trashed,
    /// The folder it was in, within its library folder.
    folder: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Trash {
    items: Vec<TrashItem>,
    bytes: u64,
    /// Some library folders are on this PC's own drives, where deleted
    /// photos go to the Windows Recycle Bin instead.
    recycle_bin: bool,
    /// Library folders that can't be reached right now aren't listed.
    offline: usize,
}

fn trash_listing(state: &AppState) -> CmdResult<Trash> {
    let mut found = Vec::new();
    let (mut recycle_bin, mut offline) = (false, 0);
    for source in state.lib.sources().map_err(err)? {
        let root = Path::new(&source.path);
        if state.reach.is_offline(source.id) {
            offline += 1;
        } else if recycles(root) && !discard::trash_dir(root).is_dir() {
            recycle_bin = true;
        } else {
            found.extend(
                discard::list_trash(root)
                    .into_iter()
                    .map(|t| (source.id, source.path.clone(), t)),
            );
        }
    }
    found.sort_by(|a, b| b.2.at.cmp(&a.2.at).then_with(|| a.2.path.cmp(&b.2.path)));
    let items: Vec<TrashItem> = found
        .iter()
        .enumerate()
        .map(|(n, (source_id, root, item))| TrashItem {
            n,
            source_id: *source_id,
            folder: item
                .from
                .parent()
                .and_then(|d| d.strip_prefix(root).ok())
                .map(|d| d.to_string_lossy().into_owned())
                .unwrap_or_default(),
            item: item.clone(),
        })
        .collect();
    *state.trash.lock() = found.into_iter().map(|(id, _, t)| (id, t)).collect();
    Ok(Trash {
        bytes: items.iter().map(|i| i.item.size).sum(),
        items,
        recycle_bin,
        offline,
    })
}

/// What's in the library folders' trash.
#[tauri::command]
async fn list_trash(state: Shared<'_>) -> CmdResult<Trash> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || trash_listing(&state))
        .await
        .map_err(err)?
}

/// The listed trash entries at these places.
fn trashed(state: &AppState, ns: &[usize]) -> Vec<(i64, discard::Trashed)> {
    let listed = state.trash.lock();
    ns.iter().filter_map(|n| listed.get(*n).cloned()).collect()
}

/// Puts trashed photos back where they were, and into the library again.
/// Returns how many, and the names of those that couldn't be.
#[tauri::command]
async fn restore_trash(
    app: AppHandle,
    state: Shared<'_>,
    ns: Vec<usize>,
) -> CmdResult<(usize, Vec<String>)> {
    let state = state.inner().clone();
    let worker = state.clone();
    let done = tauri::async_runtime::spawn_blocking(move || {
        let state = worker;
        let sources = state.lib.sources().map_err(err)?;
        let mut back: std::collections::HashMap<i64, Vec<PathBuf>> = Default::default();
        let mut failed = Vec::new();
        for (source_id, item) in trashed(&state, &ns) {
            let Some(source) = sources.iter().find(|s| s.id == source_id) else {
                continue;
            };
            match discard::restore(Path::new(&source.path), &item.path) {
                Ok(dest) => back.entry(source_id).or_default().push(dest),
                Err(e) => {
                    log::warn!("couldn't restore {}: {e}", item.path.display());
                    failed.push(item.name);
                }
            }
        }
        let mut restored = 0;
        for (source_id, paths) in back {
            restored += paths.len();
            if let Err(e) = scan::index_files(&state.lib, source_id, &paths) {
                log::warn!("indexing restored photos: {e}");
            }
        }
        log::info!(
            "restored {restored} photos from the trash; {} failed",
            failed.len()
        );
        CmdResult::Ok((restored, failed))
    })
    .await
    .map_err(err)??;
    let _ = app.emit("library-changed", ());
    // Their sidecars carry their stars, albums and what was found: the scan
    // reads them.
    spawn_scan(app, state);
    Ok(done)
}

/// Deletes trashed photos for good: those at `ns`, or with none given the
/// whole trash of every library folder that's reachable.
#[tauri::command]
async fn empty_trash(state: Shared<'_>, ns: Option<Vec<usize>>) -> CmdResult<usize> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let sources = state.lib.sources().map_err(err)?;
        let mut gone = 0;
        match ns {
            Some(ns) => {
                for (source_id, item) in trashed(&state, &ns) {
                    if let Some(source) = sources.iter().find(|s| s.id == source_id) {
                        gone += discard::empty(Path::new(&source.path), Some(&[item.path]))
                            .map_err(err)?;
                    }
                }
            }
            None => {
                for source in sources.iter().filter(|s| !state.reach.is_offline(s.id)) {
                    gone += discard::empty(Path::new(&source.path), None).map_err(err)?;
                }
            }
        }
        log::info!("{gone} photos deleted from the trash for good");
        Ok(gone)
    })
    .await
    .map_err(err)?
}

// ---- changes from other PCs -----------------------------------------------------

#[derive(Serialize)]
struct SyncReview {
    /// The first few hundred, newest photo first.
    changes: Vec<fuji_core::review::Change>,
    /// How many are waiting in all.
    total: usize,
}

/// Changes other PCs made, waiting to be applied or rejected.
#[tauri::command(async)]
fn sync_review(state: Shared) -> CmdResult<SyncReview> {
    let (changes, total) = state.lib.held_page(300).map_err(err)?;
    Ok(SyncReview { changes, total })
}

/// Applies the changes in `apply` (or, with `everything`, every one waiting)
/// and rejects those in `reject`: a rejected
/// change keeps this PC's marks, a rejected deletion puts the file back
/// from the library folder's trash.
#[derive(Clone, Serialize)]
struct ReviewProgress {
    step: fuji_core::review::Step,
    done: usize,
    total: usize,
}

#[tauri::command]
async fn resolve_sync_review(
    app: AppHandle,
    state: Shared<'_>,
    apply: Vec<i64>,
    reject: Vec<i64>,
    everything: bool,
    keep_everything: Option<bool>,
) -> CmdResult<fuji_core::review::Resolved> {
    let state = state.inner().clone();
    let window = app.clone();
    let done = tauri::async_runtime::spawn_blocking(move || {
        use fuji_core::review::Step;
        let start = std::time::Instant::now();
        // The window shows a bar: a few hundred photos on a network share
        // take a while to look for in its trash.
        let last = Mutex::new(std::time::Instant::now() - std::time::Duration::from_secs(1));
        let progress = |step: Step, done: usize, total: usize| {
            let mut last = last.lock();
            if done == total || last.elapsed() > std::time::Duration::from_millis(100) {
                *last = std::time::Instant::now();
                let _ = window.emit("review-progress", ReviewProgress { step, done, total });
            }
        };
        // "Keep all as they are", the ones not shown too.
        if keep_everything == Some(true) {
            let done = state.lib.keep_all_held_with(&progress).map_err(err)?;
            log::info!(
                "changes from other PCs, all kept in {:.1} s: {done:?}",
                start.elapsed().as_secs_f32()
            );
            return CmdResult::Ok(done);
        }
        // "Take all", the ones not shown too.
        let apply = if everything {
            state.lib.held_ids().map_err(err)?
        } else {
            apply
        };
        let done = state
            .lib
            .resolve_held_with(&apply, &reject, &progress)
            .map_err(err)?;
        log::info!(
            "changes from other PCs in {:.1} s: {done:?}",
            start.elapsed().as_secs_f32()
        );
        CmdResult::Ok(done)
    })
    .await
    .map_err(err)??;
    let _ = app.emit("library-changed", ());
    Ok(done)
}

// ---- settings & sync ---------------------------------------------------------

#[tauri::command]
fn save_settings(app: AppHandle, state: Shared, mut settings: Settings) -> CmdResult<()> {
    // Smart search, faces and pets are switched by their own commands (they
    // download and look through the library); a form open since must not
    // switch them back.
    {
        let now = state.settings.read();
        settings.smart_search = now.smart_search;
        settings.smart_gpu = now.smart_gpu;
        settings.faces = now.faces;
        settings.pets = now.pets;
        settings.read_text = now.read_text;
        settings.cache_version = now.cache_version;
    }
    settings.migrate();
    settings.save(&state.settings_path).map_err(err)?;
    // Importing starts over only when what it does has changed: starting it
    // over mid-import ran two at once, copying the same photos twice.
    let import_changed = {
        let now = state.settings.read();
        now.inboxes != settings.inboxes
            || now.import_to != settings.import_to
            || now.parallel_copies != settings.parallel_copies
    };
    state.lib.set_review(settings.review_sync);
    state.lib.set_bold_pets(settings.pets_bold);
    fuji_core::ingest::set_thorough(settings.thorough_copies);
    let new_backup = settings.backup_to != state.settings.read().backup_to;
    let new_network = {
        let now = state.settings.read();
        settings.network != now.network || settings.network_name != now.network_name
    };
    *state.settings.write() = settings;
    if new_backup {
        backup::now();
        let _ = app.emit("backup", state.backup.status(&state));
    }
    if new_network {
        network::now();
        let _ = app.emit("network", state.network.status(&state));
    }
    if import_changed {
        restart_sync(&app, state.inner())
    } else {
        Ok(())
    }
}

#[tauri::command(async)]
fn backup_status(state: Shared) -> backup::Status {
    state.backup.status(&state)
}

#[tauri::command]
fn backup_now() {
    backup::now();
}

#[tauri::command(async)]
fn network_status(state: Shared) -> network::Status {
    state.network.status(&state)
}

#[tauri::command]
fn upload_now() {
    network::now();
}

/// Reads every photo in the library and its backup copy, and compares them.
#[tauri::command]
fn check_backup(app: AppHandle, state: Shared) {
    backup::check(app, state.inner().clone());
}

#[tauri::command]
fn suggest_inboxes() -> Vec<String> {
    settings::suggested_inboxes()
        .into_iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect()
}

fn restart_sync(app: &AppHandle, state: &Arc<AppState>) -> CmdResult<()> {
    let mut slot = state.sync.lock();
    *slot = None;
    let settings = state.settings.read().clone();
    let (present, missing): (Vec<_>, Vec<_>) =
        settings.inboxes.into_iter().partition(|i| i.path.is_dir());
    let Some(library) = settings.import_to.filter(|_| !present.is_empty()) else {
        sync::clear_status();
        let _ = app.emit("sync", serde_json::json!({ "active": false }));
        return match missing.first() {
            Some(i) => Err(format!("Inbox folder {} doesn't exist", i.path.display())),
            None => Ok(()),
        };
    };
    // New shots should show up in the library view immediately. The folder
    // itself is made by the sync thread: the Shield may be asleep, and
    // waiting on it here would freeze the window.
    if state.lib.source_for(&library).map_err(err)?.is_none() {
        state.lib.add_source(&library).map_err(err)?;
    }
    *slot = Some(sync::start(app.clone(), state.clone(), present, library).map_err(err)?);
    match missing.first() {
        Some(i) => Err(format!("Inbox folder {} doesn't exist", i.path.display())),
        None => Ok(()),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CacheInfo {
    bytes: u64,
    path: String,
    backlog: usize,
}

#[tauri::command]
async fn cache_info(state: Shared<'_>) -> CmdResult<CacheInfo> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || CacheInfo {
        bytes: state.cache.disk_usage(),
        path: state.cache.root().to_string_lossy().into_owned(),
        backlog: state.queue.backlog(),
    })
    .await
    .map_err(err)
}

/// Throws away every thumbnail and preview and builds them again, e.g. after
/// an update that shows some photos better. Returns the new cache version.
#[tauri::command]
fn rebuild_thumbnails(app: AppHandle, state: Shared) -> CmdResult<u32> {
    state.cache.clear().map_err(err)?;
    protocol::forget_failures();
    let version = {
        let mut settings = state.settings.write();
        settings.cache_version += 1;
        settings.save(&state.settings_path).map_err(err)?;
        settings.cache_version
    };
    log::info!("rebuilding thumbnails");
    spawn_warm(app, state.inner().clone());
    Ok(version)
}

/// A line for the log from the window: what the player made of a movie.
#[tauri::command]
fn log_note(text: String, problem: bool) {
    let text: String = text.chars().take(600).collect();
    if problem {
        log::warn!("{text}");
    } else {
        log::info!("{text}");
    }
}

#[tauri::command]
fn open_log_folder(app: AppHandle) -> CmdResult<()> {
    let dir = app.path().app_local_data_dir().map_err(err)?.join("logs");
    std::fs::create_dir_all(&dir).map_err(err)?;
    tauri_plugin_opener::open_path(&dir, None::<&str>).map_err(err)
}

/// The warnings and problems most recently written to the log, newest
/// first, for reading in the app.
#[tauri::command]
async fn recent_problems(app: AppHandle) -> CmdResult<Vec<logfile::Entry>> {
    let dir = app.path().app_local_data_dir().map_err(err)?.join("logs");
    tauri::async_runtime::spawn_blocking(move || logfile::recent(&dir, 200))
        .await
        .map_err(err)
}

// ---- app ---------------------------------------------------------------------

/// Brings the window back from by the clock.
fn show_window(app: &AppHandle) {
    quiet::from_tray(app);
}

/// The icon by the clock: click to open, right-click to open or quit.
/// Quits from the icon by the clock. A downloaded update goes in as it
/// quits (and starts the app again, up to date).
fn quit_app(app: &AppHandle) {
    if !update::install(app) {
        app.exit(0)
    }
}

fn add_tray(app: &tauri::App) -> tauri::Result<()> {
    use tauri::menu::PredefinedMenuItem;
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    let open = MenuItem::with_id(app, "open", "Open Fujicloud", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Fujicloud", true, None::<&str>)?;
    // What it's doing and what it costs, kept up to date (see `tray`).
    let line = |id: &str| MenuItem::with_id(app, id, "…", false, None::<&str>);
    let lines = tray::Lines {
        sync: line("sync")?,
        backup: line("backup")?,
        usage: line("usage")?,
        data: line("data")?,
    };
    let menu = Menu::with_items(
        app,
        &[
            &lines.sync,
            &lines.backup,
            &PredefinedMenuItem::separator(app)?,
            &lines.usage,
            &lines.data,
            &PredefinedMenuItem::separator(app)?,
            &open,
            &quit,
        ],
    )?;
    tray::start(app.handle().clone(), lines);
    let mut tray = TrayIconBuilder::with_id("main")
        .tooltip("Fujicloud")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => show_window(app),
            "quit" => quit_app(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

/// Closing the window: keep running by the clock, or quit. Remembered, and
/// done now (the window asked because it was being closed).
#[tauri::command]
fn close_window(app: AppHandle, state: Shared, background: bool) -> CmdResult<()> {
    {
        let mut settings = state.settings.write();
        settings.run_in_background = Some(background);
        settings.save(&state.settings_path).map_err(err)?;
    }
    if background {
        // Closed for real now that the choice is made (see `quiet`).
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.close();
        }
    } else {
        app.exit(0);
    }
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
fn on(yes: bool) -> &'static str {
    if yes { "on" } else { "off" }
}

pub fn run() {
    tauri::Builder::default()
        // Started again while it's running (perhaps hidden by the clock):
        // the window that's there comes forward instead.
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            show_window(app)
        }))
        .on_window_event(|window, event| {
            let tauri::WindowEvent::CloseRequested { api, .. } = event else {
                return;
            };
            let Some(state) = window.app_handle().try_state::<Arc<AppState>>() else {
                return;
            };
            let keep = state.settings.read().run_in_background;
            match keep {
                // Carries on by the clock.
                // Carries on by the clock: the window closes for real (its
                // web view is most of the memory) and comes back from the icon.
                Some(true) => quiet::to_tray(),
                Some(false) => {}
                // Not asked yet: the window asks, then closes or hides.
                None => {
                    api.prevent_close();
                    let _ = window.emit("ask-background", ());
                }
            }
        })
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_drag::init())
        .plugin(tauri_plugin_opener::init())
        .register_asynchronous_uri_scheme_protocol("fuji", |ctx, request, responder| {
            let Some(state) = ctx.app_handle().try_state::<Arc<AppState>>() else {
                responder.respond(
                    tauri::http::Response::builder()
                        .status(503)
                        .body(Vec::new())
                        .unwrap(),
                );
                return;
            };
            let state = state.inner().clone();
            let lane = protocol::lane_for(&request);
            state.queue.clone().push(lane, move || {
                responder.respond(protocol::handle(&state, &request))
            });
        })
        .setup(|app| {
            let data = app.path().app_local_data_dir()?;
            logfile::init(&data.join("logs"), &app.package_info().version.to_string());
            let config = app.path().app_config_dir()?;
            let settings_path = config.join("settings.json");
            let workers = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4);
            // Posters of movies Windows can't decode, once FFmpeg is here.
            fuji_core::ffmpeg::set_dir(&data.join("models"));
            let state = Arc::new(AppState {
                lib: Library::open(&data.join("library.db"))?,
                cache: thumbs::Cache::new(data.join("cache"))?,
                // Leave a core for the UI; decoding is CPU-bound.
                queue: protocol::Queue::start(workers.saturating_sub(1)),
                settings: RwLock::new(Settings::load(&settings_path)),
                settings_path,
                effects: AtomicBool::new(false),
                scanning: AtomicBool::new(false),
                warming: AtomicBool::new(false),
                sync: Mutex::new(None),
                models_dir: data.join("models"),
                smart: smart::Smart::default(),
                reach: reach::Reach::default(),
                backup: backup::Backup::new(data.join("backup.json")),
                network: network::Network::new(data.join("network.json")),
                faces: faces::Faces::default(),
                pets: pets::Pets::default(),
                texts: texts::Texts::default(),
                hardware: Hardware::detect(),
                trash: Mutex::default(),
                movies: movies::Streams::default(),
            });
            movies::sweep(&state.cache.root().join("movies"));
            log::info!(
                "{:?}: model size {:?}",
                state.hardware,
                state.level()
            );
            use_models(&state);
            state.lib.set_review(state.settings.read().review_sync);
            state.lib.set_bold_pets(state.settings.read().pets_bold);
            fuji_core::ingest::set_thorough(state.settings.read().thorough_copies);

            #[cfg(windows)]
            if let Some(window) = app.get_webview_window("main") {
                // Windows 11 Mica: the desktop tint shows through the sidebar.
                let mica = window_vibrancy::apply_mica(&window, Some(true)).is_ok();
                state.effects.store(mica, Ordering::Relaxed);
            }

            {
                // What this run will do in the background, for the log.
                let s = state.settings.read();
                log::info!(
                    "library open: {} folders; smart search {}, graphics card {}, faces {}, pets {}",
                    state.lib.sources().map_or(0, |s| s.len()),
                    on(s.smart_search),
                    on(s.smart_gpu),
                    on(s.faces),
                    on(s.pets)
                );
            }
            if let Err(e) = add_tray(app) {
                log::warn!("no icon by the clock: {e}");
            }
            app.manage(state.clone());
            sidecars::start(app.handle().clone(), state.clone());
            sidecars::flush(&state);
            let handle = app.handle().clone();
            if let Err(e) = restart_sync(&handle, &state) {
                log::warn!("sync: {e}");
            }
            // Right away, not after the scan: the UI already says the model
            // is downloading, and on a big network library the scan is slow.
            smart::spawn(handle.clone(), state.clone());
            faces::spawn(handle.clone(), state.clone());
            pets::spawn(handle.clone(), state.clone());
            texts::spawn(handle.clone(), state.clone());
            reach::spawn(handle.clone(), state.clone());
            quiet::spawn(handle.clone(), state.clone());
            watch::spawn(handle.clone(), state.clone());
            backup::start(handle.clone(), state.clone());
            network::start(handle.clone(), state.clone());
            update::spawn(handle.clone(), state.clone());
            spawn_scan(handle, state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            bootstrap,
            list_photos,
            list_sources,
            photo_detail,
            add_source,
            remove_source,
            rename_source,
            check_drives,
            rescan,
            set_rating,
            set_edit,
            set_flag,
            set_label,
            set_favorite,
            list_albums,
            create_album,
            rename_album,
            delete_album,
            add_to_album,
            remove_from_album,
            open_in_editor,
            reveal,
            open_default,
            save_settings,
            suggest_inboxes,
            backup_status,
            backup_now,
            network_status,
            upload_now,
            cache_info,
            rebuild_thumbnails,
            delete_photos,
            find_duplicates,
            match_pets,
            find_junk,
            keep_junk,
            prepare_movie,
            play_movie,
            movie_chunk,
            leave_movie,
            fetch_converter,
            export_photos,
            drag_files,
            open_folder,
            open_log_folder,
            photo_problem,
            close_window,
            log_note,
            recent_problems,
            list_recipes,
            name_recipe,
            smart_status,
            set_smart_search,
            set_smart_gpu,
            get_models,
            update_status,
            check_for_update,
            install_update,
            faces_status,
            set_faces,
            list_people,
            faces_in,
            name_person,
            name_face,
            remove_from_person,
            move_to_person,
            delete_person,
            set_models,
            check_backup,
            library_health,
            retry_failed,
            list_trash,
            restore_trash,
            empty_trash,
            sync_review,
            resolve_sync_review,
            regroup_people,
            reidentify,
            merge_people,
            hide_people,
            hide_face,
            pets_status,
            text_status,
            set_read_text,
            search_text,
            set_pets,
            search_smart,
            similar_photos,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Fujicloud")
        .run(|app, event| {
            // The window closing leaves the app running by the clock (when
            // that's chosen); only Quit ends it.
            if let tauri::RunEvent::ExitRequested { api, code: None, .. } = event
                && app
                    .try_state::<Arc<AppState>>()
                    .is_some_and(|s| s.settings.read().run_in_background == Some(true))
            {
                api.prevent_exit();
            }
        });
}
