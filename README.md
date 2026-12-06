# Fujicloud

A fast, good-looking photo library for Windows, made with Fujifilm shooters in mind.
It brings a library on a shared network drive (a NAS, a home server, a router with a
USB drive, an NVIDIA Shield), the PCs that use it, and new shots from the camera or
phone into one place, with a Photos-style grid that stays smooth at tens of thousands
of images. It works just as well with a library on one PC's own disk.

```
 ┌────────────┐ card,    ┌──────────────────────────┐   network     ┌──────────────────┐
 │  Camera or │ Wi-Fi or │  Each PC: Fujicloud      │ ────────────▶ │  Network drive   │
 │  phone     │ ───────▶ │  • watches its inboxes   │  checked      │  e.g. \\NAS\Photos │
 └────────────┘  iCloud  │  • indexes + previews    │  copies       │  (the library    │
                         │  • hands off to Photoshop│ ◀──────────── │   every PC uses) │
                         └──────────────────────────┘ browsing, sync└──────────────────┘
```

## What it does

- **Browse everything at once:** justified "photo rows" or a square grid, grouped by
  day, month, year, film simulation, camera, lens or folder. Ctrl + scroll resizes
  thumbnails.
- **Sort and filter the Fujifilm way:** film simulation (read from the camera's
  MakerNote: Classic Chrome, Classic Neg., Acros +R, Reala Ace, ...), plus camera, lens,
  focal length, aperture, shutter speed, ISO, rating, file type and date. Search covers
  names, lenses and film sims.
- **Click to grow:** a photo morphs from its tile to full screen. The cached thumbnail
  shows instantly, a 2560px preview swaps in, and full resolution loads only when you
  zoom past what the preview can show. Scroll to zoom at the cursor, drag to pan,
  double-click or `Z` for 100%, arrows or swipe to move through photos, and a filmstrip
  along the bottom.
- **RAW + JPEG as one photo:** pairs are stacked into one tile, and ratings and labels
  apply to both.
- **Culling:** `1`–`5` stars, `P` pick, `X` reject, `6`–`9` colour labels, and
  multi-select with Ctrl / Shift click. `Ctrl+Z` undoes ratings, flags, labels and
  favourites. *Delete all rejected…* (or `Del`) moves photos to the Recycle Bin, RAW
  twins and sidecars included. Windows has no Recycle Bin for network drives, so from
  a network drive they go to a `.fujicloud-trash` folder in the library instead.
- **People:** turn on *Settings → People* and faces are found and grouped on your PC
  (InsightFace's SCRFD and ArcFace, as Immich uses, downloaded once). Name a group
  under *People → Who's this?*, or a single face in the info panel, and new photos of
  that person are filed under them automatically. Right-click a photo in someone's view
  for *Not them*. If one person was found as two, Ctrl+click both on the People page and
  press *Merge* (or use *Merge with…* on their page); a name is kept. Don't know
  someone? The × on their face (or *Hide* in the right-click menu) hides them, and new
  photos of them stay hidden; *Show hidden people* brings them back. Nothing leaves
  your network.
- **Pets:** turn on *Settings → Pets* and cats and dogs are found (OpenCV's small YOLOX
  detector) and told apart by Meta's DINOv3, a model that sees fine detail. Name each
  pet under *Pets → Which pet is this?*; naming, merging, *Not this pet* and hiding work
  as for people. It learns from you, offline: after every name or correction, each pet
  photo nobody confirmed is sorted again by what your named pets look like in the
  photos you named or confirmed (guesses never count, so a look-alike can't creep in),
  and one nearly as like two of your pets is asked about instead of guessed. Measured on
  450 dogs photographed on different days, in households of four look-alikes with two
  photos of each named: 2.9% filed under the wrong pet rather than 5.4%, and after one
  round of fixing those and naming five more, 0.9% rather than 3.1%. (A classifier
  trained on the names did worse with this few to learn from, so isn't used.)
  Clicking a pet still to name opens a small sheet over the page: its photos to scroll
  through, a name to type or one of your pets' names to tap, then straight on to the
  next. Each animal in a photo is found and named on its own, and marked in the
  sheet when a photo has several. *Match them for me* files every unnamed picture
  under the named pet it looks most like, and keeps doing so for new photos: on test
  cats 98% of a household's own pictures were filed (89% normally) with 1 in 1,000
  under the wrong pet, but 1 to 3 in 100 pictures of other people's cats came along
  too, so it's off until asked for and undone with one click.
- **Find duplicates:** *Duplicates* in the sidebar finds byte-for-byte copies (the same
  shot imported twice) and, with smart search on, the same picture saved again (resized
  for the web, re-saved, converted). Those must be at least 99.5% the same, picture to
  picture, so bursts and the same scene taken again a moment later aren't counted. The best of each group (highest rated, then most pixels) is marked *KEEP*, and
  one click rejects the rest, ready for *Delete all rejected*.
- **Favourites and albums:** press `.` or the heart to favourite, separate from stars.
  Albums live in the sidebar; add photos from the right-click menu, the viewer or the
  info panel.
- **Works with Adobe:** "Edit in Photoshop" (`Ctrl+E`) finds the newest Photoshop
  install and opens the RAF in Camera Raw when there is one. Ratings and labels are
  written to `.xmp` sidecars so Lightroom and Bridge see them. Existing sidecars are
  edited in place, so develop settings are kept.
- **Simple edits:** in the viewer, *Adjust* (`R`) crops (free, original, square, 4:5,
  3:2 or 16:9), straightens (±45°) and brightens or darkens. The file itself is never
  changed: the edit is kept in the library and in the photo's sidecar, written as
  Lightroom's own crop and exposure settings, so other PCs show it and Lightroom opens
  a RAW cropped the same way (Lightroom reads sidecars for RAW files only). Crops made
  in Lightroom show up here too. Grid, viewer and JPEG exports all use the edit;
  *Reset* undoes it.
- **Laptops stay in sync:** ratings, picks, labels, favourites and albums travel in the
  sidecars next to the photos, so every PC that opens a shared library sees the same
  choices. Changes made while the network drive is unreachable are saved once it's back.
  So does what the models found (faces, pets, smart search) and the names given: a
  laptop opening photos another has looked at takes its results instead of working
  them out again, and knows who's who.
- **See what another PC changed before it's applied:** when a rescan finds that another
  PC (or Lightroom) changed stars, picks, labels, favourites or albums, or deleted
  photos, *N changes from other PCs · Review* appears in the sidebar. The overview shows
  each photo with what would change (★2 → ★5, Pick → Reject, added to an album, deleted)
  and lets you accept or decline it, photo by photo. A deletion you decline puts the
  file back from the library folder's `.fujicloud-trash`. A RAW+JPEG pair is one change.
  It says which PC made each change and when. Changes to different things merge:
  stars set on one PC and an album added on another both survive, and only where both
  changed the same thing does the later one win.
  Switch it off in Settings to accept everything as it comes. Other PCs' changes are
  looked for at start, on *Rescan*, and when you come back to the window after a
  while. Saving what the models found, or a name, never writes this PC's stars or
  albums over another's: the file is checked first, and its marks are left as they are.
- **Camera and phone sync over your network:** new shots that land in an inbox folder
  (the camera's PC AutoSave folder, iCloud for Windows' *iCloud Photos* folder, or any
  other) are copied into the library, filed as `YYYY/YYYY-MM-DD/`, several files at
  a time. Every copy is checked against the original (by size and both ends; in full
  with *Check every copy byte for byte*). Thumbnails and previews are
  rendered from the local copy *while* it uploads, so a new photo can be browsed the
  moment it arrives. Optionally the inbox file goes to the Recycle Bin once its copy
  checks out (never for iCloud, where that would delete it from the phone).
- **Backup:** point *Settings → Backup* at a second drive or your OneDrive folder and
  the library is mirrored there in the background (after imports and every few
  hours), every copy checked. Nothing is ever deleted from the backup, and the sidebar
  shows when it last finished.
- **When the network drive is off:** the library stays browsable from the thumbnail cache,
  new shots wait on the PC and are copied when it's back, and nothing is removed from
  the library because a share went quiet.
- **Before and after:** edits are matched to the shot they came from: a PSD, a TIFF, or
  an `-Edit.jpg` next to the original or in a subfolder. Press `C` (or *Before / After*
  in the viewer) to see the camera's version and your edit **side by side**, or on
  one image with a **slider** you drag across. Zoom and pan move both sides together,
  so you can compare the same eye or the same sky at 100%. Edits get a badge in the
  grid and inherit the original's date, camera and location. Select any two photos and
  right-click to compare them, too.
- **HEIC and HEIF:** iPhone photos and Fujifilm's HEIF mode (`.HEIC`, `.HIF`) get
  thumbnails and previews with a built-in decoder, so no Microsoft Store codec is
  needed. Rotation and the iPhone's Display P3 colour are handled, and HEIC or PNG
  pictures that were saved with a `.jpg` name show up too. Fujifilm's **HLG** HEIFs (and
  PQ HDR files) are tone-mapped for ordinary screens, with highlights rolled off
  instead of looking flat and grey.
- **The rest of the iPhone:** Live Photos (the still and its movie as one tile, with
  *LIVE* in the viewer to play it), videos (`.MOV`, `.MP4`) with their length, date and
  place, ProRAW `.DNG` and PNG screenshots. iPhone **HEVC** movies play at once even on
  a PC that can't decode them: FFmpeg (30 MB, fetched once, ahead of time) converts
  the movie on this PC while the viewer plays what's made so far, about a second
  behind, and the converted copy (up to 4K) is kept so next time it just plays.
- **Esc goes back:** it closes whatever is open (a photo, a dialog, a selection), and
  then steps back to the screen you were on before. The mouse's back button and Alt+←
  do the same.
- **Clean up:** finds photos that are probably useless, on this PC: black frames, blank
  ones, blown-out ones and blurred ones. Each photo's thumbnail is measured (none of
  1,000 ordinary test photos was flagged), and with smart search on its model is asked
  too, which catches milder blur and camera shake (under 1 in 100 ordinary photos
  flagged, so those are listed as *Probably blurry*). Nothing is deleted on its
  say-so: look through them, then move one, several, a whole group or all of them to
  the trash, or *Keep* the ones that aren't useless so they aren't offered again.
- **Photoshop files in the grid:** layered PSD/PSB and TIFF files get thumbnails and
  previews from their flattened image (8- or 16-bit, compressed or not). Colour is
  managed, so Adobe RGB and ProPhoto edits look the same as they do in Photoshop
  rather than washed out.
- **Recipe cards:** the full in-camera film recipe is read from every shot: film
  simulation, grain, Color Chrome and FX Blue, white balance and its shift, dynamic
  range, highlight/shadow, color, sharpness, noise reduction, clarity and monochrome
  toning. Photos are grouped by recipe in the sidebar. You can name a recipe
  ("My Kodachrome"), copy it as text, or group the grid by recipe.
- **Places and a world map:** GPS from the camera (via location sync in the FUJIFILM
  XApp) is turned into "Kyoto, Japan" offline, using 171k GeoNames places built into the
  app. Shots without GPS borrow the location of a geotagged shot from the same half
  hour. *Places* shows a 3D globe with photo bubbles that split apart as you zoom; click
  one to see its photos. The globe works offline, and street detail is added when
  you're online.
- **Search by what's in the photo:** type "golden hour at the beach" or "dog in the
  snow". Google's SigLIP model runs on your PC through ONNX Runtime (a one-time
  download, enabled with the ✦ in the search box). Photos are analysed on your
  **graphics card** through DirectML (any DirectX 12 GPU: NVIDIA, AMD or Intel; the
  discrete one on laptops that have two), and on the CPU if there isn't one. Each
  photo is analysed once from its cached thumbnail, and a search over 100k photos takes
  about 20 ms. Right-click any photo to *Find similar photos*. Nothing leaves your
  network.
- **Models sized to the PC:** the app looks at the processors, memory and graphics card
  and picks a model size (Settings → *Analysis models* to choose yourself):

  | Size | For | Smart search | Faces |
  |---|---|---|---|
  | Light | 4 processors or less than 8 GB | SigLIP base | buffalo_l (ArcFace R50) |
  | Standard | most PCs | SigLIP 2 base | buffalo_l (ArcFace R50) |
  | Best | a graphics card with 4 GB+ or 12+ processors, and 16 GB | SigLIP 2 large | antelopev2 (ArcFace R100) |

  On Flickr30k's 1,000 test photos, a caption's photo comes first 60% of the time with
  Light, 85% with Standard and 88.5% with Best (in the top five: 81%, 96%, 98%). On 475
  AgeDB faces of 60 people, Best keeps 88% of a person's faces together against 82%,
  with no strangers merged either way. PCs sharing a library through sidecars can run
  different sizes: each analyses with its own models.
- **One search box for everything:** "Mochi at the beach in 2024, 4 stars or more" is a
  pet, a year, a rating and a description. Names of people and pets, towns and
  countries, albums, years and months ("july 2024", "last year"), stars, picks,
  favourites, RAW, videos and "red label" become filters (shown as chips under the
  box); the rest is the description. Put a word in "quotes" to keep it as description.
- **Search the writing in photos:** turn on *Settings → Text in photos* and signs,
  menus, labels, tickets and screenshots are read on this PC (PaddleOCR's PP-OCRv5
  mobile models, 21 MB, once), so typing "harbour" finds the photo of the sign. On 120
  street photos from Total-Text it found 85% of the words written level at about
  1,000 px (71% from a 512 px thumbnail), a little over half of slanted ones and a
  quarter of curved ones. Photos you've opened are read from the larger preview.
- **Trash:** photos deleted from the library's drive wait in *Trash* (in
  `.fujicloud-trash` on that drive) with who deleted them and when; put them back
  where they were, with their stars, albums and names, or empty it.
- **Library health:** one screen for whether the index is sound, every folder is
  reachable, changes are saved and backed up, other PCs' changes are waiting, and what
  each analysis still has to do, each with its button. The backup is read back and
  compared with the library once a month (or on *Check now*), so a copy gone bad on a
  failing drive is found.
- **Export and share:** right-click → *Export…* (`Ctrl+Shift+E`) for JPEGs sized for the
  web (2048 px) or Instagram (1080 px wide), full-size JPEGs or the original files.
  Exports are upright sRGB, keep the date and camera, and leave the location out unless
  you ask. Or drag photos straight out of the grid into Explorer, Photoshop, a browser
  upload or a chat.
- Histogram, full EXIF, drag a folder onto the window to add it, and Windows 11 Mica.

## Install (Windows)

Every push builds an installer on GitHub Actions. Open the latest **Build** run under
the repo's *Actions* tab, download **Fujicloud-Windows-installer**, and run the
`.exe` (per-user install, no admin needed) or the `.msi`. The version shown next to
*Fujicloud* in the sidebar ends in the build number: `v0.2.29` came from Build #29.

**Updates install themselves.** Every build of `main` that passes its checks is
published as a GitHub release with a signed installer and `latest.json`. Installed
copies look for it a few minutes after starting and every 6 hours, download it in the
background, and check its signature against the key built into the app. With the
window closed (running by the clock) they install and restart straight away, unless
photos are being imported or backed up; with it open, *Update ready · Restart* appears
in the sidebar, and it goes in the next time the app is quit. Settings → Updates has
*Check for updates* and a switch to turn automatic installs off.

Signing needs the repository secret `TAURI_SIGNING_PRIVATE_KEY` (the private key made
with `npx tauri signer generate`; its public half is in `src-tauri/tauri.conf.json`).
Without it, builds still make installers, but they aren't signed for updating and no
release is published.

## Set up your library and camera sync

1. **Choose where the library lives.** For one PC, any folder on it. For several PCs
   sharing one library, a folder on a network drive: turn on file sharing on that
   device (a NAS, a home server, a router with a USB drive; on an NVIDIA Shield,
   *Settings → Device Preferences → Storage → Transfer files over local network*) and
   check you can open it in File Explorer, e.g. `\\NAS\Photos`.
2. **Add it in Fujicloud.** Paste the folder (or click *Browse…*) on the welcome
   screen, on every PC that should share it. Indexing starts immediately; thumbnails build in
   the background, and whatever is on screen always goes first.
3. **Send photos from the camera.** Install FUJIFILM **PC AutoSave**, pair the camera,
   and note the folder it saves into.
4. **Turn on sync.** In *Settings → Import and sync*, add the PC AutoSave folder
   (and *iCloud Photos* if iCloud for Windows is installed; Fujicloud offers the ones it
   finds) under *Inbox folders*, and set *Copy new photos to* to the library
   folder.

**For speed:** put the network drive on Ethernet, keep laptops on 5/6 GHz Wi-Fi, and raise
*Parallel copies* (4–6 works well over SMB). The first full thumbnail build over the
network takes a while for a big library; after that, everything comes from the local
cache.

### If the smart search model won't download

Fujicloud fetches the model from huggingface.co the first time you turn on smart
search, and resumes if the connection drops. If your network blocks Hugging Face
(some antivirus web filters, routers and ISPs do), download the files in a browser
instead, from a network that allows it, and put them in
`%LOCALAPPDATA%\app.fujicloud.desktop\models\siglip-base-patch16-224\`:

- [tokenizer.json](https://huggingface.co/Xenova/siglip-base-patch16-224/resolve/main/tokenizer.json)
- [text_model_quantized.onnx](https://huggingface.co/Xenova/siglip-base-patch16-224/resolve/main/onnx/text_model_quantized.onnx)
- [vision_model_fp16.onnx](https://huggingface.co/Xenova/siglip-base-patch16-224/resolve/main/onnx/vision_model_fp16.onnx)
  for the graphics card, and/or
  [vision_model_quantized.onnx](https://huggingface.co/Xenova/siglip-base-patch16-224/resolve/main/onnx/vision_model_quantized.onnx)
  for the CPU

Then switch smart search off and on in Settings. It uses the files it finds there.

### If something goes wrong

Fujicloud keeps a log at `%LOCALAPPDATA%\app.fujicloud.desktop\logs\fujicloud.log`
(*Settings → Help → Open log folder*). A photo it can't read is skipped and noted
there, with the reason, instead of stopping the app. Include that file when reporting
a problem. If thumbnails look wrong after an update, *Settings → Rebuild thumbnails*
makes them all again.

## Why it's fast

| Layer | Choice | Why |
| --- | --- | --- |
| App shell | [Tauri 2](https://tauri.app) (Rust) | Uses Windows' built-in WebView2: ~10 MB installer and low RAM, versus ~150 MB for Electron. |
| UI | Svelte 5 (runes) + Vite 8 | Compiles to plain DOM updates with no virtual DOM. The UI is ~70 KB gzipped; the map loads only when you open Places. |
| Grid | Custom virtualised layout | Layout for 50k photos takes ~12 ms, and only on-screen tiles exist in the DOM. Measured at 60 fps median while flinging through 43k photos. |
| Images | `fuji://` protocol + `<img>` | No base64 over IPC. The webview decodes off the main thread, and URLs are immutable so they're cached. |
| Scheduling | 3-lane worker pool | The open photo comes first, then the visible thumbnails (LIFO, so a fast scroll serves what's on screen *now*), then background warm-up. |
| Decoding | DCT-domain downscale + SIMD resize | A 26 MP JPEG decodes at 1/8 size for thumbnails: ~60 ms thumbnail / ~150 ms preview per core. |
| RAW | RAF embedded JPEG | Reads a few MB from the RAF header instead of demosaicing 50 MB of X-Trans data. |
| Index | SQLite (WAL) | Incremental rescans only touch new or changed files. Ratings survive rescans. |
| Network | Parallel directory walk + metadata reads | SMB is latency-bound, so many requests stay in flight at once. |
| Smart search | SigLIP / SigLIP 2 via ONNX Runtime + DirectML | fp16 on the GPU (batches of 32); on the CPU, int8 for SigLIP and fp32 for SigLIP 2 (its int8 picture model loses half its accuracy, and fp16 runs 2.5× slower on CPUs). Results are stored as 8-bit vectors (~770 bytes per photo, 75 MB per 100k in RAM) and searched by a brute-force scan with no index to maintain. |
| Map | MapLibre GL (WebGL) + Supercluster | A GPU-rendered globe, loaded only when you open Places. Clustering 100k points takes milliseconds. |
| Places | GeoNames gazetteer bucketed in a 1° grid | Offline reverse geocoding in microseconds per photo. |

## Project layout

```
crates/fuji-core/   Rust core, tested on its own
  raf.rs            RAF container → embedded JPEG
  fuji.rs           Fujifilm MakerNote (film simulation, grain, DR)
  meta.rs           EXIF extraction
  decode.rs         PSD/TIFF decoding and ICC colour conversion to sRGB
  thumbs.rs         thumbnail/preview pipeline + disk cache
  db.rs             SQLite index, RAW+JPEG pairing, edit linking, culling
  scan.rs           parallel incremental scanning
  ingest.rs         inbox → library filing
  xmp.rs            Lightroom/Bridge-compatible sidecars
  geo.rs            offline reverse geocoding (GeoNames, bundled)
  embed.rs          SigLIP image/text embeddings (ONNX Runtime)
  search.rs         8-bit vector index for smart search
src-tauri/          desktop shell: commands, fuji:// protocol, camera sync, smart search jobs
src/                Svelte UI (grid, viewer, info panel, settings)
```

## Develop

Prerequisites: Node 22+, Rust (stable), and on Windows the
[Tauri prerequisites](https://tauri.app/start/prerequisites/) (WebView2 ships with
Windows 11).

```sh
npm install
npm run tauri dev        # the desktop app, with hot reload
npm run dev              # UI only, in a browser, with a generated demo library
                         #   ?days=3000 → ~50k photos   ?empty → onboarding screen
npm run tauri build      # installer → target/release/bundle/
pwsh scripts/fetch-directml.ps1   # Windows: DirectML runtime for GPU smart search
npm run tauri build -- --config src-tauri/tauri.directml.conf.json   # …bundled with it
cargo test -p fuji-core  # core tests (add `-- --ignored` to test the real search model)
cargo run --release -p fuji-core --example thumb_bench [photo.jpg]
```

## Roadmap ideas

- Direct camera import over PTP/IP (no PC AutoSave needed).
- Group bursts into stacks using smart search vectors.
- Import a phone's location history (GPX / Google Takeout) for shots taken without
  location sync.

## Credits

Place names © [GeoNames](https://www.geonames.org) (CC BY 4.0). Map data ©
OpenStreetMap contributors, tiles by [OpenFreeMap](https://openfreemap.org). Country
borders from Natural Earth via `world-atlas`. Smart search uses Google's SigLIP and SigLIP 2 models,
via the [Xenova](https://huggingface.co/Xenova/siglip-base-patch16-224) and
[onnx-community](https://huggingface.co/onnx-community/siglip2-base-patch16-224-ONNX) ONNX exports. HEIC decoding by
[heic-decoder](https://github.com/Multipad-cyber/heic-decoder-rust); test images from
[heic-rs](https://github.com/tbraun96/heic-rs). Face detection and recognition use
[InsightFace](https://github.com/deepinsight/insightface)'s "buffalo_l" models, SCRFD and
ArcFace, from [Immich's copy](https://huggingface.co/immich-app/buffalo_l) (and the
"antelopev2" ArcFace R100 for the Best size, [likewise](https://huggingface.co/immich-app/antelopev2)) (InsightFace's
pretrained models are for non-commercial use, such as a personal library); the face tests
use example photos from [face_recognition](https://github.com/ageitgey/face_recognition)
and [LFW](https://vis-www.cs.umass.edu/lfw/), downloaded at test time.
Text in photos is read with [PaddleOCR](https://github.com/PaddlePaddle/PaddleOCR)'s
PP-OCRv5 mobile models (Apache 2.0, the
[official ONNX exports](https://huggingface.co/PaddlePaddle/PP-OCRv5_mobile_rec_onnx)); it was
measured on [Total-Text](https://github.com/cs-chan/Total-Text-Dataset).
Pets are found with [YOLOX](https://github.com/opencv/opencv_zoo/tree/main/models/object_detection_yolox)
(Apache 2.0), also from OpenCV's model zoo, and told apart with Meta's
[DINOv3](https://github.com/facebookresearch/dinov3) (under Meta's DINOv3 License, via the
[onnx-community ONNX export](https://huggingface.co/onnx-community/dinov3-vitb16-pretrain-lvd1689m-ONNX)); the pet tests use
[ImageNet sample images](https://github.com/EliSchwartz/imagenet-sample-images) and
[Oxford-IIIT Pet](https://www.robots.ox.ac.uk/~vgg/data/pets/) (CC BY-SA 4.0) photos,
downloaded at test time.
