//! The picture of the card. The design is our own: it has no coat of arms and
//! does not copy the official card.

use std::sync::Arc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{gdk, glib, graphene, gsk, pango};
use steel_card::Identity;

use crate::photo::Portrait;

use crate::present::{Level, Status};
use crate::{Photo, motion_allowed};

/// Width divided by height of a card of the size ID-1.
const ASPECT: f32 = 85.6 / 54.0;
const MIN_WIDTH: i32 = 240;
const NATURAL_WIDTH: i32 = 440;
/// All measures of the design are for a card of this width.
const DESIGN_WIDTH: f32 = 420.0;

mod imp {
    use std::cell::{Cell, RefCell};
    use std::fmt;
    use std::sync::Arc;

    use super::*;

    /// The text on the card. `Default` is a card without data.
    #[derive(Default)]
    pub struct Content {
        pub given_name: String,
        pub surname: String,
        pub number: String,
        pub status: Option<Status>,
    }

    /// The text is personal data.
    impl fmt::Debug for Content {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("Content").finish_non_exhaustive()
        }
    }

    #[derive(Debug)]
    pub struct CardPicture {
        pub photo: gtk::Picture,
        pub spinner: adw::Spinner,
        pub content: RefCell<Content>,
        /// The photo in `photo`.
        pub portrait: RefCell<Option<Arc<Portrait>>>,
        pub pointer: Cell<Option<(f32, f32)>>,
    }

    impl Default for CardPicture {
        fn default() -> Self {
            Self {
                photo: gtk::Picture::new(),
                spinner: adw::Spinner::new(),
                content: RefCell::default(),
                portrait: RefCell::default(),
                pointer: Cell::default(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for CardPicture {
        const NAME: &'static str = "SteelCardPicture";
        type Type = super::CardPicture;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            class.set_css_name("card-picture");
            class.set_accessible_role(gtk::AccessibleRole::Group);
        }
    }

    impl ObjectImpl for CardPicture {
        fn constructed(&self) {
            self.parent_constructed();
            let object = self.obj();
            self.photo.add_css_class("card-photo");
            self.photo.set_content_fit(gtk::ContentFit::Cover);
            self.photo.set_overflow(gtk::Overflow::Hidden);
            self.photo
                .update_property(&[gtk::accessible::Property::Label(&gettext(
                    "Photo of the card holder",
                ))]);
            self.photo.set_parent(&*object);
            self.spinner.set_parent(&*object);
            self.photo.set_visible(false);
            self.spinner.set_visible(false);

            // A light that follows the pointer.
            let motion = gtk::EventControllerMotion::new();
            motion.connect_motion(glib::clone!(
                #[weak]
                object,
                move |_, x, y| {
                    #[allow(clippy::cast_possible_truncation)]
                    object.imp().pointer.set(Some((x as f32, y as f32)));
                    object.queue_draw();
                }
            ));
            motion.connect_leave(glib::clone!(
                #[weak]
                object,
                move |_| {
                    object.imp().pointer.set(None);
                    object.queue_draw();
                }
            ));
            object.add_controller(motion);
        }

        fn dispose(&self) {
            self.photo.unparent();
            self.spinner.unparent();
        }
    }

    impl WidgetImpl for CardPicture {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            // GTK wants a measure of each child before its allocation.
            self.photo.measure(orientation, -1);
            self.spinner.measure(orientation, -1);
            if orientation == gtk::Orientation::Horizontal {
                (MIN_WIDTH, NATURAL_WIDTH, -1, -1)
            } else {
                let width = if for_size < 0 { MIN_WIDTH } else { for_size };
                let height = (width as f32 / ASPECT).round() as i32;
                (height, height, -1, -1)
            }
        }

        #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
        fn size_allocate(&self, width: i32, _height: i32, _baseline: i32) {
            let photo = photo_area(width as f32);
            let allocation = gtk::Allocation::new(
                photo.x().round() as i32,
                photo.y().round() as i32,
                photo.width().round() as i32,
                photo.height().round() as i32,
            );
            self.photo.size_allocate(&allocation, -1);
            let size = 32.min(allocation.width());
            self.spinner.size_allocate(
                &gtk::Allocation::new(
                    allocation.x() + (allocation.width() - size) / 2,
                    allocation.y() + (allocation.height() - size) / 2,
                    size,
                    size,
                ),
                -1,
            );
        }

        #[allow(clippy::cast_precision_loss)]
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let object = self.obj();
            let (width, height) = (object.width() as f32, object.height() as f32);
            let unit = width / DESIGN_WIDTH;
            let bounds = graphene::Rect::new(0.0, 0.0, width, height);
            let card = gsk::RoundedRect::from_rect(bounds, 18.0 * unit);
            let content = self.content.borrow();

            snapshot.append_outset_shadow(
                &card,
                &gdk::RGBA::new(0.0, 0.0, 0.0, 0.28),
                0.0,
                3.0,
                0.0,
                10.0,
            );
            snapshot.push_rounded_clip(&card);
            draw_background(snapshot, width, height);
            draw_chip(snapshot, unit);
            if let Some(status) = &content.status {
                draw_badge(snapshot, object.upcast_ref(), status, width);
            }
            draw_text(snapshot, object.upcast_ref(), &content, width, height);
            if !self.photo.is_visible() || self.photo.paintable().is_none() {
                draw_silhouette(snapshot, &photo_area(width));
            }
            object.snapshot_child(&self.photo, snapshot);
            object.snapshot_child(&self.spinner, snapshot);
            if let Some((x, y)) = self.pointer.get()
                && motion_allowed(&*object)
            {
                draw_shine(snapshot, &bounds, x, y);
            }
            snapshot.pop();
            // An edge, so that the card stands out on a dark background.
            let edge = gdk::RGBA::new(1.0, 1.0, 1.0, 0.14);
            snapshot.append_border(&card, &[1.0; 4], &[edge; 4]);
        }
    }
}

glib::wrapper! {
    pub struct CardPicture(ObjectSubclass<imp::CardPicture>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl CardPicture {
    /// Shows the text of a new card. The photo is not there yet.
    pub fn set_identity(&self, identity: &Identity, status: Option<Status>) {
        let content = imp::Content {
            given_name: identity.person.given_name.clone(),
            surname: identity.person.surname.clone(),
            number: identity.document.number.clone(),
            status,
        };
        let label = gettext("Card of {name}. Document number {number}. {validity}")
            .replace(
                "{name}",
                &format!("{} {}", content.given_name, content.surname),
            )
            .replace("{number}", &content.number)
            .replace(
                "{validity}",
                content.status.as_ref().map_or("", |status| &status.text),
            );
        self.update_property(&[gtk::accessible::Property::Label(&label)]);
        self.imp().content.replace(content);
        self.queue_draw();
    }

    pub fn set_photo(&self, photo: &Photo) {
        let imp = self.imp();
        imp.spinner.set_visible(matches!(photo, Photo::Pending));
        let portrait = match photo {
            Photo::Image(portrait) => Some(portrait),
            Photo::Pending | Photo::Unreadable => None,
        };
        // The certificates come later, with the same photo.
        let same = match (imp.portrait.borrow().as_ref(), portrait) {
            (Some(shown), Some(portrait)) => Arc::ptr_eq(shown, portrait),
            (shown, portrait) => shown.is_none() && portrait.is_none(),
        };
        if !same {
            self.show_portrait(portrait.cloned());
        }
        self.queue_draw();
    }

    fn show_portrait(&self, portrait: Option<Arc<Portrait>>) {
        let imp = self.imp();
        let texture = portrait.as_ref().map(|portrait| portrait.texture());
        imp.photo.set_visible(texture.is_some());
        imp.photo.set_paintable(texture.as_ref());
        imp.portrait.replace(portrait);
    }

    /// Removes all data of the card.
    pub fn clear(&self) {
        let imp = self.imp();
        imp.content.replace(imp::Content::default());
        self.show_portrait(None);
        imp.spinner.set_visible(false);
        self.reset_property(gtk::AccessibleProperty::Label);
        self.queue_draw();
    }
}

fn photo_area(width: f32) -> graphene::Rect {
    let unit = width / DESIGN_WIDTH;
    let height = width / ASPECT;
    let top = 80.0 * unit;
    graphene::Rect::new(24.0 * unit, top, 128.0 * unit, height - top - 24.0 * unit)
}

fn color(hex: u32, alpha: f32) -> gdk::RGBA {
    let [_, r, g, b] = hex.to_be_bytes();
    gdk::RGBA::new(
        f32::from(r) / 255.0,
        f32::from(g) / 255.0,
        f32::from(b) / 255.0,
        alpha,
    )
}

fn white(alpha: f32) -> gdk::RGBA {
    gdk::RGBA::new(1.0, 1.0, 1.0, alpha)
}

fn draw_background(snapshot: &gtk::Snapshot, width: f32, height: f32) {
    let unit = width / DESIGN_WIDTH;
    let bounds = graphene::Rect::new(0.0, 0.0, width, height);
    snapshot.append_linear_gradient(
        &bounds,
        &graphene::Point::new(0.0, 0.0),
        &graphene::Point::new(width, height),
        &[
            gsk::ColorStop::new(0.0, color(0x001f_5c99, 1.0)),
            gsk::ColorStop::new(0.55, color(0x0048_539a, 1.0)),
            gsk::ColorStop::new(1.0, color(0x007d_4a85, 1.0)),
        ],
    );
    // Thin waves, as on security paper but with our own shape.
    let waves = gsk::PathBuilder::new();
    for line in 0_u8..16 {
        let y = height * 0.50 + f32::from(line) * 9.0 * unit;
        let bend = f32::from(line) * 2.5 * unit;
        waves.move_to(-4.0, y);
        waves.cubic_to(
            width * 0.28,
            y + 46.0 * unit - bend,
            width * 0.55,
            y - 120.0 * unit + bend,
            width + 4.0,
            y - 52.0 * unit,
        );
    }
    snapshot.append_stroke(
        &waves.to_path(),
        &gsk::Stroke::new(unit.max(0.6)),
        &white(0.11),
    );
}

fn draw_chip(snapshot: &gtk::Snapshot, unit: f32) {
    let area = graphene::Rect::new(24.0 * unit, 24.0 * unit, 46.0 * unit, 36.0 * unit);
    let chip = gsk::RoundedRect::from_rect(area, 7.0 * unit);
    snapshot.push_rounded_clip(&chip);
    snapshot.append_linear_gradient(
        &area,
        &area.top_left(),
        &area.bottom_right(),
        &[
            gsk::ColorStop::new(0.0, color(0x00f6_d98a, 1.0)),
            gsk::ColorStop::new(1.0, color(0x00c9_9a3c, 1.0)),
        ],
    );
    snapshot.pop();
    // The contacts.
    let (x, y, w, h) = (area.x(), area.y(), area.width(), area.height());
    let lines = gsk::PathBuilder::new();
    for row in [1.0 / 3.0, 2.0 / 3.0] {
        lines.move_to(x, y + h * row);
        lines.line_to(x + w * 0.32, y + h * row);
        lines.move_to(x + w * 0.68, y + h * row);
        lines.line_to(x + w, y + h * row);
    }
    lines.add_rounded_rect(&gsk::RoundedRect::from_rect(
        graphene::Rect::new(x + w * 0.32, y + h * 0.18, w * 0.36, h * 0.64),
        5.0 * unit,
    ));
    lines.move_to(x + w * 0.5, y);
    lines.line_to(x + w * 0.5, y + h * 0.18);
    lines.move_to(x + w * 0.5, y + h * 0.82);
    lines.line_to(x + w * 0.5, y + h);
    snapshot.append_stroke(
        &lines.to_path(),
        &gsk::Stroke::new(1.2 * unit),
        &color(0x007a_5512, 0.75),
    );
}

/// One paragraph of at most two lines, with a size in pixels of the design.
fn layout(
    widget: &gtk::Widget,
    text: &str,
    size: f32,
    weight: pango::Weight,
    width: f32,
) -> pango::Layout {
    let layout = widget.create_pango_layout(Some(text));
    let mut font = widget
        .pango_context()
        .font_description()
        .unwrap_or_default();
    font.set_absolute_size(f64::from(size) * f64::from(pango::SCALE));
    font.set_weight(weight);
    layout.set_font_description(Some(&font));
    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
    layout.set_width((width * pango::SCALE as f32) as i32);
    layout.set_wrap(pango::WrapMode::WordChar);
    // The limit of lines is for one paragraph, so a line break must not start
    // another one.
    layout.set_single_paragraph_mode(true);
    layout.set_ellipsize(pango::EllipsizeMode::End);
    layout.set_height(-2);
    layout
}

fn draw_layout(
    snapshot: &gtk::Snapshot,
    layout: &pango::Layout,
    x: f32,
    y: f32,
    color: &gdk::RGBA,
) {
    snapshot.save();
    snapshot.translate(&graphene::Point::new(x, y));
    snapshot.append_layout(layout, color);
    snapshot.restore();
}

/// The validity, as a pill in the top right corner.
#[allow(clippy::cast_precision_loss)]
fn draw_badge(snapshot: &gtk::Snapshot, widget: &gtk::Widget, status: &Status, width: f32) {
    let unit = width / DESIGN_WIDTH;
    let text = layout(
        widget,
        &status.text,
        (13.0 * unit).max(10.0),
        pango::Weight::Bold,
        width - 130.0 * unit,
    );
    let (text_width, text_height) = text.pixel_size();
    let (text_width, text_height) = (text_width as f32, text_height as f32);
    let dot = 8.0 * unit;
    let padding = 11.0 * unit;
    let pill_width = text_width + dot + 7.0 * unit + 2.0 * padding;
    let pill_height = text_height + 9.0 * unit;
    let x = width - 24.0 * unit - pill_width;
    // The same middle line as the chip.
    let y = 42.0 * unit - pill_height / 2.0;
    let pill = gsk::RoundedRect::from_rect(
        graphene::Rect::new(x, y, pill_width, pill_height),
        pill_height / 2.0,
    );
    snapshot.push_rounded_clip(&pill);
    snapshot.append_color(&gdk::RGBA::new(0.0, 0.0, 0.08, 0.42), pill.bounds());
    snapshot.pop();

    let dot_color = match status.level {
        Level::Good => color(0x008f_f0a4, 1.0),
        Level::Warning => color(0x00f8_e45c, 1.0),
        Level::Bad => color(0x00ff_7b63, 1.0),
        Level::Neutral => white(0.8),
    };
    let area = graphene::Rect::new(x + padding, y + (pill_height - dot) / 2.0, dot, dot);
    snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(area, dot / 2.0));
    snapshot.append_color(&dot_color, &area);
    snapshot.pop();
    draw_layout(
        snapshot,
        &text,
        x + padding + dot + 7.0 * unit,
        y + (pill_height - text_height) / 2.0,
        &white(1.0),
    );
}

#[allow(clippy::cast_precision_loss)]
fn draw_text(
    snapshot: &gtk::Snapshot,
    widget: &gtk::Widget,
    content: &imp::Content,
    width: f32,
    height: f32,
) {
    let unit = width / DESIGN_WIDTH;
    let x = 172.0 * unit;
    let text_width = width - x - 20.0 * unit;
    let line = |text: &str, size: f32, weight| {
        let layout = layout(widget, text, size, weight, text_width);
        layout.set_height(-1);
        layout
    };
    let height_of = |layout: &pango::Layout| layout.pixel_size().1 as f32;

    // The number ends on the same line as the photo.
    let mut bottom = height - 21.0 * unit;
    if !content.number.is_empty() {
        let number = line(&content.number, 19.0 * unit, pango::Weight::Medium);
        bottom -= height_of(&number);
        draw_layout(snapshot, &number, x, bottom, &white(1.0));
        let label = line(
            &gettext("Document number"),
            (12.0 * unit).max(9.0),
            pango::Weight::Normal,
        );
        bottom -= height_of(&label);
        draw_layout(snapshot, &label, x, bottom, &white(0.82));
    }

    // The name has the room above that. The clip is for fonts with tall lines.
    let top = 76.0 * unit;
    snapshot.push_clip(&graphene::Rect::new(x, top, text_width, bottom - top));
    let surname_line = height_of(&line(&content.surname, 23.0 * unit, pango::Weight::Bold));
    let mut y = top;
    for (part, rest) in [(&content.given_name, surname_line), (&content.surname, 0.0)] {
        let name = layout(widget, part, 23.0 * unit, pango::Weight::Bold, text_width);
        if height_of(&name) > bottom - y - rest {
            name.set_height(-1);
        }
        draw_layout(snapshot, &name, x, y, &white(1.0));
        y += height_of(&name);
    }
    snapshot.pop();
}

/// The place of the photo while there is none.
fn draw_silhouette(snapshot: &gtk::Snapshot, area: &graphene::Rect) {
    let rounded = gsk::RoundedRect::from_rect(*area, 8.0);
    snapshot.push_rounded_clip(&rounded);
    snapshot.append_color(&white(0.16), area);
    let (x, y, w, h) = (area.x(), area.y(), area.width(), area.height());
    let person = gsk::PathBuilder::new();
    person.add_circle(&graphene::Point::new(x + w * 0.5, y + h * 0.38), w * 0.2);
    person.add_circle(&graphene::Point::new(x + w * 0.5, y + h * 1.05), w * 0.42);
    snapshot.append_fill(&person.to_path(), gsk::FillRule::Winding, &white(0.28));
    snapshot.pop();
}

fn draw_shine(snapshot: &gtk::Snapshot, bounds: &graphene::Rect, x: f32, y: f32) {
    let radius = bounds.width() * 0.6;
    snapshot.append_radial_gradient(
        bounds,
        &graphene::Point::new(x, y),
        radius,
        radius,
        0.0,
        1.0,
        &[
            gsk::ColorStop::new(0.0, white(0.16)),
            gsk::ColorStop::new(1.0, white(0.0)),
        ],
    );
}
