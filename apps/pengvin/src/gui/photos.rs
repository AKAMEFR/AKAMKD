//! The Photos page: the photos photo mode saved and the ones the title's phone camera took, newest first, and
//! one of them shown large.

use super::{App, Page, open, post, s, short, view};
use pengvin_gui::PhotoItem;
use pengvin_gui::slint::{Image, Model, Rgba8Pixel, SharedPixelBuffer, SharedString};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

/// The longer side of a photo in the grid, in pixels.
const THUMB: u32 = 480;

type Pixels = SharedPixelBuffer<Rgba8Pixel>;

/// A file's size and when it was written: a photo that changed since it was read is read again.
type Stamp = (u64, Option<SystemTime>);

#[derive(Default)]
pub(super) struct Photos {
    listing: Arc<()>,
    files: HashMap<PathBuf, Stamp>,
    /// Each photo's small picture as it was last read; `None` for one that could not be read.
    thumbs: HashMap<PathBuf, (Stamp, Option<Image>)>,
    thumb_side: u32,
    reading: bool,
    pending: Option<PathBuf>,
}

/// Validate the name without formatting a timestamp for the dashboard counter.
fn photo_parts(path: &Path) -> Option<(&str, &str, u32)> {
    if path.extension()? != "png" {
        return None;
    }
    let mut parts = path.file_stem()?.to_str()?.strip_prefix("photo-")?.split('-');
    let (date, time) = (parts.next()?, parts.next()?);
    let digits = |part: &str, length| part.len() == length && part.bytes().all(|byte| byte.is_ascii_digit());
    if !digits(date, 8) || !digits(time, 6) {
        return None;
    }
    let nth = match parts.next() {
        Some(nth) if !nth.starts_with(['+', '0']) => nth.parse().ok().filter(|&n| n > 1)?,
        Some(_) => return None,
        None => 1,
    };
    parts.next().is_none().then_some((date, time, nth))
}

fn taken(path: &Path) -> Option<(String, u32)> {
    let (date, time, nth) = photo_parts(path)?;
    let at = format!("{}-{}-{} {}:{}:{}", &date[..4], &date[4..6], &date[6..], &time[..2], &time[2..4], &time[4..]);
    Some((at, nth))
}

/// The title's record kind for a photo of its phone camera.
const PHONE_KIND: u32 = 5;

/// Whether the title named this file as a phone photo: `GA8`, digits, `_`, the photo's number. The camera takes
/// square photos; the `GA4` file beside each is the same one widened with blurred sides.
fn phone_name(path: &Path) -> bool {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    path.file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix("GA8"))
        .and_then(|rest| rest.split_once('_'))
        .is_some_and(|(slot, number)| digits(slot) && digits(number))
}

fn phone_header(file: &mut std::fs::File) -> Option<[u8; 40]> {
    let mut head = [0; 40];
    file.read_exact(&mut head).ok()?;
    if &head[..4] != b"ASAV" || head[8..12] != PHONE_KIND.to_le_bytes() {
        return None;
    }
    Some(head)
}

fn phone_time(path: &Path) -> Option<libc::time_t> {
    let head = phone_header(&mut std::fs::File::open(path).ok()?)?;
    libc::time_t::try_from(u64::from_le_bytes(head[32..].try_into().ok()?)).ok()
}

/// The phone photos under `saves`, which holds one folder per title with its `storage` in it.
fn phone_files(saves: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    std::fs::read_dir(saves).into_iter().flatten().flatten()
        .filter(|title| title.file_type().is_ok_and(|ty| ty.is_dir()))
        .flat_map(|title| files(&title.path().join("storage")))
        .filter(|path| phone_name(path))
}

fn files(folder: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    std::fs::read_dir(folder).into_iter().flatten().flatten()
        .filter(|entry| entry.file_type().is_ok_and(|ty| ty.is_file()))
        .map(|entry| entry.path())
}

/// The photos photo mode saved in `folder` and the phone photos under `saves`, newest first, each with when it
/// was taken.
#[cfg(test)]
fn list(folder: &Path, saves: &Path) -> Vec<(PathBuf, String)> {
    list_while(folder, saves, || true)
}

fn list_while(folder: &Path, saves: &Path, current: impl Fn() -> bool) -> Vec<(PathBuf, String)> {
    let mut found: Vec<_> = files(folder)
        .take_while(|_| current())
        .filter_map(|path| Some((taken(&path)?, path)))
        .chain(phone_files(saves).take_while(|_| current())
            .filter_map(|path| Some(((crate::run::clock::journal(phone_time(&path)?), 1), path))))
        .collect();
    if !current() { return Vec::new(); }
    found.sort_unstable_by(|a, b| b.cmp(a));
    found.into_iter().map(|((at, _), path)| (path, at)).collect()
}

fn stamp(path: &Path) -> Stamp {
    path.metadata().map(|file| (file.len(), file.modified().ok())).unwrap_or_default()
}

/// Position the file at the picture and bound reads to its length. Embedded JPEGs have a
/// 12-byte tag after four offsets, and other data after the image that must never be copied.
fn picture(path: &Path) -> Option<(std::fs::File, u64)> {
    const LIMIT: u64 = 128 << 20;
    let mut file = std::fs::File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    if size > LIMIT { return None; }
    if photo_parts(path).is_some() { return Some((file, size)); }
    let head = phone_header(&mut file)?;
    let tag = u64::from(u32::from_le_bytes(head[20..24].try_into().ok()?)) + 16;
    file.seek(SeekFrom::Start(tag)).ok()?;
    let mut header = [0; 12];
    file.read_exact(&mut header).ok()?;
    if &header[..4] != b"JPEG" { return None; }
    let length = u64::from(u32::from_le_bytes(header[8..].try_into().ok()?));
    (tag + 12 + length <= size).then_some((file, length))
}

fn copy_photo(from: &Path, expected: Stamp, to: &Path) -> std::io::Result<()> {
    if let Ok(path) = to.canonicalize() && (path == from.canonicalize()? || phone_name(&path)) {
        return Err(std::io::Error::other("choose another file"));
    }
    let (source, size) = picture(from).ok_or_else(|| std::io::Error::other("the photo can’t be read"))?;
    let mut file = tempfile::NamedTempFile::new_in(to.parent().unwrap_or(Path::new(".")))?;
    if std::io::copy(&mut source.take(size), &mut file)? != size || stamp(from) != expected {
        return Err(std::io::Error::other("the photo changed"));
    }
    file.persist(to)?;
    Ok(())
}

fn pixels(picture: image::DynamicImage) -> Pixels {
    let picture = picture.into_rgba8();
    Pixels::clone_from_slice(picture.as_raw(), picture.width(), picture.height())
}

fn decode(path: &Path, side: u32) -> Option<Pixels> {
    let (mut file, size) = picture(path)?;
    if photo_parts(path).is_some() {
        return decode_reader(BufReader::new(file), side);
    }
    // A JPEG inside a record needs a zero-based seekable view for the decoder.
    let mut jpeg = vec![0; usize::try_from(size).ok()?];
    file.read_exact(&mut jpeg).ok()?;
    decode_reader(Cursor::new(jpeg), side)
}

fn decode_reader(input: impl BufRead + Seek, side: u32) -> Option<Pixels> {
    let mut reader = image::ImageReader::new(input).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(192 << 20);
    reader.limits(limits);
    let mut image = reader.decode().ok()?;
    if image.width().max(image.height()) > side {
        image = image.thumbnail(side, side);
    }
    Some(pixels(image))
}

pub(super) fn open_folder() {
    let folder = pengvin_core::paths::photos();
    let _ = std::fs::create_dir_all(&folder);
    open(&folder.to_string_lossy());
}

impl App {
    pub(super) fn leave_photos(&self) {
        self.show_photo(-1, false);
        // Keep a pending full-size decoder serialized until its callback runs.
        {
            let mut state = self.state.borrow_mut();
            state.photos = Photos { reading: state.photos.reading, ..Photos::default() };
        }
        self.app().set_photos(Default::default());
        self.app().set_photo_files(false);
    }

    pub(super) fn fill_photos(&self, offscreen: bool) {
        let saves = self.state.borrow().snapshot.as_ref()
            .and_then(|snapshot| snapshot.loaded.as_ref().ok())
            .map(|loaded| loaded.resolved.settings.paths.saves.to_path_buf())
            .unwrap_or_default();
        self.show_photos_in(pengvin_core::paths::photos(), saves, offscreen);
    }

    fn show_photos_in(&self, folder: PathBuf, saves: PathBuf, offscreen: bool) {
        let listing = Arc::new(());
        let token = Arc::downgrade(&listing);
        self.state.borrow_mut().photos.listing = listing;
        if !offscreen && self.app().get_page() != Page::Photos {
            std::thread::spawn(move || {
                let current = |_: &PathBuf| token.strong_count() != 0;
                let count = files(&folder).take_while(current).filter(|path| photo_parts(path).is_some()).count()
                    + phone_files(&saves).take_while(current).filter(|path| phone_time(path).is_some()).count();
                post(move |app| {
                    if token.strong_count() != 0 {
                        app.app().set_photo_count(s(count.to_string()));
                    }
                });
            });
            return;
        }
        let scan = token.clone();
        let read = move || list_while(&folder, &saves, || scan.strong_count() != 0)
            .into_iter().take_while(|_| scan.strong_count() != 0).map(|(path, when)| {
                let stamp = stamp(&path);
                (path, stamp, when)
            }).collect();
        if offscreen {
            return self.list_photos(read(), true);
        }
        std::thread::spawn(move || {
            if token.strong_count() == 0 { return; }
            let files = read();
            post(move |app| {
                if token.strong_count() != 0 {
                    app.list_photos(files, false);
                }
            });
        });
    }

    fn list_photos(&self, files: Vec<(PathBuf, Stamp, String)>, offscreen: bool) {
        let app = self.app();
        app.set_photo_count(s(files.len().to_string()));
        if !offscreen && app.get_page() != Page::Photos {
            return;
        }
        let shown = self.zoomed_photo();
        let mut state = self.state.borrow_mut();
        let photos = &mut state.photos;
        let mut wanted = Vec::new();
        let mut items = Vec::with_capacity(files.len());
        let mut current = HashMap::with_capacity(files.len());
        // Target 1/128 of available RAM for RGBA thumbnails. Reuse smaller cached sizes
        // across refreshes so a fluctuating budget does not repeatedly rebuild the grid.
        let pixels = (pengvin_linux::mem::available() / 128 / 4).clamp(2_000_000, 24_000_000);
        let side = ((pixels / files.len().max(1)).isqrt() as u32).clamp(1, THUMB);
        let side = if photos.thumb_side != 0 && side >= photos.thumb_side && side < photos.thumb_side * 2 {
            photos.thumb_side
        } else {
            if photos.thumb_side != side { photos.thumbs.clear(); }
            side
        };
        photos.thumb_side = side;
        for (path, stamp, when) in files {
            let thumb = match photos.thumbs.get(&path) {
                Some((read, thumb)) if *read == stamp => thumb.clone().unwrap_or_default(),
                _ => {
                    wanted.push((items.len(), path.clone(), stamp));
                    Image::default()
                }
            };
            items.push(PhotoItem { path: s(path.to_string_lossy()), when: s(when), thumb, own: photo_parts(&path).is_some() });
            current.insert(path, stamp);
        }
        let still = shown.and_then(|path| {
            let file = Path::new(path.as_str());
            if current.get(file) != photos.files.get(file) { return None; }
            items.iter().position(|item| item.path == path)
        });
        photos.files = current;
        photos.thumbs.retain(|path, _| photos.files.contains_key(path));
        let listing = Arc::downgrade(&photos.listing);
        drop(state);
        app.set_photo_files(items.iter().any(|item| item.own));
        app.set_photos(view::model(items));
        match still.and_then(|row| i32::try_from(row).ok()) {
            Some(row) => app.set_photo_zoomed(row),
            None => self.show_photo(-1, offscreen),
        }
        if wanted.is_empty() { return; }
        let read = move |(row, path, stamp): (usize, PathBuf, Stamp)| {
            let small = decode(&path, side);
            (row, path, stamp, small)
        };
        if offscreen {
            return self.show_thumbs(wanted.into_iter().map(read).collect());
        }
        std::thread::spawn(move || {
            let mut jobs = wanted.into_iter();
            while listing.strong_count() != 0 {
                let batch: Vec<_> = jobs.by_ref().take(4)
                    .take_while(|_| listing.strong_count() != 0).map(read).collect();
                if batch.is_empty() { break; }
                let token = listing.clone();
                let (done, delivered) = std::sync::mpsc::channel();
                post(move |app| {
                    if token.strong_count() != 0 { app.show_thumbs(batch); }
                    let _ = done.send(());
                });
                // Only the worker waits. A busy event loop can retain at most one batch.
                if delivered.recv().is_err() { break; }
            }
        });
    }

    fn show_thumbs(&self, read: Vec<(usize, PathBuf, Stamp, Option<Pixels>)>) {
        let model = self.app().get_photos();
        for (row, path, stamp, small) in read {
            if self.state.borrow().photos.files.get(&path) != Some(&stamp) { continue; }
            let small = small.map(Image::from_rgba8);
            if let Some(small) = &small && let Some(mut item) = model.row_data(row)
                && Path::new(item.path.as_str()) == path
            {
                item.thumb = small.clone();
                model.set_row_data(row, item);
            }
            self.state.borrow_mut().photos.thumbs.insert(path, (stamp, small));
        }
    }

    fn photo_at(&self, row: i32) -> Option<SharedString> {
        Some(self.app().get_photos().row_data(usize::try_from(row).ok()?)?.path)
    }

    fn zoomed_photo(&self) -> Option<SharedString> {
        self.photo_at(self.app().get_photo_zoomed())
    }

    /// Shows the photo in `row` large: its small picture at once, the whole one when it is read. A row the
    /// list does not have closes it.
    pub(super) fn show_photo(&self, row: i32, offscreen: bool) {
        let app = self.app();
        app.set_photo_full(Image::default());
        app.set_photo_failed(false);
        let path = self.photo_at(row).map(|path| PathBuf::from(path.as_str()));
        app.set_photo_zoomed(if path.is_some() { row } else { -1 });
        self.state.borrow_mut().photos.pending = path;
        self.read_photo(offscreen);
    }

    fn read_photo(&self, offscreen: bool) {
        let mut state = self.state.borrow_mut();
        if state.photos.reading { return; }
        let Some(path) = state.photos.pending.take() else { return };
        let Some(&expected) = state.photos.files.get(&path) else { return };
        state.photos.reading = true;
        drop(state);
        let file = path.clone();
        let show = move |app: &App, read: Option<Pixels>| {
            app.state.borrow_mut().photos.reading = false;
            if app.state.borrow().photos.pending.is_some() {
                return app.read_photo(false);
            }
            if app.zoomed_photo().is_some_and(|shown| Path::new(shown.as_str()) == path)
                && app.state.borrow().photos.files.get(&path) == Some(&expected)
            {
                if let Some(read) = read {
                    app.app().set_photo_full(Image::from_rgba8(read));
                } else {
                    app.app().set_photo_failed(true);
                }
            }
        };
        let read = move || decode(&file, 4096);
        if offscreen { return show(self, read()); }
        std::thread::spawn(move || {
            let read = read();
            post(move |app| show(app, read));
        });
    }

    pub(super) fn save_photo(&self, row: i32) {
        let Some(item) = usize::try_from(row).ok().and_then(|row| self.app().get_photos().row_data(row)) else {
            return;
        };
        if self.app().get_photo_saving() || self.app().get_photo_full().size().width == 0 {
            return;
        }
        let from = PathBuf::from(item.path.as_str());
        let Some(&expected) = self.state.borrow().photos.files.get(&from) else { return };
        // A phone photo has no file of its own to name the copy after: `photo-20261212-163811.jpg`, from its time.
        let name = if item.own {
            from.file_name().unwrap_or_default().to_string_lossy().into_owned()
        } else {
            format!("photo-{}.jpg", item.when.replace(['-', ':'], "").replace(' ', "-"))
        };
        let Some(to) = pengvin_gui::pick_save_file("Save a copy of the photo", &name) else {
            return;
        };
        self.app().set_photo_saving(true);
        std::thread::spawn(move || {
            let result = copy_photo(&from, expected, &to);
            post(move |app| {
                app.app().set_photo_saving(false);
                match result {
                    Ok(()) => app.success(format!("Photo saved to {}", short(&to))),
                    Err(error) => app.app().set_message(s(format!("Couldn’t save the photo: {error}"))),
                }
            });
        });
    }

    /// Deletes the photo in `row` and shows the one that takes its place, or the last one after the last.
    pub(super) fn delete_photo(&self, row: i32, offscreen: bool) {
        let Some(path) = self.photo_at(row) else {
            return;
        };
        // A phone photo is the title's to delete, from its own gallery.
        if taken(Path::new(path.as_str())).is_none() {
            return;
        }
        let file = Path::new(path.as_str());
        if self.state.borrow().photos.files.get(file) != Some(&stamp(file)) {
            self.show_photo(-1, offscreen);
            self.fill_photos(offscreen);
            return self.app().set_message(s("The photo changed. Nothing was deleted."));
        }
        if let Err(error) = std::fs::remove_file(file) {
            return self.app().set_message(s(format!("Couldn’t delete the photo: {error}")));
        }
        let mut state = self.state.borrow_mut();
        state.photos.listing = Arc::new(());
        let files = self.app().get_photos().iter().filter(|item| item.path != path).filter_map(|item| {
            let path = PathBuf::from(item.path.as_str());
            let stamp = *state.photos.files.get(&path)?;
            Some((path, stamp, item.when.to_string()))
        }).collect();
        drop(state);
        self.list_photos(files, offscreen);
        let last = i32::try_from(self.app().get_photos().row_count()).unwrap_or(i32::MAX) - 1;
        self.show_photo(row.min(last), offscreen);
    }
}

#[cfg(test)]
mod tests {
    use super::super::{assemble, preferences::Preferences};
    use super::*;
    use pengvin_gui::AppWindow;

    /// 2026-12-10, early or late by the time zone: between the days the tests' photo mode files are named for.
    const PHONE_TIME: u64 = 1_796_871_427;

    /// A record as the title writes one for a phone photo, holding a small JPEG `width` wide.
    fn phone_record(kind: u32, width: u32) -> Vec<u8> {
        let mut jpeg = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(width, 27, image::Rgb([40, 80, 120])).write_to(&mut jpeg, image::ImageFormat::Jpeg).unwrap();
        let jpeg = jpeg.into_inner();
        let mut record = vec![0; 0x170];
        record[..4].copy_from_slice(b"ASAV");
        record[8..12].copy_from_slice(&kind.to_le_bytes());
        record[20..24].copy_from_slice(&0x170u32.to_le_bytes());
        record[32..40].copy_from_slice(&PHONE_TIME.to_le_bytes());
        record.extend([0; 16]);
        record.extend(b"JPEG");
        for _ in 0..2 {
            record.extend(u32::try_from(jpeg.len()).unwrap().to_le_bytes());
        }
        record.extend(jpeg);
        record.extend(b"JSON");
        record
    }

    #[test]
    fn photos_list_newest_first_and_leave_out_other_files() {
        let saves = tempfile::tempdir().unwrap();
        let storage = saves.path().join("7952987A/storage");
        std::fs::create_dir_all(&storage).unwrap();
        std::fs::write(storage.join("GA811_987924115"), phone_record(PHONE_KIND, 48)).unwrap();
        // The same photo widened, a save of another kind under a photo's name, and names that are not a photo's.
        std::fs::write(storage.join("GA411_987924115"), phone_record(PHONE_KIND, 48)).unwrap();
        std::fs::write(storage.join("GA812_1170865671"), phone_record(1, 48)).unwrap();
        std::fs::write(storage.join("GA8_x"), phone_record(PHONE_KIND, 48)).unwrap();
        std::fs::write(storage.join("GA811"), phone_record(PHONE_KIND, 48)).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let names = [
            "photo-20261212-163811.png",
            "photo-20261212-163811-2.png",
            "photo-20261212-163811-10.png",
            "photo-20261213-000000.png",
            "photo-20251231-235959.png",
            // Not photo mode's names.
            "photo-20261212-163811.jpg",
            "photo-20261212-163811-2-3.png",
            "photo-20261212-1638.png",
            "photo-2026121x-163811.png",
            "photo-20261212-163811-b.png",
            "shot-20261212-163811.png",
            "notes.txt",
        ];
        for name in names {
            std::fs::write(folder.path().join(name), "").unwrap();
        }

        let found = list(folder.path(), saves.path());
        let listed: Vec<_> = found.iter().map(|(path, _)| path.file_name().unwrap().to_string_lossy().into_owned()).collect();

        assert_eq!(
            listed,
            [
                "photo-20261213-000000.png",
                "photo-20261212-163811-10.png",
                "photo-20261212-163811-2.png",
                "photo-20261212-163811.png",
                "GA811_987924115",
                "photo-20251231-235959.png",
            ]
        );
        assert_eq!(found[3].1, "2026-12-12 16:38:11");
    }

    #[test]
    fn a_deleted_photo_leaves_the_folder_and_the_next_one_takes_its_place() {
        let _surface = pengvin_gui::Offscreen::new(800, 600).expect("offscreen window");
        let home = tempfile::tempdir().unwrap();
        let app = assemble(AppWindow::new().unwrap(), Preferences::fresh(home.path().join("gui.json")), None, None, None);
        let folder = home.path().join("photos");
        std::fs::create_dir(&folder).unwrap();
        let (newest, middle, oldest) = ("photo-20261214-000000.png", "photo-20261213-090000.png", "photo-20261212-163811.png");
        std::fs::write(folder.join(newest), "not a picture").unwrap();
        for name in [middle, oldest] {
            image::RgbaImage::from_pixel(64, 36, image::Rgba([40, 80, 120, 255])).save(folder.join(name)).unwrap();
        }
        // A phone photo, older than all of them and 48 wide.
        let phone = "GA811_987924115";
        let storage = home.path().join("saves/7952987A/storage");
        std::fs::create_dir_all(&storage).unwrap();
        std::fs::write(storage.join(phone), phone_record(PHONE_KIND, 48)).unwrap();
        app.show_photos_in(folder.clone(), home.path().join("saves"), true);
        // Each photo's name, whether its small picture was read, and then the one shown large with its width.
        let seen = || {
            let ui = app.app();
            let grid: Vec<_> = ui.get_photos().iter().map(|item| (Path::new(item.path.as_str()).file_name().unwrap().to_string_lossy().into_owned(), item.thumb.size().width > 0)).collect();
            (grid, ui.get_photo_zoomed(), ui.get_photo_full().size().width)
        };
        let row = |name: &str, read| (name.to_owned(), read);

        assert_eq!(seen(), (vec![row(newest, false), row(middle, true), row(oldest, true), row(phone, true)], -1, 0));

        app.show_photo(1, true);
        assert_eq!(seen().1, 1);
        assert_eq!(seen().2, 64);

        app.delete_photo(1, true);
        assert!(!folder.join(middle).exists() && folder.join(oldest).exists() && folder.join(newest).exists());
        assert_eq!(seen(), (vec![row(newest, false), row(oldest, true), row(phone, true)], 1, 64));

        app.delete_photo(1, true);
        assert_eq!(seen(), (vec![row(newest, false), row(phone, true)], 1, 48));

        // The title's own photo is not the launcher's to delete.
        app.delete_photo(1, true);
        assert!(storage.join(phone).exists());
        assert_eq!(seen(), (vec![row(newest, false), row(phone, true)], 1, 48));

        app.delete_photo(0, true);
        assert_eq!(seen(), (vec![row(phone, true)], 0, 48));
        assert!(!folder.join(newest).exists());
    }
}
