//! Right-click menus.
//!
//! Open on button release. A popover shown during the press treats that
//! click's release as an outside click and autohides immediately.
//! The item under the pointer is captured and reselected when the command
//! runs, so a sort or refresh cannot retarget the action at another row.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{Orientation, SingleSelection};

const ITEM_KEY: &str = "shadow-item";

pub fn tag_item(widget: &impl IsA<gtk4::Widget>, item: &glib::Object) {
    unsafe {
        widget.set_data(ITEM_KEY, item.clone());
    }
}

pub fn untag_item(widget: &impl IsA<gtk4::Widget>) {
    unsafe {
        widget.steal_data::<glib::Object>(ITEM_KEY);
    }
}

pub fn context_popover(parent: &impl IsA<gtk4::Widget>) -> gtk4::Popover {
    let menu = gtk4::Popover::new();
    menu.add_css_class("context-menu");
    menu.set_has_arrow(false);
    menu.set_autohide(true);
    menu.set_position(gtk4::PositionType::Bottom);
    menu.set_parent(parent);
    menu
}

pub fn fill_actions(menu: &gtk4::Popover, entries: &[(&str, &str)], prepare: Rc<dyn Fn() -> bool>) {
    let box_ = gtk4::Box::new(Orientation::Vertical, 2);
    box_.set_margin_top(4);
    box_.set_margin_bottom(4);
    box_.set_margin_start(4);
    box_.set_margin_end(4);
    box_.set_width_request(168);
    for (label, action) in entries {
        let button = gtk4::Button::with_label(label);
        button.add_css_class("flat");
        button.add_css_class("menu-item");
        button.set_hexpand(true);
        let menu = menu.clone();
        let action = (*action).to_string();
        let prepare = Rc::clone(&prepare);
        button.connect_clicked(move |_| {
            if !prepare() {
                menu.popdown();
                return;
            }
            let root = menu.root();
            menu.popdown();
            if let Some(root) = root {
                let _ = root.activate_action(&action, None);
            }
        });
        box_.append(&button);
    }
    menu.set_child(Some(&box_));
}

pub fn popup_at(menu: &gtk4::Popover, x: f64, y: f64) {
    menu.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    menu.popup();
}

pub fn item_under(widget: &impl IsA<gtk4::Widget>, x: f64, y: f64) -> Option<glib::Object> {
    let mut current = widget.pick(x, y, gtk4::PickFlags::DEFAULT);
    while let Some(node) = current {
        let found = unsafe { node.data::<glib::Object>(ITEM_KEY).map(|ptr| ptr.as_ref().clone()) };
        if let Some(item) = found {
            return Some(item);
        }
        current = node.parent();
    }
    None
}

pub fn select_object(selection: &SingleSelection, item: &glib::Object) -> bool {
    let count = selection.n_items();
    for index in 0..count {
        if selection.item(index).is_some_and(|candidate| &candidate == item) {
            selection.set_selected(index);
            return true;
        }
    }
    false
}

/// Right-click menu for a column view. The popover stays parented to the
/// view, not to a recycled row, so a model update cannot dismiss it.
pub fn attach_context(view: &gtk4::ColumnView, selection: &SingleSelection, entries: &[(&str, &str)]) {
    let menu = context_popover(view);
    let chosen: Rc<RefCell<Option<glib::Object>>> = Rc::new(RefCell::new(None));
    let selection_for_action = selection.clone();
    let chosen_for_action = Rc::clone(&chosen);
    let prepare = Rc::new(move || {
        let Some(item) = chosen_for_action.borrow().clone() else {
            return false;
        };
        select_object(&selection_for_action, &item)
    }) as Rc<dyn Fn() -> bool>;
    fill_actions(&menu, entries, prepare);

    let gesture = gtk4::GestureClick::new();
    gesture.set_button(gdk::BUTTON_SECONDARY);
    gesture.set_exclusive(true);
    // Claim the click before the column view's own gesture sees it.
    gesture.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let view_for_pick = view.clone();
    let selection = selection.clone();
    gesture.connect_pressed(|gesture, _, _, _| {
        gesture.set_state(gtk4::EventSequenceState::Claimed);
    });
    gesture.connect_released(move |gesture, presses, x, y| {
        if presses != 1 {
            return;
        }
        gesture.set_state(gtk4::EventSequenceState::Claimed);
        let Some(item) = item_under(&view_for_pick, x, y) else {
            return;
        };
        if !select_object(&selection, &item) {
            return;
        }
        *chosen.borrow_mut() = Some(item);
        popup_at(&menu, x, y);
    });
    view.add_controller(gesture);
}
