use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gtk4::gio;
use gtk4::prelude::*;
use gtk4::{CustomFilter, FilterListModel, Orientation, SingleSelection, SortListModel};

use crate::model::Snapshot;
use crate::ui::columns::{self, Display};
use crate::ui::objects::{ServiceObject, StartupObject};

struct Query {
    text: String,
    /// 0 both, 1 system, 2 user.
    scope: u8,
}

pub struct ServicePage {
    pub root: gtk4::Box,
    pub search: gtk4::SearchEntry,
    pub toolbar: gtk4::Box,
    pub showing_startup: Rc<RefCell<bool>>,
    page_select: gtk4::DropDown,
    pub scope: gtk4::DropDown,
    services: gio::ListStore,
    service_keys: RefCell<HashMap<String, ServiceObject>>,
    service_selection: SingleSelection,
    startup: gio::ListStore,
    startup_keys: RefCell<HashMap<String, StartupObject>>,
    startup_selection: SingleSelection,
}

impl ServicePage {
    pub fn new() -> Self {
        let services = gio::ListStore::new::<ServiceObject>();
        let query = Rc::new(RefCell::new(Query {
            text: String::new(),
            scope: 0,
        }));
        let filter_query = Rc::clone(&query);
        let service_filter = CustomFilter::new(move |object| {
            let Some(row) = object.downcast_ref::<ServiceObject>() else {
                return false;
            };
            let query = filter_query.borrow();
            let scope_ok = match query.scope {
                1 => !row.user_unit(),
                2 => row.user_unit(),
                _ => true,
            };
            if !scope_ok {
                return false;
            }
            if query.text.is_empty() {
                return true;
            }
            let unit = row.unit().to_lowercase();
            let description = row.description().to_lowercase();
            unit.contains(query.text.as_str()) || description.contains(query.text.as_str())
        });
        let service_model = FilterListModel::new(Some(services.clone()), Some(service_filter.clone()));
        let service_view = gtk4::ColumnView::new(None::<SingleSelection>);
        let service_type = ServiceObject::static_type();
        for (title, property, expand) in [
            ("Service", "description", true),
            ("Name", "unit", true),
            ("Status", "active", false),
            ("Startup type", "enabled", false),
            ("Scope", "scope", false),
        ] {
            service_view.append_column(&columns::column(
                service_type,
                title,
                property,
                Display::Text,
                false,
                expand,
                expand,
            ));
        }
        let service_sort = SortListModel::new(Some(service_model), service_view.sorter());
        let service_selection = SingleSelection::new(Some(service_sort));
        service_view.set_model(Some(&service_selection));
        crate::ui::menu::attach_context(&service_view, &service_selection, &[
            ("Start", "win.service-start"),
            ("Stop", "win.service-stop"),
            ("Restart", "win.service-restart"),
            ("Reload", "win.service-reload"),
            ("Enable", "win.service-enable"),
            ("Disable", "win.service-disable"),
            ("View logs…", "win.service-logs"),
        ]);
        service_view.set_vexpand(true);
        service_view.set_show_row_separators(false);

        let startup = gio::ListStore::new::<StartupObject>();
        let startup_query = Rc::new(RefCell::new(String::new()));
        let startup_filter_query = Rc::clone(&startup_query);
        let startup_filter = CustomFilter::new(move |object| {
            let Some(row) = object.downcast_ref::<StartupObject>() else {
                return false;
            };
            let query = startup_filter_query.borrow();
            if query.is_empty() {
                return true;
            }
            row.name().to_lowercase().contains(query.as_str())
                || row.exec().to_lowercase().contains(query.as_str())
                || row.file_name().to_lowercase().contains(query.as_str())
        });
        let startup_model = FilterListModel::new(Some(startup.clone()), Some(startup_filter.clone()));
        let startup_view = gtk4::ColumnView::new(None::<SingleSelection>);
        let startup_type = StartupObject::static_type();
        for (title, property, expand) in [
            ("Name", "name", true),
            ("Status", "state", false),
            ("Location", "source", false),
            ("Command", "exec", true),
        ] {
            startup_view.append_column(&columns::column(
                startup_type,
                title,
                property,
                Display::Text,
                false,
                expand,
                expand,
            ));
        }
        let startup_sort = SortListModel::new(Some(startup_model), startup_view.sorter());
        let startup_selection = SingleSelection::new(Some(startup_sort));
        startup_view.set_model(Some(&startup_selection));
        crate::ui::menu::attach_context(&startup_view, &startup_selection, &[
            ("Enable", "win.startup-enable"),
            ("Disable", "win.startup-disable"),
        ]);
        startup_view.set_vexpand(true);
        startup_view.set_show_row_separators(false);

        let service_scroll = gtk4::ScrolledWindow::new();
        service_scroll.set_child(Some(&service_view));
        service_scroll.set_vexpand(true);
        service_scroll.set_propagate_natural_width(false);
        service_scroll.set_propagate_natural_height(false);
        let startup_scroll = gtk4::ScrolledWindow::new();
        startup_scroll.set_child(Some(&startup_view));
        startup_scroll.set_vexpand(true);
        startup_scroll.set_propagate_natural_width(false);
        startup_scroll.set_propagate_natural_height(false);

        let stack = gtk4::Stack::new();
        stack.set_hhomogeneous(false);
        stack.set_vhomogeneous(false);
        stack.add_named(&service_scroll, Some("services"));
        stack.add_named(&startup_scroll, Some("startup"));
        stack.set_vexpand(true);

        let search = gtk4::SearchEntry::new();
        search.set_placeholder_text(Some("Search name, description or PID"));
        search.set_hexpand(true);
        search.set_visible(false);
        let service_filter_search = service_filter.clone();
        let query_search = Rc::clone(&query);
        search.connect_search_changed(move |entry| {
            let text = entry.text().to_lowercase();
            query_search.borrow_mut().text = text.clone();
            startup_query.borrow_mut().clone_from(&text);
            service_filter_search.changed(gtk4::FilterChange::Different);
            startup_filter.changed(gtk4::FilterChange::Different);
        });

        let scope = gtk4::DropDown::from_strings(&["System and user", "System", "User"]);
        let query_scope = Rc::clone(&query);
        let service_filter_scope = service_filter.clone();
        scope.connect_selected_notify(move |dropdown| {
            query_scope.borrow_mut().scope = dropdown.selected() as u8;
            service_filter_scope.changed(gtk4::FilterChange::Different);
        });

        let page = gtk4::DropDown::from_strings(&["Services", "Startup apps"]);
        page.set_visible(false);
        let showing_startup = Rc::new(RefCell::new(false));
        let showing = Rc::clone(&showing_startup);
        let stack_for_page = stack.clone();
        page.connect_selected_notify(move |dropdown| {
            let startup = dropdown.selected() == 1;
            *showing.borrow_mut() = startup;
            stack_for_page.set_visible_child_name(if startup { "startup" } else { "services" });
        });

        let toolbar = gtk4::Box::new(Orientation::Horizontal, 8);
        toolbar.add_css_class("toolbar");
        toolbar.append(&page);
        toolbar.append(&scope);
        toolbar.append(&search);
        let toolbar_keep = toolbar.clone();

        let root = gtk4::Box::new(Orientation::Vertical, 0);
        root.append(&toolbar);
        root.append(&stack);

        Self {
            root,
            search,
            toolbar: toolbar_keep,
            showing_startup,
            page_select: page,
            scope,
            services,
            service_keys: RefCell::new(HashMap::new()),
            service_selection,
            startup,
            startup_keys: RefCell::new(HashMap::new()),
            startup_selection,
        }
    }

    pub fn show_startup(&self, startup: bool) {
        self.page_select.set_selected(if startup { 1 } else { 0 });
        self.scope.set_visible(!startup);
    }

    pub fn update(&self, snap: &Snapshot) {
        sync_services(&self.services, &self.service_keys, &snap.services);
        sync_startup(&self.startup, &self.startup_keys, &snap.startup);
    }

    pub fn selected_service(&self) -> Option<(String, bool)> {
        let object = self.service_selection.selected_item().and_downcast::<ServiceObject>()?;
        Some((object.unit(), object.user_unit()))
    }

    pub fn selected_startup(&self) -> Option<(String, bool)> {
        let object = self.startup_selection.selected_item().and_downcast::<StartupObject>()?;
        Some((object.file_name(), object.hidden()))
    }
}

fn sync_services(
    store: &gio::ListStore,
    known: &RefCell<HashMap<String, ServiceObject>>,
    rows: &[crate::model::ServiceRow],
) {
    let mut known = known.borrow_mut();
    let mut seen = std::collections::HashSet::new();
    for row in rows {
        let key = format!("{}{}", if row.user_unit { "u:" } else { "s:" }, row.unit);
        seen.insert(key.clone());
        if let Some(object) = known.get(&key).cloned() {
            object.apply(row);
        } else {
            let object = ServiceObject::from_row(row);
            store.append(&object);
            known.insert(key, object);
        }
    }
    let stale: Vec<String> = known.keys().filter(|key| !seen.contains(*key)).cloned().collect();
    for key in stale {
        if let Some(object) = known.remove(&key) {
            if let Some(position) = store.find(&object) {
                store.remove(position);
            }
        }
    }
}

fn sync_startup(
    store: &gio::ListStore,
    known: &RefCell<HashMap<String, StartupObject>>,
    rows: &[crate::model::StartupRow],
) {
    let mut known = known.borrow_mut();
    let mut seen = std::collections::HashSet::new();
    for row in rows {
        seen.insert(row.file_name.clone());
        if let Some(object) = known.get(&row.file_name).cloned() {
            object.apply(row);
        } else {
            let object = StartupObject::from_row(row);
            store.append(&object);
            known.insert(row.file_name.clone(), object);
        }
    }
    let stale: Vec<String> = known.keys().filter(|key| !seen.contains(*key)).cloned().collect();
    for key in stale {
        if let Some(object) = known.remove(&key) {
            if let Some(position) = store.find(&object) {
                store.remove(position);
            }
        }
    }
}
