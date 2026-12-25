//! A drawing of the card reader. With a reader, the card moves into its slot.
//! With less motion, or when the card waits, it stays in front of the slot.

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk};

use crate::motion_allowed;

const WIDTH: i32 = 168;
const HEIGHT: i32 = 176;
/// The vertical position of the slot.
const SLOT: f32 = 66.0;
/// The top of the card at the start and at the end of the insertion.
const START: f32 = 80.0;
const END: f32 = 36.0;
/// The top of the card without motion.
const REST: f32 = 70.0;

mod imp {
    use std::cell::{Cell, OnceCell};

    use super::*;

    #[derive(Debug, Default)]
    pub struct ReaderArt {
        pub has_reader: Cell<bool>,
        pub still: Cell<bool>,
        /// The position in one cycle of the animation, from 0 to 1.
        pub time: Cell<f64>,
        pub animation: OnceCell<adw::TimedAnimation>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ReaderArt {
        const NAME: &'static str = "SteelReaderArt";
        type Type = super::ReaderArt;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            // Only decoration: the title below says the same.
            class.set_accessible_role(gtk::AccessibleRole::Presentation);
        }
    }

    impl ObjectImpl for ReaderArt {
        fn constructed(&self) {
            self.parent_constructed();
            let object = self.obj();
            let target = adw::CallbackAnimationTarget::new(glib::clone!(
                #[weak]
                object,
                move |time| {
                    object.imp().time.set(time);
                    object.queue_draw();
                }
            ));
            let animation = adw::TimedAnimation::new(&*object, 0.0, 1.0, 3200, target);
            animation.set_easing(adw::Easing::Linear);
            // Without end.
            animation.set_repeat_count(0);
            self.animation.set(animation).expect("set one time");

            let settings = object.settings();
            settings.connect_gtk_enable_animations_notify(glib::clone!(
                #[weak]
                object,
                move |_| object.update_animation()
            ));
            settings.connect_gtk_interface_reduced_motion_notify(glib::clone!(
                #[weak]
                object,
                move |_| object.update_animation()
            ));
        }
    }

    impl WidgetImpl for ReaderArt {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let size = if orientation == gtk::Orientation::Horizontal {
                WIDTH
            } else {
                HEIGHT
            };
            (size, size, -1, -1)
        }

        fn map(&self) {
            self.parent_map();
            self.obj().update_animation();
        }

        fn unmap(&self) {
            self.parent_unmap();
            self.obj().update_animation();
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let object = self.obj();
            let text = object.color();
            let tint = |alpha: f32| gdk::RGBA::new(text.red(), text.green(), text.blue(), alpha);

            draw_body(snapshot, &tint);
            if self.has_reader.get() {
                let (top, opacity) = if object.is_animated() {
                    card_position(self.time.get())
                } else {
                    (REST, 1.0)
                };
                draw_led(snapshot, &gdk::RGBA::new(0.34, 0.89, 0.54, 1.0));
                draw_card(snapshot, top, opacity);
            } else {
                draw_led(snapshot, &tint(0.3));
                draw_cable(snapshot, &tint(0.45));
            }
        }
    }
}

glib::wrapper! {
    pub struct ReaderArt(ObjectSubclass<imp::ReaderArt>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ReaderArt {
    pub fn set_has_reader(&self, has_reader: bool) {
        self.imp().has_reader.set(has_reader);
        self.update_animation();
        self.queue_draw();
    }

    /// With `true`, the card does not move and stays in front of the slot.
    pub fn set_still(&self, still: bool) {
        self.imp().still.set(still);
        self.update_animation();
        self.queue_draw();
    }

    /// True when the card moves.
    #[must_use]
    pub fn is_animated(&self) -> bool {
        self.imp()
            .animation
            .get()
            .is_some_and(|animation| animation.state() == adw::AnimationState::Playing)
    }

    fn update_animation(&self) {
        let Some(animation) = self.imp().animation.get() else {
            return;
        };
        let imp = self.imp();
        let play =
            self.is_mapped() && imp.has_reader.get() && !imp.still.get() && motion_allowed(self);
        if play != self.is_animated() {
            if play {
                animation.play();
            } else {
                animation.reset();
                self.queue_draw();
            }
        }
    }
}

/// The top and the opacity of the card at a time of the cycle: it appears,
/// goes into the slot, stays there and disappears.
#[allow(clippy::cast_possible_truncation)]
fn card_position(time: f64) -> (f32, f32) {
    let time = time as f32;
    let part = |from: f32, to: f32| ((time - from) / (to - from)).clamp(0.0, 1.0);
    let move_in = part(0.2, 0.6);
    let eased = move_in * move_in * (3.0 - 2.0 * move_in);
    let opacity = part(0.0, 0.1) * (1.0 - part(0.85, 1.0));
    (START + (END - START) * eased, opacity)
}

fn fill(snapshot: &gtk::Snapshot, area: graphene::Rect, radius: f32, color: &gdk::RGBA) {
    snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(area, radius));
    snapshot.append_color(color, &area);
    snapshot.pop();
}

fn draw_body(snapshot: &gtk::Snapshot, tint: &impl Fn(f32) -> gdk::RGBA) {
    let body = gsk::RoundedRect::from_rect(graphene::Rect::new(10.0, 4.0, 148.0, 76.0), 16.0);
    fill(
        snapshot,
        graphene::Rect::new(10.0, 4.0, 148.0, 76.0),
        16.0,
        &tint(0.10),
    );
    snapshot.append_border(&body, &[2.0; 4], &[tint(0.36); 4]);
    // The slot.
    fill(
        snapshot,
        graphene::Rect::new(36.0, SLOT - 3.0, 96.0, 6.0),
        3.0,
        &tint(0.55),
    );
}

fn draw_led(snapshot: &gtk::Snapshot, color: &gdk::RGBA) {
    fill(
        snapshot,
        graphene::Rect::new(136.0, 18.0, 9.0, 9.0),
        4.5,
        color,
    );
}

fn draw_card(snapshot: &gtk::Snapshot, top: f32, opacity: f32) {
    snapshot.push_opacity(f64::from(opacity));
    // The part above the slot is inside the reader.
    snapshot.push_clip(&graphene::Rect::new(0.0, SLOT, 168.0, 120.0));
    let accent = adw::StyleManager::default().accent_color_rgba();
    fill(
        snapshot,
        graphene::Rect::new(47.0, top, 74.0, 94.0),
        9.0,
        &accent,
    );
    let chip = graphene::Rect::new(73.0, top + 12.0, 22.0, 18.0);
    fill(snapshot, chip, 4.0, &gdk::RGBA::new(0.96, 0.78, 0.27, 1.0));
    let line = gdk::RGBA::new(1.0, 1.0, 1.0, 0.45);
    fill(
        snapshot,
        graphene::Rect::new(58.0, top + 68.0, 52.0, 4.0),
        2.0,
        &line,
    );
    fill(
        snapshot,
        graphene::Rect::new(58.0, top + 78.0, 34.0, 4.0),
        2.0,
        &line,
    );
    snapshot.pop();
    snapshot.pop();
}

fn draw_cable(snapshot: &gtk::Snapshot, color: &gdk::RGBA) {
    let cable = gsk::PathBuilder::new();
    cable.move_to(84.0, 81.0);
    cable.cubic_to(84.0, 116.0, 128.0, 96.0, 128.0, 126.0);
    let stroke = gsk::Stroke::new(3.0);
    stroke.set_line_cap(gsk::LineCap::Round);
    snapshot.append_stroke(&cable.to_path(), &stroke, color);
    // The plug.
    fill(
        snapshot,
        graphene::Rect::new(119.0, 126.0, 18.0, 24.0),
        4.0,
        color,
    );
    fill(
        snapshot,
        graphene::Rect::new(122.0, 150.0, 12.0, 12.0),
        2.0,
        color,
    );
}
