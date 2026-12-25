//! The data of a card on paper. The printer and the PDF file get the same
//! pages from the same code.

use std::cell::RefCell;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use gettextrs::gettext;
use gtk::prelude::*;
use gtk::{cairo, gdk, glib, pango};
use rustix::fs::{MemfdFlags, memfd_create};
use steel_card::Identity;

use crate::photo::Portrait;
use crate::present::{self, Field};
use crate::{CardData, Photo};

/// All measures are in points.
const MARGIN: f64 = 56.0;
const PHOTO_WIDTH: f64 = 99.0;
const PHOTO_HEIGHT: f64 = 132.0;
const LABEL_WIDTH: f64 = 172.0;
const COLUMN_GAP: f64 = 14.0;
const TEXT_SIZE: f64 = 10.5;
/// The name is shaped small and drawn larger. Above 14 points, Pango selects
/// an optical size of the font, and cairo then puts the bold name into the PDF
/// with the regular font.
const NAME_SIZE: f64 = 13.0;
const NAME_SCALE: f64 = 1.8;
/// The distance from one line of a row to the next one.
const LINE: f64 = 14.5;
/// The space above and below the lines of a row.
const PADDING: f64 = 3.5;
/// The baseline of the first line, below the top of the lines.
const ASCENT: f64 = 11.0;
const HEADING_HEIGHT: f64 = 36.0;
const FOOTER_HEIGHT: f64 = 28.0;

const BLACK: f64 = 0.08;
const GREY: f64 = 0.38;
const HAIRLINE: f64 = 0.84;

/// The data that the user saw. It stays the same when the card is removed.
#[derive(Clone)]
pub struct Sheet {
    identity: Arc<Identity>,
    photo: Option<Arc<Portrait>>,
}

/// `Debug` is not derived: all of it is personal data.
impl std::fmt::Debug for Sheet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sheet").finish_non_exhaustive()
    }
}

impl Sheet {
    /// `None` while the card is not read to the photo.
    #[must_use]
    pub fn new(data: &CardData) -> Option<Self> {
        let photo = match &data.photo {
            Photo::Pending => return None,
            Photo::Image(portrait) => Some(Arc::clone(portrait)),
            Photo::Unreadable => None,
        };
        Some(Self {
            identity: Arc::clone(&data.identity),
            photo,
        })
    }

    /// The proposed name of the file. It has the name of the person, which the
    /// user sees before the file is saved.
    #[must_use]
    pub fn file_name(&self) -> String {
        let person = &self.identity.person;
        let name = file_name_part(&format!("{} {}", person.surname, person.given_name));
        let name = if name.is_empty() {
            gettext("Card data")
        } else {
            name
        };
        format!("{name}.pdf")
    }

    /// An operation that draws the pages, on A4 paper if the user does not
    /// select another one.
    pub(crate) fn operation(&self) -> gtk::PrintOperation {
        let operation = gtk::PrintOperation::new();
        let paper = gtk::PaperSize::new(Some(gtk::PAPER_NAME_A4));
        let setup = gtk::PageSetup::new();
        setup.set_paper_size(&paper);
        operation.set_default_page_setup(Some(&setup));
        // The page has its own margins, the same on each printer.
        operation.set_use_full_page(true);
        operation.set_unit(gtk::Unit::Points);
        // The name of the job shows in the queue of the printer: no names.
        operation.set_job_name(&gettext("Card data"));
        operation.set_embed_page_setup(true);

        let pages = Rc::new(RefCell::new(Vec::new()));
        let sheet = self.clone();
        let planned = Rc::clone(&pages);
        operation.connect_begin_print(move |operation, context| {
            let pages = sheet.layout(context);
            operation.set_n_pages(i32::try_from(pages.len()).unwrap_or(i32::MAX));
            planned.replace(pages);
        });
        operation.connect_draw_page(move |_, context, number| {
            let pages = pages.borrow();
            let number = usize::try_from(number).unwrap_or_default();
            if let Some(page) = pages.get(number)
                // A cairo error stays in the context. The export checks the file.
                && let Err(error) = draw_page(context, page, number, pages.len())
            {
                glib::g_warning!("steel", "cannot draw the page: {error}");
            }
        });
        operation
    }

    /// Writes the PDF file. On an error, `destination` is as it was before.
    ///
    /// Do not call it in a future: see `render` in `export.rs`.
    pub fn save(&self, destination: &Path) -> io::Result<()> {
        write_file(destination, &self.render()?)
    }

    /// The PDF. GTK writes it only to a file: a file in memory, which has no
    /// name and goes away with the process, also after a crash.
    pub(crate) fn render(&self) -> io::Result<Vec<u8>> {
        let mut file = File::from(memfd_create("steel-pdf", MemfdFlags::CLOEXEC)?);
        let operation = self.operation();
        operation.set_export_filename(format!("/proc/self/fd/{}", file.as_raw_fd()));
        operation
            .run(gtk::PrintOperationAction::Export, gtk::Window::NONE)
            .map_err(io::Error::other)?;
        let mut pdf = Vec::new();
        file.read_to_end(&mut pdf)?;
        // GTK does not report a write error. A complete file has this end.
        if !pdf.trim_ascii_end().ends_with(b"%%EOF") {
            return Err(io::Error::other("the PDF is not complete"));
        }
        Ok(pdf)
    }

    /// Splits the data into pages.
    fn layout(&self, context: &gtk::PrintContext) -> Vec<Page> {
        let width = context.width() - 2.0 * MARGIN;
        let header = self.header(context, width);
        let mut paginator = Paginator::new(context.height(), header);
        let identity = &self.identity;
        let value_width = width - LABEL_WIDTH - COLUMN_GAP;
        for (title, fields) in [
            (gettext("Person"), present::person_fields(identity)),
            (gettext("Document"), present::document_fields(identity)),
            (gettext("Address"), present::address_fields(identity)),
        ] {
            let rows: Vec<Row> = fields
                .iter()
                .map(|field| Row::new(context, field, value_width))
                .collect();
            let heading = text(context, &title, 13.0, pango::Weight::Bold, width);
            paginator.section(heading, rows);
        }
        paginator.pages
    }

    fn header(&self, context: &gtk::PrintContext, width: f64) -> Header {
        let photo = self
            .photo
            .as_deref()
            .and_then(|portrait| surface(&portrait.texture()));
        let text_width = if photo.is_some() {
            width - PHOTO_WIDTH - 22.0
        } else {
            width
        };
        let person = &self.identity.person;
        let name = text(
            context,
            &format!("{} {}", person.given_name, person.surname),
            NAME_SIZE,
            pango::Weight::Bold,
            text_width / NAME_SCALE,
        );
        // The full name is also in the fields below, so nothing is lost.
        name.set_height(-3);
        name.set_ellipsize(pango::EllipsizeMode::End);
        let date = text(
            context,
            &gettext("Created on {date}").replace("{date}", &present::date(present::today())),
            TEXT_SIZE,
            pango::Weight::Normal,
            text_width,
        );
        let name_height = pixels(name.size().1) * NAME_SCALE;
        let text_height = name_height + 6.0 + pixels(date.size().1);
        let height = if photo.is_some() {
            text_height.max(PHOTO_HEIGHT)
        } else {
            text_height
        };
        Header {
            photo,
            name,
            name_height,
            date,
            height,
        }
    }
}

/// The one function that draws a page.
fn draw_page(
    context: &gtk::PrintContext,
    page: &Page,
    number: usize,
    count: usize,
) -> Result<(), cairo::Error> {
    let cr = context.cairo_context();
    let width = context.width() - 2.0 * MARGIN;
    for piece in &page.pieces {
        match piece {
            Piece::Header(header) => header.draw(&cr, width)?,
            Piece::Heading { y, title } => {
                set_grey(&cr, BLACK);
                cr.move_to(MARGIN, y + 16.0);
                pangocairo::functions::show_layout(&cr, title);
                rule(&cr, y + HEADING_HEIGHT - 4.0, width, 0.9, BLACK)?;
            }
            Piece::Lines {
                y,
                row,
                first,
                count,
            } => {
                row.draw(&cr, *y, *first, *count);
                rule(&cr, y + lines_height(*count) - 0.25, width, 0.5, HAIRLINE)?;
            }
        }
    }
    footer(context, &cr, width, number, count)
}

/// The note on each page, and the page number if there is more than one page.
fn footer(
    context: &gtk::PrintContext,
    cr: &cairo::Context,
    width: f64,
    number: usize,
    count: usize,
) -> Result<(), cairo::Error> {
    let top = context.height() - MARGIN - FOOTER_HEIGHT + 8.0;
    rule(cr, top, width, 0.5, HAIRLINE)?;
    set_grey(cr, GREY);
    let mut note_width = width;
    if count > 1 {
        let page = gettext("Page {page} of {pages}")
            .replace("{page}", &(number + 1).to_string())
            .replace("{pages}", &count.to_string());
        let page = text(context, &page, 8.5, pango::Weight::Normal, width);
        let (page_width, _) = page.size();
        cr.move_to(MARGIN + width - pixels(page_width), top + 7.0);
        pangocairo::functions::show_layout(cr, &page);
        note_width -= pixels(page_width) + 20.0;
    }
    let note = gettext("Steel read this data from the card. This is not an official document.");
    let note = text(context, &note, 8.5, pango::Weight::Normal, note_width);
    cr.move_to(MARGIN, top + 7.0);
    pangocairo::functions::show_layout(cr, &note);
    cr.status()
}

struct Header {
    photo: Option<cairo::ImageSurface>,
    name: pango::Layout,
    /// As it is drawn, after the scale.
    name_height: f64,
    date: pango::Layout,
    height: f64,
}

impl Header {
    fn draw(&self, cr: &cairo::Context, width: f64) -> Result<(), cairo::Error> {
        let mut x = MARGIN;
        if let Some(photo) = &self.photo {
            let (w, h) = (f64::from(photo.width()), f64::from(photo.height()));
            let scale = (PHOTO_WIDTH / w).min(PHOTO_HEIGHT / h);
            cr.save()?;
            cr.translate(MARGIN, MARGIN);
            cr.scale(scale, scale);
            cr.set_source_surface(photo, 0.0, 0.0)?;
            cr.paint()?;
            cr.restore()?;
            set_grey(cr, HAIRLINE);
            cr.set_line_width(0.75);
            cr.rectangle(MARGIN, MARGIN, w * scale, h * scale);
            cr.stroke()?;
            x += PHOTO_WIDTH + 22.0;
        }
        set_grey(cr, BLACK);
        cr.save()?;
        cr.translate(x, MARGIN - 4.0);
        cr.scale(NAME_SCALE, NAME_SCALE);
        cr.move_to(0.0, 0.0);
        pangocairo::functions::show_layout(cr, &self.name);
        cr.restore()?;
        set_grey(cr, GREY);
        cr.move_to(x, MARGIN - 4.0 + self.name_height + 6.0);
        pangocairo::functions::show_layout(cr, &self.date);
        rule(cr, MARGIN + self.height + 14.0, width, 1.5, BLACK)
    }
}

/// A label and a value, both wrapped to their columns.
struct Row {
    label: pango::Layout,
    value: pango::Layout,
}

impl Row {
    fn new(context: &gtk::PrintContext, field: &Field, value_width: f64) -> Self {
        let layout =
            |value: &str, width| text(context, value, TEXT_SIZE, pango::Weight::Normal, width);
        Self {
            label: layout(&field.label, LABEL_WIDTH),
            value: layout(&field.value, value_width),
        }
    }

    fn lines(&self) -> usize {
        let count = self.label.line_count().max(self.value.line_count());
        usize::try_from(count).unwrap_or_default()
    }

    /// Draws the lines from `first`. All lines of one column go before the
    /// other column, so that text from the PDF stays in one piece.
    fn draw(&self, cr: &cairo::Context, y: f64, first: usize, count: usize) {
        for (layout, x, grey) in [
            (&self.label, MARGIN, GREY),
            (&self.value, MARGIN + LABEL_WIDTH + COLUMN_GAP, BLACK),
        ] {
            set_grey(cr, grey);
            let mut baseline = y + PADDING + ASCENT;
            for index in first..first + count {
                let index = i32::try_from(index).unwrap_or(i32::MAX);
                if let Some(line) = layout.line_readonly(index) {
                    cr.move_to(x, baseline);
                    pangocairo::functions::show_layout_line(cr, &line);
                }
                baseline += LINE;
            }
        }
    }
}

enum Piece {
    Header(Header),
    Heading {
        y: f64,
        title: pango::Layout,
    },
    /// Some or all lines of a row.
    Lines {
        y: f64,
        row: Rc<Row>,
        first: usize,
        count: usize,
    },
}

#[derive(Default)]
struct Page {
    pieces: Vec<Piece>,
}

fn lines_height(lines: usize) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let lines = lines as f64;
    lines * LINE + 2.0 * PADDING
}

/// The number of lines that fit into `height`.
fn lines_in(height: f64) -> usize {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let lines = ((height - 2.0 * PADDING) / LINE).floor().max(0.0) as usize;
    lines
}

struct Paginator {
    pages: Vec<Page>,
    y: f64,
    /// The space for text on a page without a header.
    bottom: f64,
}

impl Paginator {
    fn new(page_height: f64, header: Header) -> Self {
        let y = MARGIN + header.height + 16.0;
        Self {
            pages: vec![Page {
                pieces: vec![Piece::Header(header)],
            }],
            y,
            bottom: page_height - MARGIN - FOOTER_HEIGHT,
        }
    }

    fn push(&mut self, piece: Piece) {
        if let Some(page) = self.pages.last_mut() {
            page.pieces.push(piece);
        }
    }

    fn new_page(&mut self) {
        self.pages.push(Page::default());
        self.y = MARGIN;
    }

    /// A heading and its rows. A row moves to the next page if it fits there,
    /// else it goes on over the pages.
    fn section(&mut self, title: pango::Layout, rows: Vec<Row>) {
        let Some(first) = rows.first() else {
            return;
        };
        let room = self.bottom - MARGIN - HEADING_HEIGHT;
        // The heading is never the last thing on a page.
        if self.y + HEADING_HEIGHT + lines_height(first.lines()).min(room) > self.bottom {
            self.new_page();
        }
        self.push(Piece::Heading { y: self.y, title });
        self.y += HEADING_HEIGHT;
        for row in rows.into_iter().map(Rc::new) {
            let lines = row.lines();
            let mut first = 0;
            while first < lines {
                let mut count = lines - first;
                if self.y + lines_height(count) > self.bottom {
                    let fits = lines_in(self.bottom - self.y);
                    let keep = first == 0 && lines_height(count) <= room;
                    if (keep || fits == 0) && self.y > MARGIN {
                        self.new_page();
                        continue;
                    }
                    count = count.min(fits.max(1));
                }
                self.push(Piece::Lines {
                    y: self.y,
                    row: Rc::clone(&row),
                    first,
                    count,
                });
                self.y += lines_height(count);
                first += count;
            }
        }
    }
}

/// A paragraph of `size` points. It wraps in `width`, also inside a long word.
fn text(
    context: &gtk::PrintContext,
    paragraph: &str,
    size: f64,
    weight: pango::Weight,
    width: f64,
) -> pango::Layout {
    let layout = context.create_pango_layout();
    let mut font = pango::FontDescription::from_string("Adwaita Sans, Cantarell, Sans");
    font.set_absolute_size(size * f64::from(pango::SCALE));
    font.set_weight(weight);
    layout.set_font_description(Some(&font));
    #[allow(clippy::cast_possible_truncation)]
    layout.set_width((width * f64::from(pango::SCALE)) as i32);
    layout.set_wrap(pango::WrapMode::WordChar);
    // A hyphen would be a change of the data of the card.
    let attributes = pango::AttrList::new();
    attributes.insert(pango::AttrInt::new_insert_hyphens(false));
    layout.set_attributes(Some(&attributes));
    layout.set_text(paragraph);
    layout
}

fn pixels(pango_units: i32) -> f64 {
    f64::from(pango_units) / f64::from(pango::SCALE)
}

fn set_grey(cr: &cairo::Context, grey: f64) {
    cr.set_source_rgb(grey, grey, grey);
}

fn rule(
    cr: &cairo::Context,
    y: f64,
    width: f64,
    thickness: f64,
    grey: f64,
) -> Result<(), cairo::Error> {
    set_grey(cr, grey);
    cr.set_line_width(thickness);
    cr.move_to(MARGIN, y);
    cr.line_to(MARGIN + width, y);
    cr.stroke()
}

/// The pixels for cairo. `None` when they do not fit into a surface.
fn surface(texture: &gdk::Texture) -> Option<cairo::ImageSurface> {
    let stride = usize::try_from(texture.width()).ok()?.checked_mul(4)?;
    let mut pixels = vec![0; stride.checked_mul(usize::try_from(texture.height()).ok()?)?];
    // The default format of GDK is the format of this cairo surface.
    texture.download(&mut pixels, stride);
    cairo::ImageSurface::create_for_data(
        pixels,
        cairo::Format::ARgb32,
        texture.width(),
        texture.height(),
        i32::try_from(stride).ok()?,
    )
    .ok()
}

/// The text of the card as a part of a file name.
fn file_name_part(text: &str) -> String {
    let clean = text.replace('/', " ");
    let words: Vec<&str> = clean.split_whitespace().collect();
    let joined = words.join(" ");
    // A file name has at most 255 bytes.
    let mut end = joined.len().min(200);
    while !joined.is_char_boundary(end) {
        end -= 1;
    }
    joined[..end].trim_start_matches('.').trim().to_owned()
}

/// A new, empty file in `directory` that only the user can read.
fn staging_file(directory: &Path) -> io::Result<(File, PathBuf)> {
    static NUMBER: AtomicU32 = AtomicU32::new(0);
    loop {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!(".steel-{}-{number}", std::process::id()));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => return Ok((file, path)),
            // A file that an old process with the same number left.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
}

/// Replaces `destination` in one step, so that an error leaves no part of a
/// file. Only the user can read the new file: it has personal data.
pub(crate) fn write_file(destination: &Path, content: &[u8]) -> io::Result<()> {
    let directory = destination.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let (mut file, staging) = staging_file(directory)?;
    let result = file
        .write_all(content)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&staging, destination));
    if result.is_err() {
        // The first error is the one to report.
        let _ = fs::remove_file(&staging);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty directory for one test.
    fn directory(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("steel-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).unwrap();
        path
    }

    fn names(directory: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_file_is_replaced_in_one_step() {
        let directory = directory("replace");
        let file = directory.join("a.pdf");
        write_file(&file, b"old").unwrap();
        write_file(&file, b"new").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"new");
        assert_eq!(names(&directory), ["a.pdf"]);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_left_file_does_not_stop_a_save() {
        let directory = directory("left");
        // The names that the next saves of this process would use.
        let left: Vec<String> = (0..20)
            .map(|number| format!(".steel-{}-{number}", std::process::id()))
            .collect();
        for name in &left {
            fs::write(directory.join(name), b"left").unwrap();
        }
        write_file(&directory.join("a.pdf"), b"new").unwrap();
        assert_eq!(fs::read(directory.join("a.pdf")).unwrap(), b"new");
        assert_eq!(names(&directory).len(), left.len() + 1);
        for name in &left {
            assert_eq!(fs::read(directory.join(name)).unwrap(), b"left");
        }
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_failed_write_leaves_no_file() {
        let directory = directory("failure");
        // A directory has the name of the file, so the last step fails.
        fs::create_dir(directory.join("a.pdf")).unwrap();
        assert!(write_file(&directory.join("a.pdf"), b"new").is_err());
        assert_eq!(names(&directory), ["a.pdf"]);
        let absent = directory.join("absent").join("a.pdf");
        assert_eq!(
            write_file(&absent, b"new").unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn file_names() {
        assert_eq!(file_name_part("Петровић Милица"), "Петровић Милица");
        assert_eq!(file_name_part(" ../a/b\n c "), "a b c");
        assert_eq!(file_name_part("  "), "");
        let long = file_name_part(&"Ћ".repeat(300));
        assert!(long.len() <= 200 && long.chars().all(|c| c == 'Ћ'));
    }
}
