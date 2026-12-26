//! Column factories. The label binding follows the row property, and the
//! column sorter watches the same property so a refresh reorders live rows.

use gtk4::glib::{self, Object};
use gtk4::prelude::*;
use gtk4::{
    ColumnViewColumn, ListItem, NumericSorter, PropertyExpression, SignalListItemFactory, Sorter,
    StringSorter,
};

#[derive(Clone, Copy)]
pub enum Display {
    Text,
    Integer,
}

pub fn column(
    row_type: glib::Type,
    title: &str,
    property: &'static str,
    display: Display,
    numeric: bool,
    expand: bool,
    ellipsize: bool,
) -> ColumnViewColumn {
    let factory = SignalListItemFactory::new();
    let align = if numeric { 1.0 } else { 0.0 };
    factory.connect_setup(move |_, item| {
        let Some(list_item) = item.downcast_ref::<ListItem>() else {
            return;
        };
        let label = gtk4::Label::new(None);
        label.set_xalign(align);
        label.set_margin_start(8);
        label.set_margin_end(8);
        if ellipsize {
            label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            label.set_max_width_chars(42);
        }
        list_item.set_child(Some(&label));
    });
    factory.connect_bind(move |_, item| {
        let Some(list_item) = item.downcast_ref::<ListItem>() else {
            return;
        };
        let Some(row) = list_item.item() else {
            return;
        };
        let Some(label) = list_item.child().and_downcast::<gtk4::Label>() else {
            return;
        };
        let binding = bind_label(&row, &label, property, display);
        super::menu::tag_item(&label, &row);
        // Clicks on the cell padding miss the label. Tag the cell too.
        if let Some(parent) = label.parent() {
            super::menu::tag_item(&parent, &row);
        }
        unsafe {
            list_item.set_data("shadow-binding", binding);
        }
    });
    factory.connect_unbind(move |_, item| {
        let Some(list_item) = item.downcast_ref::<ListItem>() else {
            return;
        };
        if let Some(child) = list_item.child() {
            if let Some(parent) = child.parent() {
                super::menu::untag_item(&parent);
            }
            super::menu::untag_item(&child);
        }
        unsafe {
            list_item.steal_data::<glib::Binding>("shadow-binding");
        }
    });

    let column = ColumnViewColumn::new(Some(title), Some(factory));
    column.set_expand(expand);
    column.set_resizable(true);
    let expression = PropertyExpression::new(row_type, None::<&gtk4::Expression>, property);
    let sorter: Sorter = if numeric {
        NumericSorter::new(Some(&expression)).upcast()
    } else {
        StringSorter::new(Some(&expression)).upcast()
    };
    column.set_sorter(Some(&sorter));
    column
}

fn bind_label(row: &Object, label: &gtk4::Label, property: &'static str, display: Display) -> glib::Binding {
    let builder = row.bind_property(property, label, "label");
    match display {
        Display::Text => builder.sync_create().build(),
        Display::Integer => builder
            .transform_to(|_, value: i32| Some(value.to_string()))
            .sync_create()
            .build(),
    }
}
