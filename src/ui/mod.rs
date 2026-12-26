mod columns;
mod connections;
mod menu;
mod extra;
mod history;
mod objects;
mod performance;
mod processes;
mod services;
mod spark;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gtk4::gio;
use gtk4::glib::{self, ControlFlow};
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::actions::{self, FileUser};
use crate::config::{Config, ThemeMode};
use crate::model::Snapshot;
use crate::parse::{format_cpulist, parse_cpulist};
use crate::sample::{self, Control, Slot};
use connections::ConnectionPage;
use extra::{AboutPage, ComponentPage, SettingsCallbacks, SettingsPage};
use history::HistoryPage;
use performance::PerformancePage;
use processes::{ProcTarget, ProcessPage};
use services::ServicePage;

type FileHits = Arc<Mutex<Option<Result<Vec<FileUser>, String>>>>;

struct ActionCtx<'a> {
    app: &'a adw::Application,
    window: &'a adw::ApplicationWindow,
    overlay: &'a adw::ToastOverlay,
    select: &'a Rc<dyn Fn(&str)>,
    search: &'a gtk4::SearchEntry,
    processes: &'a Rc<ProcessPage>,
    connections: &'a Rc<ConnectionPage>,
    services: &'a Rc<ServicePage>,
    history: &'a Rc<HistoryPage>,
    control: &'a Arc<Control>,
    file_hits: &'a FileHits,
}

struct StatusLabels {
    threads: gtk4::Label,
    fds: gtk4::Label,
    cached: gtk4::Label,
    swap: gtk4::Label,
    up: gtk4::Label,
    interval: gtk4::Label,
    role: gtk4::Label,
}

const PAGE_ORDER: &[(&str, &str)] = &[
    ("processes", "Processes"),
    ("performance", "Performance"),
    ("services", "Services"),
    ("startup", "Startup"),
    ("connections", "Connections"),
    ("history", "History"),
    ("components", "Components"),
    ("settings", "Settings"),
    ("about", "About"),
];

pub fn run() -> glib::ExitCode {
    let app = adw::Application::builder()
        .application_id("dev.shadowmonitor.ShadowMonitor")
        .build();
    app.connect_activate(build_window);
    app.run()
}

fn build_window(app: &adw::Application) {
    load_style();
    let cfg = Rc::new(RefCell::new(Config::load()));
    let initial = cfg.borrow().clone();
    let slot = Slot::new();
    let control = Control::new(initial.interval_ms, initial.use_pss);
    let _sampler = sample::spawn(Arc::clone(&slot), Arc::clone(&control));

    let processes = Rc::new(ProcessPage::new());
    processes.set_kernel(initial.show_kernel);
    processes.set_use_pss(initial.use_pss);
    processes.set_privacy(initial.privacy_mode);
    let performance = Rc::new(PerformancePage::new());
    performance.set_privacy(initial.privacy_mode);
    let connections = Rc::new(ConnectionPage::new());
    let services = Rc::new(ServicePage::new());
    let history = Rc::new(HistoryPage::new());
    let components = Rc::new(ComponentPage::new(initial.privacy_mode));
    let about = AboutPage::new();
    processes.toolbar.add_css_class("toolbar");
    services.toolbar.set_visible(false);
    connections.toolbar.set_visible(false);

    let stack = gtk4::Stack::new();
    stack.set_transition_type(gtk4::StackTransitionType::None);
    stack.set_vexpand(true);
    stack.set_hexpand(true);
    stack.set_hhomogeneous(false);
    stack.set_vhomogeneous(false);
    stack.add_named(&processes.root, Some("processes"));
    stack.add_named(&performance.root, Some("performance"));
    stack.add_named(&services.root, Some("services"));
    stack.add_named(&connections.root, Some("connections"));
    stack.add_named(&history.root, Some("history"));
    stack.add_named(&components.root, Some("components"));
    stack.add_named(&about.root, Some("about"));

    let search = gtk4::SearchEntry::new();
    search.add_css_class("search");
    search.set_hexpand(true);
    search.set_width_chars(4);
    search.set_placeholder_text(Some("Search name, PID, path or service"));
    let keycap = gtk4::Label::new(Some("Ctrl+F"));
    keycap.add_css_class("keycap");
    keycap.set_halign(gtk4::Align::End);
    keycap.set_valign(gtk4::Align::Center);
    keycap.set_margin_end(8);
    keycap.set_can_target(false);
    let search_overlay = gtk4::Overlay::new();
    search_overlay.set_child(Some(&search));
    search_overlay.add_overlay(&keycap);
    search_overlay.set_hexpand(true);
    search_overlay.set_valign(gtk4::Align::Center);
    let search_clamp = adw::Clamp::new();
    search_clamp.set_child(Some(&search_overlay));
    search_clamp.set_maximum_size(480);
    search_clamp.set_tightening_threshold(120);
    search_clamp.set_hexpand(true);
    search_clamp.set_halign(gtk4::Align::Center);
    search_clamp.set_valign(gtk4::Align::Center);
    search_clamp.set_margin_start(12);
    search_clamp.set_margin_end(8);

    let logo = gtk4::Image::from_icon_name("shadowmonitor");
    logo.set_pixel_size(16);
    logo.set_margin_end(8);
    let brand = gtk4::Label::new(Some("ShadowMonitor"));
    brand.add_css_class("brand");
    let brand_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    brand_box.set_valign(gtk4::Align::Center);
    brand_box.set_margin_start(4);
    brand_box.append(&logo);
    brand_box.append(&brand);

    let pin = caption_button("view-pin-symbolic", "Always on top");
    let minimize = caption_label("–", "Minimize");
    let maximize = caption_label("□", "Maximize");
    let close = caption_label("✕", "Close");
    close.add_css_class("close");
    let caption = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    caption.set_valign(gtk4::Align::Start);
    caption.append(&pin);
    caption.append(&minimize);
    caption.append(&maximize);
    caption.append(&close);

    caption.set_hexpand(false);
    caption.set_size_request(184, 32);
    let titlebar = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    titlebar.add_css_class("titlebar");
    titlebar.append(&brand_box);
    titlebar.append(&search_clamp);
    titlebar.append(&caption);
    let search_for_width = search.clone();
    let search_width = Rc::new(Cell::new(0i32));
    titlebar.add_tick_callback(move |bar, _| {
        let width = bar.width();
        if width > 80 {
            // Leave the brand and the caption buttons their space. The search
            // caps at 480 and shrinks when the window is tiled.
            let want = (width - 380).clamp(160, 480);
            if search_width.get() != want {
                search_width.set(want);
                search_for_width.set_size_request(want, -1);
            }
        }
        ControlFlow::Continue
    });
    let handle = gtk4::WindowHandle::new();
    handle.set_child(Some(&titlebar));

    let tab_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    tab_row.set_halign(gtk4::Align::Start);
    let mut tab_buttons = Vec::new();
    let mut group: Option<gtk4::ToggleButton> = None;
    for (index, (name, label)) in PAGE_ORDER.iter().enumerate() {
        let button = gtk4::ToggleButton::with_label(label);
        button.add_css_class("nav-tab");
        button.set_tooltip_text(Some(&format!("{label} (Ctrl+{})", index + 1)));
        if let Some(first) = &group {
            button.set_group(Some(first));
        } else {
            group = Some(button.clone());
        }
        tab_row.append(&button);
        tab_buttons.push(((*name).to_string(), button));
    }
    let tab_buttons = Rc::new(tab_buttons);

    let process_tools = tool_row();
    let apps = icon_toggle("view-grid-symbolic", "Apps", None);
    let list = icon_toggle("view-list-symbolic", "List", Some(&apps));
    let tree = icon_toggle("view-continuous-symbolic", "Tree", Some(&apps));
    apps.set_active(true);
    let details_toggle = icon_toggle("sidebar-show-right-symbolic", "Details pane", None);
    details_toggle.set_active(true);
    process_tools.append(&apps);
    process_tools.append(&list);
    process_tools.append(&tree);
    process_tools.append(&details_toggle);
    let mode_page = Rc::clone(&processes);
    apps.connect_toggled(move |button| {
        if button.is_active() {
            mode_page.set_mode(0);
        }
    });
    let mode_page = Rc::clone(&processes);
    list.connect_toggled(move |button| {
        if button.is_active() {
            mode_page.set_mode(1);
        }
    });
    let mode_page = Rc::clone(&processes);
    tree.connect_toggled(move |button| {
        if button.is_active() {
            mode_page.set_mode(2);
        }
    });
    let details_page = Rc::clone(&processes);
    details_toggle.connect_toggled(move |button| details_page.set_details_visible(button.is_active()));
    let nav_apps = apps.clone();
    let nav_list = list.clone();
    let nav_tree = tree.clone();
    processes.on_mode_changed(move |mode| {
        let target = match mode {
            1 => &nav_list,
            2 => &nav_tree,
            _ => &nav_apps,
        };
        if !target.is_active() {
            target.set_active(true);
        }
    });

    let service_tools = tool_row();
    service_tools.append(&icon_action("media-playback-start-symbolic", "Start", "win.service-start"));
    service_tools.append(&icon_action("media-playback-stop-symbolic", "Stop", "win.service-stop"));
    service_tools.append(&icon_action("object-rotate-right-symbolic", "Restart", "win.service-restart"));
    service_tools.append(&text_action("Reload", "win.service-reload"));
    service_tools.append(&text_action("Enable", "win.service-enable"));
    service_tools.append(&text_action("Disable", "win.service-disable"));
    service_tools.append(&text_action("Logs", "win.service-logs"));
    services.scope.set_tooltip_text(Some("System or user services"));
    services.scope.set_valign(gtk4::Align::Center);
    services.scope.set_margin_start(4);
    services.toolbar.remove(&services.scope);
    service_tools.append(&services.scope);

    let startup_tools = tool_row();
    startup_tools.append(&text_action("Enable", "win.startup-enable"));
    startup_tools.append(&text_action("Disable", "win.startup-disable"));

    let connection_tools = tool_row();
    connections.state_filter.set_tooltip_text(Some("Filter socket state"));
    connections.state_filter.set_valign(gtk4::Align::Center);
    connections.toolbar.remove(&connections.state_filter);
    connection_tools.append(&connections.state_filter);
    connection_tools.append(&text_action("End", "win.end-connection"));

    let page_tools = gtk4::Stack::new();
    page_tools.set_hhomogeneous(false);
    page_tools.set_vhomogeneous(false);
    page_tools.set_transition_type(gtk4::StackTransitionType::None);
    page_tools.add_named(&process_tools, Some("processes"));
    page_tools.add_named(&service_tools, Some("services"));
    page_tools.add_named(&startup_tools, Some("startup"));
    page_tools.add_named(&connection_tools, Some("connections"));
    page_tools.add_named(&tool_row(), Some("plain"));
    page_tools.set_hexpand(false);
    page_tools.set_halign(gtk4::Align::End);

    let refresh = icon_action("view-refresh-symbolic", "Refresh (F5)", "win.refresh");
    let menu = gio::Menu::new();
    menu.append(Some("Find file use…"), Some("win.find-file"));
    menu.append(Some("Keyboard shortcuts"), Some("win.shortcuts"));
    menu.append(Some("About ShadowMonitor"), Some("win.go-about"));
    menu.append(Some("Quit"), Some("app.quit"));
    let menu_button = gtk4::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .menu_model(&menu)
        .tooltip_text("More actions")
        .build();
    menu_button.add_css_class("tool");

    let tab_scroll = gtk4::ScrolledWindow::new();
    tab_scroll.set_child(Some(&tab_row));
    tab_scroll.set_policy(gtk4::PolicyType::Automatic, gtk4::PolicyType::Never);
    tab_scroll.set_hexpand(true);
    tab_scroll.set_vexpand(false);
    tab_scroll.set_propagate_natural_height(true);
    tab_scroll.set_propagate_natural_width(false);
    tab_scroll.set_min_content_width(48);
    tab_scroll.set_overlay_scrolling(true);
    tab_scroll.add_css_class("tab-scroll");
    let nav = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    nav.add_css_class("navline");
    nav.append(&tab_scroll);
    nav.append(&page_tools);
    nav.append(&refresh);
    nav.append(&menu_button);

    let version = gtk4::Button::with_label(&format!("v{}", env!("CARGO_PKG_VERSION")));
    version.add_css_class("version-pill");
    version.set_tooltip_text(Some("About ShadowMonitor"));
    version.set_action_name(Some("win.go-about"));
    let threads = stat_label("Threads —");
    let fds = stat_label("FDs —");
    let cached = stat_label("Cached —");
    let swap = stat_label("Swap —");
    let up = stat_label("Up time —");
    let interval = stat_label("Updates every 1 s");
    let role = stat_label("Standard user");
    role.set_margin_start(12);
    role.set_margin_end(6);
    let pause = gtk4::ToggleButton::builder()
        .icon_name("media-playback-pause-symbolic")
        .tooltip_text("Pause updates (Ctrl+.)")
        .action_name("win.pause")
        .build();
    pause.add_css_class("status-btn");
    let live_dot = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    live_dot.add_css_class("dot");
    live_dot.add_css_class("net");
    live_dot.set_size_request(8, 8);
    live_dot.set_valign(gtk4::Align::Center);
    live_dot.set_margin_start(8);
    let status_gap = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    status_gap.set_hexpand(true);
    let status = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    status.add_css_class("statusbar");
    status.set_size_request(-1, 30);
    status.set_vexpand(false);
    status.append(&version);
    status.append(&threads);
    status.append(&fds);
    status.append(&cached);
    status.append(&swap);
    status.append(&up);
    status.append(&status_gap);
    status.append(&live_dot);
    status.append(&interval);
    status.append(&pause);
    status.append(&role);

    let shell = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    shell.set_vexpand(true);
    shell.set_hexpand(true);
    stack.set_margin_bottom(30);
    shell.append(&handle);
    shell.append(&nav);
    shell.append(&stack);
    // Paint the status on the bottom edge so a tall page cannot push it out of the window.
    status.set_halign(gtk4::Align::Fill);
    status.set_valign(gtk4::Align::End);
    let frame = gtk4::Overlay::new();
    frame.set_child(Some(&shell));
    frame.add_overlay(&status);
    frame.set_vexpand(true);

    let overlay = adw::ToastOverlay::new();
    overlay.set_child(Some(&frame));
    let pin_overlay = overlay.clone();
    pin.connect_clicked(move |_| {
        toast(
            &pin_overlay,
            "Always on top is owned by the compositor on this session, so this window cannot pin itself.",
        );
    });

    let paused = Rc::new(Cell::new(false));
    let pause_action = gio::SimpleAction::new_stateful("pause", None, &false.to_variant());
    let paused_action = Rc::clone(&paused);
    pause_action.connect_activate(move |action, _| {
        let current = action.state().and_then(|value| value.get::<bool>()).unwrap_or(false);
        let next = !current;
        action.set_state(&next.to_variant());
        paused_action.set(next);
    });

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("ShadowMonitor")
        .content(&overlay)
        .default_width(1180)
        .default_height(760)
        .width_request(480)
        .height_request(360)
        .build();
    window.add_css_class("sm");
    window.set_decorated(false);
    window.add_action(&pause_action);

    let apply_theme: Rc<dyn Fn(ThemeMode)> = {
        let window = window.clone();
        let processes = Rc::clone(&processes);
        let performance = Rc::clone(&performance);
        let history = Rc::clone(&history);
        Rc::new(move |mode: ThemeMode| {
            let manager = adw::StyleManager::default();
            let is_dark = match mode {
                ThemeMode::Dark => {
                    manager.set_color_scheme(adw::ColorScheme::ForceDark);
                    true
                }
                ThemeMode::Light => {
                    manager.set_color_scheme(adw::ColorScheme::ForceLight);
                    false
                }
                ThemeMode::System => {
                    manager.set_color_scheme(adw::ColorScheme::Default);
                    manager.is_dark()
                }
            };
            if is_dark {
                window.add_css_class("dark");
            } else {
                window.remove_css_class("dark");
            }
            processes.set_dark(is_dark);
            performance.set_dark(is_dark);
            history.set_dark(is_dark);
        })
    };
    apply_theme(initial.theme);
    {
        let cfg_sys = Rc::clone(&cfg);
        let apply_sys = Rc::clone(&apply_theme);
        adw::StyleManager::default().connect_dark_notify(move |_| {
            if cfg_sys.borrow().theme == ThemeMode::System {
                apply_sys(ThemeMode::System);
            }
        });
    }

    let settings = Rc::new(SettingsPage::new(
        &initial,
        &processes,
        SettingsCallbacks {
            on_theme: {
                let cfg = Rc::clone(&cfg);
                let apply_theme = Rc::clone(&apply_theme);
                Rc::new(move |mode| {
                    cfg.borrow_mut().theme = mode;
                    cfg.borrow().save();
                    apply_theme(mode);
                })
            },
            on_interval: {
                let cfg = Rc::clone(&cfg);
                let control = Arc::clone(&control);
                let interval = interval.clone();
                Rc::new(move |ms| {
                    cfg.borrow_mut().interval_ms = ms;
                    cfg.borrow().save();
                    control.set_interval_ms(ms);
                    interval.set_label(&format_interval(ms));
                })
            },
            on_pss: {
                let cfg = Rc::clone(&cfg);
                let control = Arc::clone(&control);
                let processes = Rc::clone(&processes);
                Rc::new(move |use_pss| {
                    cfg.borrow_mut().use_pss = use_pss;
                    cfg.borrow().save();
                    control.set_use_pss(use_pss);
                    processes.set_use_pss(use_pss);
                })
            },
            on_privacy: {
                let cfg = Rc::clone(&cfg);
                let processes = Rc::clone(&processes);
                let performance = Rc::clone(&performance);
                let components = Rc::clone(&components);
                Rc::new(move |privacy| {
                    cfg.borrow_mut().privacy_mode = privacy;
                    cfg.borrow().save();
                    processes.set_privacy(privacy);
                    performance.set_privacy(privacy);
                    components.set_privacy(privacy);
                })
            },
            on_kernel: {
                let cfg = Rc::clone(&cfg);
                Rc::new(move |show| {
                    cfg.borrow_mut().show_kernel = show;
                    cfg.borrow().save();
                })
            },
        },
    ));
    stack.add_named(&settings.root, Some("settings"));
    {
        let settings_sync = Rc::clone(&settings);
        let cfg_k = Rc::clone(&cfg);
        processes.on_kernel_changed(move |show| {
            settings_sync.set_kernel(show);
            cfg_k.borrow_mut().show_kernel = show;
            cfg_k.borrow().save();
        });
    }

    let window_min = window.clone();
    minimize.connect_clicked(move |_| window_min.minimize());
    let window_max = window.clone();
    maximize.connect_clicked(move |_| {
        if window_max.is_maximized() {
            window_max.unmaximize();
        } else {
            window_max.maximize();
        }
    });
    let maximize_icon = maximize.clone();
    window.connect_notify_local(Some("maximized"), move |window, _| {
        let restored = window.is_maximized();
        maximize_icon.set_label(if restored { "❐" } else { "□" });
        maximize_icon.set_tooltip_text(Some(if restored { "Restore" } else { "Maximize" }));
    });
    let window_close = window.clone();
    close.connect_clicked(move |_| window_close.close());

    let page_name = Rc::new(RefCell::new(String::from("processes")));
    let guard = Rc::new(Cell::new(false));
    let select: Rc<dyn Fn(&str)> = {
        let stack = stack.clone();
        let page_tools = page_tools.clone();
        let search = search.clone();
        let services = Rc::clone(&services);
        let processes = Rc::clone(&processes);
        let connections = Rc::clone(&connections);
        let tab_buttons = Rc::clone(&tab_buttons);
        let page_name = Rc::clone(&page_name);
        let guard = Rc::clone(&guard);
        Rc::new(move |name: &str| {
            if guard.get() {
                return;
            }
            guard.set(true);
            page_name.replace(name.to_string());
            let child = if name == "startup" { "services" } else { name };
            stack.set_visible_child_name(child);
            services.show_startup(name == "startup");
            let tools = match name {
                "processes" | "services" | "startup" | "connections" => name,
                _ => "plain",
            };
            page_tools.set_visible_child_name(tools);
            let placeholder = match name {
                "services" | "startup" => "Search name, description or PID",
                "connections" => "Port, address or process, e.g. 8080",
                "processes" => "Search name, PID, path or service",
                _ => "Search",
            };
            search.set_placeholder_text(Some(placeholder));
            let stored = match name {
                "connections" => connections.search.text(),
                "services" | "startup" => services.search.text(),
                _ => processes.search.text(),
            };
            let next_text = if matches!(name, "processes" | "services" | "startup" | "connections") {
                stored
            } else {
                gtk4::glib::GString::new()
            };
            if search.text().as_str() != next_text.as_str() {
                search.set_text(&next_text);
            }
            for (tab_name, button) in tab_buttons.iter() {
                if tab_name == name && !button.is_active() {
                    button.set_active(true);
                }
            }
            guard.set(false);
        })
    };

    let search_guard = Rc::clone(&guard);
    let search_page = Rc::clone(&page_name);
    let search_processes = Rc::clone(&processes);
    let search_connections = Rc::clone(&connections);
    let search_services = Rc::clone(&services);
    let search_keycap = keycap.clone();
    search.connect_search_changed(move |entry| {
        search_keycap.set_visible(entry.text().is_empty());
        if search_guard.get() {
            return;
        }
        let text = entry.text();
        match search_page.borrow().as_str() {
            "connections" => search_connections.search.set_text(&text),
            "services" | "startup" => search_services.search.set_text(&text),
            "processes" => search_processes.search.set_text(&text),
            _ => {}
        }
    });
    for (name, button) in tab_buttons.iter() {
        let select = Rc::clone(&select);
        let guard = Rc::clone(&guard);
        let name = name.clone();
        button.connect_toggled(move |button| {
            if guard.get() || !button.is_active() {
                return;
            }
            select(&name);
        });
    }
    select("processes");

    let activate_page = Rc::clone(&processes);
    let activate_window = window.clone();
    processes.view_activate(move |position| {
        if let Some(target) = activate_page.at(position) {
            show_details(&activate_window, std::slice::from_ref(&target));
        }
    });

    let file_hits: FileHits = Arc::new(Mutex::new(None));
    install_actions(ActionCtx {
        app,
        window: &window,
        overlay: &overlay,
        select: &select,
        search: &search,
        processes: &processes,
        connections: &connections,
        services: &services,
        history: &history,
        control: &control,
        file_hits: &file_hits,
    });

    let seen = Rc::new(Cell::new(0u64));
    let tick_slot = Arc::clone(&slot);
    let tick_paused = Rc::clone(&paused);
    let tick_cfg = Rc::clone(&cfg);
    let tick_processes = Rc::clone(&processes);
    let tick_performance = Rc::clone(&performance);
    let tick_connections = Rc::clone(&connections);
    let tick_services = Rc::clone(&services);
    let tick_history = Rc::clone(&history);
    let tick_components = Rc::clone(&components);
    let status_labels = StatusLabels {
        threads,
        fds,
        cached,
        swap,
        up,
        interval: interval.clone(),
        role,
    };
    let tick_interval = interval;
    let tick_window = window.clone();
    let tick_hits = Arc::clone(&file_hits);
    let source = Rc::new(RefCell::new(Some(glib::timeout_add_local(
        Duration::from_millis(250),
        move || {
            if let Some(result) = tick_hits.lock().expect("file search").take() {
                present_file_users(&tick_window, result);
            }
            let published = tick_slot.load();
            if published.gen != seen.get() && !tick_paused.get() {
                seen.set(published.gen);
                tick_processes.update(&published.snap, &published.hist);
                tick_performance.update(&published.snap, &published.hist);
                tick_connections.update(&published.snap);
                tick_services.update(&published.snap);
                tick_history.update(&published.hist);
                tick_components.update(&published.snap);
                paint_status(&published.snap, &status_labels, tick_cfg.borrow().interval_ms);
            } else if tick_paused.get() {
                tick_interval.set_label("Updates paused");
            }
            ControlFlow::Continue
        },
    ))));

    let stop = Arc::clone(&control);
    let source = Rc::clone(&source);
    window.connect_close_request(move |_| {
        if let Some(source) = source.borrow_mut().take() {
            source.remove();
        }
        stop.stop();
        glib::Propagation::Proceed
    });

    window.present();
}

fn install_actions(ctx: ActionCtx<'_>) {
    let ActionCtx {
        app,
        window,
        overlay,
        select,
        search,
        processes,
        connections,
        services,
        history,
        control,
        file_hits,
    } = ctx;
    for (index, (page, _)) in PAGE_ORDER.iter().enumerate() {
        let accel = format!("<Control>{}", index + 1);
        add_page_action(app, window, select, &format!("go-{page}"), page, &[&accel]);
    }

    let search_entry = search.clone();
    let search_action = gio::SimpleAction::new("search", None);
    search_action.connect_activate(move |_, _| {
        search_entry.grab_focus();
    });
    window.add_action(&search_action);
    app.set_accels_for_action("win.search", &["<Control>f"]);
    app.set_accels_for_action("win.pause", &["<Control>period"]);
    app.set_accels_for_action("win.end", &["Delete"]);
    app.set_accels_for_action("win.kill", &["<Shift>Delete"]);
    app.set_accels_for_action("win.details", &["Return"]);
    app.set_accels_for_action("win.refresh", &["F5"]);
    app.set_accels_for_action("app.quit", &["<Control>q"]);

    let refresh = gio::SimpleAction::new("refresh", None);
    let refresh_control = Arc::clone(control);
    refresh.connect_activate(move |_, _| {
        refresh_control.request_aux();
        refresh_control.poke();
    });
    window.add_action(&refresh);

    let end = gio::SimpleAction::new("end", None);
    let end_page = Rc::clone(processes);
    let end_window = window.clone();
    let end_control = Arc::clone(control);
    end.connect_activate(move |_, _| confirm_signal(&end_window, &end_page.selected(), false, &end_control));
    window.add_action(&end);

    let kill = gio::SimpleAction::new("kill", None);
    let kill_page = Rc::clone(processes);
    let kill_window = window.clone();
    let kill_control = Arc::clone(control);
    kill.connect_activate(move |_, _| confirm_signal(&kill_window, &kill_page.selected(), true, &kill_control));
    window.add_action(&kill);

    let details = gio::SimpleAction::new("details", None);
    let details_page = Rc::clone(processes);
    let details_window = window.clone();
    details.connect_activate(move |_, _| show_details(&details_window, &details_page.selected()));
    window.add_action(&details);

    let renice = gio::SimpleAction::new("renice", None);
    let renice_page = Rc::clone(processes);
    let renice_window = window.clone();
    let renice_control = Arc::clone(control);
    renice.connect_activate(move |_, _| show_renice(&renice_window, &renice_page.selected(), &renice_control));
    window.add_action(&renice);

    for (name, sig, verb) in [
        ("pause-proc", libc::SIGSTOP, "paused"),
        ("resume-proc", libc::SIGCONT, "resumed"),
    ] {
        let action = gio::SimpleAction::new(name, None);
        let page = Rc::clone(processes);
        let parent = window.clone();
        let ov = overlay.clone();
        let ctrl = Arc::clone(control);
        action.connect_activate(move |_, _| {
            let targets = page.selected();
            if targets.is_empty() {
                inform(&parent, "Select a process first.");
                return;
            }
            let mut errors = Vec::new();
            for t in &targets {
                if let Err(err) = actions::signal_if_same_process(t.pid, t.start_ticks, sig) {
                    errors.push(format!("{}: {err}", t.name));
                }
            }
            ctrl.poke();
            if errors.is_empty() {
                toast(&ov, &format!("{} {verb}", targets[0].name));
            } else {
                inform(&parent, &errors.join("\n"));
            }
        });
        window.add_action(&action);
    }

    let affinity = gio::SimpleAction::new("affinity", None);
    let aff_page = Rc::clone(processes);
    let aff_window = window.clone();
    let aff_control = Arc::clone(control);
    affinity.connect_activate(move |_, _| show_affinity(&aff_window, &aff_page.selected(), &aff_control));
    window.add_action(&affinity);

    let open_files = gio::SimpleAction::new("open-files", None);
    let of_page = Rc::clone(processes);
    let of_window = window.clone();
    open_files.connect_activate(move |_, _| show_open_files(&of_window, &of_page.selected()));
    window.add_action(&open_files);

    let export_csv = gio::SimpleAction::new("export-csv", None);
    let csv_history = Rc::clone(history);
    let csv_window = window.clone();
    let csv_overlay = overlay.clone();
    export_csv.connect_activate(move |_, _| {
        let data = csv_history.export_csv();
        let dialog = gtk4::FileDialog::builder()
            .title("Export history as CSV")
            .initial_name("shadowmonitor-history.csv")
            .modal(true)
            .build();
        let parent = csv_window.clone();
        let ov = csv_overlay.clone();
        dialog.save(Some(&csv_window), None::<&gio::Cancellable>, move |result| {
            let Ok(file) = result else {
                return;
            };
            let Some(path) = file.path() else {
                inform(&parent, "That location has no local path.");
                return;
            };
            match std::fs::write(&path, data) {
                Ok(()) => toast(&ov, &format!("Saved {}", path.display())),
                Err(err) => inform(&parent, &err.to_string()),
            }
        });
    });
    window.add_action(&export_csv);

    let end_conn = gio::SimpleAction::new("end-connection", None);
    let end_conn_page = Rc::clone(connections);
    let end_conn_window = window.clone();
    let end_conn_processes = Rc::clone(processes);
    let end_conn_control = Arc::clone(control);
    end_conn.connect_activate(move |_, _| {
        let Some((pid, name)) = end_conn_page.selected_pid() else {
            inform(&end_conn_window, "Select a connection whose process is known.");
            return;
        };
        let Some(mut target) = end_conn_processes.lookup(pid) else {
            inform(
                &end_conn_window,
                "That process is not in the current process list, so it was not signaled.",
            );
            return;
        };
        if target.name.is_empty() {
            target.name = name;
        }
        confirm_signal(&end_conn_window, &[target], false, &end_conn_control);
    });
    window.add_action(&end_conn);

    for (name, verb) in [
        ("service-start", "start"),
        ("service-stop", "stop"),
        ("service-restart", "restart"),
        ("service-reload", "reload"),
        ("service-enable", "enable"),
        ("service-disable", "disable"),
    ] {
        let action = gio::SimpleAction::new(name, None);
        let page = Rc::clone(services);
        let parent = window.clone();
        let control = Arc::clone(control);
        let overlay = overlay.clone();
        let verb = verb.to_string();
        action.connect_activate(move |_, _| {
            if *page.showing_startup.borrow() {
                inform(&parent, "Switch to Services to manage a unit.");
                return;
            }
            let Some((unit, user_unit)) = page.selected_service() else {
                inform(&parent, "Select a service first.");
                return;
            };
            match actions::systemctl(user_unit, &verb, &unit) {
                Ok(()) => {
                    control.request_aux();
                    toast(&overlay, &format!("{verb} {unit}"));
                }
                Err(err) => inform(&parent, &err),
            }
        });
        window.add_action(&action);
    }

    let svc_logs = gio::SimpleAction::new("service-logs", None);
    let logs_page = Rc::clone(services);
    let logs_window = window.clone();
    svc_logs.connect_activate(move |_, _| {
        if *logs_page.showing_startup.borrow() {
            inform(&logs_window, "Switch to Services to inspect unit logs.");
            return;
        }
        let Some((unit, user_unit)) = logs_page.selected_service() else {
            inform(&logs_window, "Select a service first.");
            return;
        };
        let text = match actions::service_logs(user_unit, &unit, 150) {
            Ok(out) => out,
            Err(err) => err,
        };
        show_text_dialog(&logs_window, &format!("Logs: {unit}"), &text, 820, 500);
    });
    window.add_action(&svc_logs);

    let enable = gio::SimpleAction::new("startup-enable", None);
    let enable_page = Rc::clone(services);
    let enable_window = window.clone();
    let enable_control = Arc::clone(control);
    enable.connect_activate(move |_, _| {
        toggle_startup(&enable_window, &enable_page, &enable_control, true);
    });
    window.add_action(&enable);
    let disable = gio::SimpleAction::new("startup-disable", None);
    let disable_page = Rc::clone(services);
    let disable_window = window.clone();
    let disable_control = Arc::clone(control);
    disable.connect_activate(move |_, _| {
        toggle_startup(&disable_window, &disable_page, &disable_control, false);
    });
    window.add_action(&disable);

    let find = gio::SimpleAction::new("find-file", None);
    let find_window = window.clone();
    let find_hits = Arc::clone(file_hits);
    let find_overlay = overlay.clone();
    find.connect_activate(move |_, _| {
        let dialog = gtk4::FileDialog::builder()
            .title("Find which process is using a file")
            .modal(true)
            .build();
        let hits = Arc::clone(&find_hits);
        let parent = find_window.clone();
        let dialog_parent = parent.clone();
        let overlay = find_overlay.clone();
        dialog.open(Some(&dialog_parent), None::<&gio::Cancellable>, move |result| {
            let Ok(file) = result else {
                return;
            };
            let Some(path) = file.path() else {
                inform(&parent, "That location has no local path.");
                return;
            };
            toast(&overlay, "Searching open files…");
            let hits = Arc::clone(&hits);
            std::thread::spawn(move || {
                let found = actions::find_file_users(&path);
                *hits.lock().expect("file search") = Some(found);
            });
        });
    });
    window.add_action(&find);

    let shortcuts = gio::SimpleAction::new("shortcuts", None);
    let shortcuts_window = window.clone();
    shortcuts.connect_activate(move |_, _| {
        inform(
            &shortcuts_window,
            "Ctrl+1…9  Processes, Performance, Services, Startup, Connections, History, Components, Settings, About\nCtrl+F  search\nDelete  end process\nShift+Delete  kill process\nEnter  details\nF5  sample now\nCtrl+.  pause updates\nCtrl+Q  quit",
        );
    });
    window.add_action(&shortcuts);
}

fn add_page_action(
    app: &adw::Application,
    window: &adw::ApplicationWindow,
    select: &Rc<dyn Fn(&str)>,
    action: &str,
    page: &str,
    accels: &[&str],
) {
    let select = Rc::clone(select);
    let page = page.to_string();
    let simple = gio::SimpleAction::new(action, None);
    simple.connect_activate(move |_, _| select(&page));
    window.add_action(&simple);
    app.set_accels_for_action(&format!("win.{action}"), accels);
}

fn tool_row() -> gtk4::Box {
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    row.set_valign(gtk4::Align::Center);
    row
}

fn caption_button(icon: &str, tooltip: &str) -> gtk4::Button {
    let button = gtk4::Button::from_icon_name(icon);
    button.add_css_class("caption");
    button.set_tooltip_text(Some(tooltip));
    button.set_size_request(46, 32);
    button
}

fn caption_label(text: &str, tooltip: &str) -> gtk4::Button {
    let button = gtk4::Button::with_label(text);
    button.add_css_class("caption");
    button.set_tooltip_text(Some(tooltip));
    button.set_size_request(46, 32);
    button
}

fn icon_action(icon: &str, tooltip: &str, action: &str) -> gtk4::Button {
    let button = gtk4::Button::from_icon_name(icon);
    button.add_css_class("tool");
    button.set_tooltip_text(Some(tooltip));
    button.set_action_name(Some(action));
    button
}

fn text_action(label: &str, action: &str) -> gtk4::Button {
    let button = gtk4::Button::with_label(label);
    button.add_css_class("tool");
    button.set_action_name(Some(action));
    button
}

fn icon_toggle(icon: &str, tooltip: &str, group: Option<&gtk4::ToggleButton>) -> gtk4::ToggleButton {
    let button = gtk4::ToggleButton::new();
    button.set_icon_name(icon);
    button.add_css_class("tool");
    button.set_tooltip_text(Some(tooltip));
    if let Some(group) = group {
        button.set_group(Some(group));
    }
    button
}

fn stat_label(text: &str) -> gtk4::Label {
    let label = gtk4::Label::new(Some(text));
    label.add_css_class("ink-2");
    label.add_css_class("num");
    label.set_margin_start(10);
    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    label
}

fn format_interval(ms: u64) -> String {
    if ms < 1000 {
        format!("Updates every {:.1} s", ms as f64 / 1000.0)
    } else if ms % 1000 == 0 {
        format!("Updates every {} s", ms / 1000)
    } else {
        format!("Updates every {:.1} s", ms as f64 / 1000.0)
    }
}

fn paint_status(snap: &Snapshot, labels: &StatusLabels, interval_ms: u64) {
    let thread_count: i64 = snap.processes.iter().map(|row| i64::from(row.threads)).sum();
    labels.threads.set_label(&format!("Threads {thread_count}"));
    labels.fds.set_label(&format!("FDs {}", snap.open_fds));
    labels.cached.set_label(&format!("Cached {}", crate::format::bytes(snap.mem_cached)));
    labels.swap.set_label(&format!("Swap {}", crate::format::bytes(snap.swap_used)));
    labels.up.set_label(&format!("Up time {}", crate::format::uptime(snap.uptime_secs)));
    labels.interval.set_label(&format_interval(interval_ms));
    let administrator = snap.my_uid == 0;
    labels.role.set_label(if administrator { "Administrator" } else { "Standard user" });
    labels.role.set_tooltip_text(Some(if administrator {
        "Running as root. Signals and system services follow the kernel's permissions."
    } else {
        "Some processes need extra permission to read or end."
    }));
}

fn confirm_signal(parent: &adw::ApplicationWindow, targets: &[ProcTarget], force: bool, control: &Arc<Control>) {
    if targets.is_empty() {
        inform(parent, "Select a process first.");
        return;
    }
    let heading = if force { "Kill processes?" } else { "End processes?" };
    let body = if targets.len() == 1 {
        format!(
            "{} (PID {}) will receive {}.",
            targets[0].name,
            targets[0].pid,
            if force { "SIGKILL" } else { "SIGTERM" }
        )
    } else {
        format!(
            "{} processes will receive {}.",
            targets.len(),
            if force { "SIGKILL" } else { "SIGTERM" }
        )
    };
    let dialog = adw::AlertDialog::new(Some(heading), Some(&body));
    dialog.add_response("cancel", "Cancel");
    dialog.add_response("end", if force { "Kill" } else { "End" });
    dialog.set_response_appearance("end", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let targets: Vec<ProcTarget> = targets.to_vec();
    let parent = parent.clone();
    let present_on = parent.clone();
    let control = Arc::clone(control);
    dialog.connect_response(None, move |dialog, response| {
        if response == "end" {
            let signal = if force { libc::SIGKILL } else { libc::SIGTERM };
            let mut errors = Vec::new();
            for target in &targets {
                if let Err(err) = actions::signal_if_same_process(target.pid, target.start_ticks, signal) {
                    errors.push(format!("{}: {err}", target.name));
                }
            }
            control.poke();
            if !errors.is_empty() {
                inform(&parent, &errors.join("\n"));
            }
        }
        dialog.close();
    });
    dialog.present(Some(&present_on));
}

fn show_details(parent: &adw::ApplicationWindow, targets: &[ProcTarget]) {
    let Some(target) = targets.first() else {
        inform(parent, "Select a process first.");
        return;
    };
    if targets.len() > 1 {
        inform(parent, "Select a single process to see its details.");
        return;
    }
    let label = gtk4::Label::new(Some(&target.summary));
    label.set_selectable(true);
    label.set_wrap(true);
    label.set_xalign(0.0);
    label.set_margin_top(12);
    label.set_margin_bottom(12);
    label.set_margin_start(16);
    label.set_margin_end(16);
    let scroll = gtk4::ScrolledWindow::new();
    scroll.set_child(Some(&label));
    scroll.set_min_content_height(240);
    scroll.set_min_content_width(460);
    let dialog = adw::Dialog::new();
    dialog.set_title(&target.name);
    dialog.set_child(Some(&scroll));
    dialog.set_content_width(560);
    dialog.set_content_height(420);
    dialog.present(Some(parent));
}

fn show_renice(parent: &adw::ApplicationWindow, targets: &[ProcTarget], control: &Arc<Control>) {
    if targets.is_empty() {
        inform(parent, "Select a process first.");
        return;
    }
    let spin = gtk4::SpinButton::with_range(-20.0, 19.0, 1.0);
    spin.set_value(targets[0].nice as f64);
    let apply = gtk4::Button::with_label("Apply");
    apply.add_css_class("suggested-action");
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    row.set_margin_top(16);
    row.set_margin_bottom(16);
    row.set_margin_start(16);
    row.set_margin_end(16);
    let caption = gtk4::Label::new(Some("Nice"));
    row.append(&caption);
    row.append(&spin);
    row.append(&apply);
    let dialog = adw::Dialog::new();
    dialog.set_title("Change nice");
    dialog.set_child(Some(&row));
    dialog.set_content_width(320);
    let targets = targets.to_vec();
    let parent = parent.clone();
    let present_on = parent.clone();
    let control = Arc::clone(control);
    let dialog_apply = dialog.clone();
    apply.connect_clicked(move |_| {
        let nice = spin.value().round() as i32;
        let mut errors = Vec::new();
        for target in &targets {
            if let Err(err) = actions::renice_if_same_process(target.pid, target.start_ticks, nice) {
                errors.push(format!("{}: {err}", target.name));
            }
        }
        control.poke();
        dialog_apply.close();
        if !errors.is_empty() {
            inform(&parent, &errors.join("\n"));
        }
    });
    dialog.present(Some(&present_on));
}

fn toggle_startup(parent: &adw::ApplicationWindow, page: &ServicePage, control: &Arc<Control>, enabled: bool) {
    if !*page.showing_startup.borrow() {
        inform(parent, "Switch the list to Startup apps first.");
        return;
    }
    let Some((file_name, _)) = page.selected_startup() else {
        inform(parent, "Select a startup app first.");
        return;
    };
    match crate::startup::set_startup_enabled(&file_name, enabled) {
        Ok(()) => {
            control.request_aux();
            inform(parent, &format!("{file_name} is now {}.", if enabled { "enabled" } else { "disabled" }));
        }
        Err(err) => inform(parent, &err),
    }
}

fn present_file_users(parent: &adw::ApplicationWindow, result: Result<Vec<FileUser>, String>) {
    let text = match result {
        Err(err) => {
            inform(parent, &err);
            return;
        }
        Ok(users) if users.is_empty() => {
            inform(parent, "No process has that path open or mapped.");
            return;
        }
        Ok(users) => {
            let mut text = format!("{} matches\n", users.len());
            for user in users.iter().take(300) {
                text.push_str(&format!("{:>7}  {:<16}  {:<4}  {}\n", user.pid, user.name, user.via, user.target));
            }
            text
        }
    };
    let label = gtk4::Label::new(Some(&text));
    label.set_selectable(true);
    label.set_xalign(0.0);
    label.add_css_class("monospace");
    label.set_margin_top(8);
    label.set_margin_start(12);
    label.set_margin_end(12);
    let scroll = gtk4::ScrolledWindow::new();
    scroll.set_child(Some(&label));
    scroll.set_min_content_height(280);
    let dialog = adw::Dialog::new();
    dialog.set_title("File use");
    dialog.set_child(Some(&scroll));
    dialog.set_content_width(720);
    dialog.set_content_height(460);
    dialog.present(Some(parent));
}

fn show_affinity(parent: &adw::ApplicationWindow, targets: &[ProcTarget], control: &Arc<Control>) {
    let Some(target) = targets.first() else {
        inform(parent, "Select a process first.");
        return;
    };
    let current = actions::read_affinity(target.pid)
        .map(|cpus| format_cpulist(&cpus))
        .unwrap_or_default();
    let entry = gtk4::Entry::new();
    entry.set_text(&current);
    entry.set_hexpand(true);
    entry.set_placeholder_text(Some("e.g. 0-3 or 0,2,4"));
    let apply = gtk4::Button::with_label("Apply");
    apply.add_css_class("suggested-action");
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    row.set_margin_top(16);
    row.set_margin_bottom(16);
    row.set_margin_start(16);
    row.set_margin_end(16);
    row.append(&gtk4::Label::new(Some("CPUs")));
    row.append(&entry);
    row.append(&apply);
    let dialog = adw::Dialog::new();
    dialog.set_title(&format!("CPU affinity — {}", target.name));
    dialog.set_child(Some(&row));
    dialog.set_content_width(380);
    let target = target.clone();
    let parent_err = parent.clone();
    let control = Arc::clone(control);
    let dialog_apply = dialog.clone();
    apply.connect_clicked(move |_| {
        match parse_cpulist(&entry.text()) {
            Ok(cpus) => {
                if let Err(err) = actions::set_affinity_if_same_process(target.pid, target.start_ticks, &cpus) {
                    dialog_apply.close();
                    inform(&parent_err, &err);
                } else {
                    control.poke();
                    dialog_apply.close();
                }
            }
            Err(err) => {
                inform(&parent_err, &err);
            }
        }
    });
    dialog.present(Some(parent));
}

fn show_open_files(parent: &adw::ApplicationWindow, targets: &[ProcTarget]) {
    let Some(target) = targets.first() else {
        inform(parent, "Select a process first.");
        return;
    };
    let text = match actions::process_open_files(target.pid, 200) {
        Ok(items) if items.is_empty() => "No readable open file descriptors.".to_string(),
        Ok(items) => format!("{} descriptors shown\n\n{}", items.len(), items.join("\n")),
        Err(err) => err,
    };
    show_text_dialog(parent, &format!("Open files — {} ({})", target.name, target.pid), &text, 740, 460);
}

fn show_text_dialog(parent: &adw::ApplicationWindow, title: &str, text: &str, width: i32, height: i32) {
    let label = gtk4::Label::new(Some(text));
    label.set_selectable(true);
    label.set_xalign(0.0);
    label.set_yalign(0.0);
    label.add_css_class("monospace");
    label.set_margin_top(10);
    label.set_margin_bottom(10);
    label.set_margin_start(12);
    label.set_margin_end(12);
    let scroll = gtk4::ScrolledWindow::new();
    scroll.set_child(Some(&label));
    scroll.set_min_content_height(260);
    let dialog = adw::Dialog::new();
    dialog.set_title(title);
    dialog.set_child(Some(&scroll));
    dialog.set_content_width(width);
    dialog.set_content_height(height);
    dialog.present(Some(parent));
}

fn inform(parent: &impl IsA<gtk4::Widget>, message: &str) {
    let dialog = adw::AlertDialog::new(Some("ShadowMonitor"), Some(message));
    dialog.add_response("ok", "OK");
    dialog.set_default_response(Some("ok"));
    dialog.present(Some(parent));
}

fn toast(overlay: &adw::ToastOverlay, message: &str) {
    let toast = adw::Toast::new(message);
    toast.set_timeout(4);
    overlay.add_toast(toast);
}

fn load_style() {
    let Some(display) = gtk4::gdk::Display::default() else {
        return;
    };
    let provider = gtk4::CssProvider::new();
    provider.load_from_string(include_str!("../../data/style.css"));
    gtk4::style_context_add_provider_for_display(&display, &provider, gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION);
    let theme = gtk4::IconTheme::for_display(&display);
    if !theme.has_icon("shadowmonitor") {
        #[cfg(debug_assertions)]
        {
            let icons = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data/icons");
            if icons.is_dir() {
                theme.add_search_path(&icons);
            }
        }
        #[cfg(not(debug_assertions))]
        if let Ok(exe) = std::env::current_exe() {
            if let Some(release_dir) = exe.parent().filter(|p| p.ends_with("target/release")) {
                if let Some(icons) = release_dir
                    .parent()
                    .and_then(|p| p.parent())
                    .map(|p| p.join("data/icons"))
                {
                    if icons.is_dir() {
                        theme.add_search_path(&icons);
                    }
                }
            }
        }
    }
    gtk4::Window::set_default_icon_name("shadowmonitor");
}
