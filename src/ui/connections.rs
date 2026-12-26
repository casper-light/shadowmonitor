use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gtk4::gio;
use gtk4::prelude::*;
use gtk4::{CustomFilter, FilterListModel, Orientation, SingleSelection, SortListModel};

use crate::model::Snapshot;
use crate::ui::columns::{self, Display};
use crate::ui::objects::ConnObject;

struct FilterState {
    query: String,
    /// 0 all, 1 established, 2 listening.
    state_mode: u8,
}

pub struct ConnectionPage {
    pub root: gtk4::Box,
    pub search: gtk4::SearchEntry,
    pub toolbar: gtk4::Box,
    pub state_filter: gtk4::DropDown,
    store: gio::ListStore,
    by_key: RefCell<HashMap<String, ConnObject>>,
    selection: SingleSelection,
}

impl ConnectionPage {
    pub fn new() -> Self {
        let store = gio::ListStore::new::<ConnObject>();
        let state = Rc::new(RefCell::new(FilterState {
            query: String::new(),
            state_mode: 0,
        }));
        let filter_state = Rc::clone(&state);
        let filter = CustomFilter::new(move |object| {
            let Some(row) = object.downcast_ref::<ConnObject>() else {
                return false;
            };
            let current = filter_state.borrow();
            let state_ok = match current.state_mode {
                1 => row.state() == "ESTABLISHED",
                2 => row.state() == "LISTEN",
                _ => true,
            };
            if !state_ok {
                return false;
            }
            let query = current.query.as_str();
            if query.is_empty() {
                return true;
            }
            let pid = if row.pid() > 0 { row.pid().to_string() } else { String::new() };
            row.proto().to_lowercase().contains(query)
                || row.local().to_lowercase().contains(query)
                || row.remote().to_lowercase().contains(query)
                || row.state().to_lowercase().contains(query)
                || row.process().to_lowercase().contains(query)
                || pid.contains(query)
        });
        let filter_model = FilterListModel::new(Some(store.clone()), Some(filter.clone()));
        let view = gtk4::ColumnView::new(None::<SingleSelection>);
        let row_type = ConnObject::static_type();
        for (title, property, display, numeric, expand) in [
            ("Process", "process", Display::Text, false, true),
            ("PID", "pid", Display::Integer, true, false),
            ("Protocol", "proto", Display::Text, false, false),
            ("Local address", "local", Display::Text, false, true),
            ("Remote address", "remote", Display::Text, false, true),
            ("Status", "state", Display::Text, false, false),
        ] {
            view.append_column(&columns::column(
                row_type, title, property, display, numeric, expand, expand,
            ));
        }
        let sort_model = SortListModel::new(Some(filter_model), view.sorter());
        let selection = SingleSelection::new(Some(sort_model));
        view.set_model(Some(&selection));
        crate::ui::menu::attach_context(&view, &selection, &[("End", "win.end-connection")]);
        view.set_vexpand(true);
        view.set_hexpand(true);
        view.set_show_row_separators(false);

        let state_filter = gtk4::DropDown::from_strings(&["All states", "Established", "Listening"]);
        let state_for_drop = Rc::clone(&state);
        let filter_for_drop = filter.clone();
        state_filter.connect_selected_notify(move |dropdown| {
            state_for_drop.borrow_mut().state_mode = dropdown.selected() as u8;
            filter_for_drop.changed(gtk4::FilterChange::Different);
        });

        let search = gtk4::SearchEntry::new();
        search.set_placeholder_text(Some("Port, address or process, e.g. 8080"));
        search.set_visible(false);
        search.set_hexpand(true);
        search.connect_search_changed(move |entry| {
            state.borrow_mut().query = entry.text().to_lowercase();
            filter.changed(gtk4::FilterChange::Different);
        });

        let toolbar = gtk4::Box::new(Orientation::Horizontal, 8);
        toolbar.add_css_class("toolbar");
        toolbar.append(&state_filter);
        toolbar.append(&search);
        let toolbar_keep = toolbar.clone();
        let scroll = gtk4::ScrolledWindow::new();
        scroll.set_child(Some(&view));
        scroll.set_vexpand(true);
        scroll.set_hexpand(true);
        scroll.set_propagate_natural_width(false);
        scroll.set_propagate_natural_height(false);
        let root = gtk4::Box::new(Orientation::Vertical, 0);
        root.append(&toolbar);
        root.append(&scroll);

        Self {
            root,
            search,
            toolbar: toolbar_keep,
            state_filter,
            store,
            by_key: RefCell::new(HashMap::new()),
            selection,
        }
    }

    pub fn update(&self, snap: &Snapshot) {
        let mut known = self.by_key.borrow_mut();
        let mut seen = std::collections::HashSet::new();
        for row in &snap.connections {
            let key = format!("{}:{}:{}:{}", row.proto, row.inode, row.local, row.remote);
            seen.insert(key.clone());
            if let Some(object) = known.get(&key).cloned() {
                object.apply(row);
            } else {
                let object = ConnObject::from_row(row);
                self.store.append(&object);
                known.insert(key, object);
            }
        }
        let stale: Vec<String> = known.keys().filter(|key| !seen.contains(*key)).cloned().collect();
        for key in stale {
            if let Some(object) = known.remove(&key) {
                if let Some(position) = self.store.find(&object) {
                    self.store.remove(position);
                }
            }
        }
    }

    pub fn selected_pid(&self) -> Option<(i32, String)> {
        let object = self.selection.selected_item().and_downcast::<ConnObject>()?;
        let pid = object.pid();
        if pid <= 1 {
            return None;
        }
        Some((pid, object.process()))
    }
}
