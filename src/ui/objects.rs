//! Row objects behind the column views. GTK sorts and filters these in place,
//! so a one-second refresh does not rebuild the list or drop the selection.

use gtk4::glib;
use gtk4::glib::prelude::*;
use gtk4::glib::Properties;
use gtk4::glib::subclass::prelude::*;

use crate::format::{self, bytes, percent, rate};
use crate::model::{ConnRow, ProcessRow, ServiceRow, StartupRow};

glib::wrapper! {
    pub struct ProcessObject(ObjectSubclass<process::ProcessObject>);
}

impl ProcessObject {
    pub fn from_row(row: &ProcessRow) -> Self {
        let object: Self = glib::Object::builder().build();
        object.apply(row);
        object
    }

    pub fn apply(&self, row: &ProcessRow) {
        set_text(self.name(), &row.name, |value| self.set_name(value));
        set_i32(self.pid(), row.pid, |value| self.set_pid(value));
        set_i32(self.ppid(), row.ppid, |value| self.set_ppid(value));
        set_u32(self.uid(), row.uid, |value| self.set_uid(value));
        set_text(self.user(), &row.user, |value| self.set_user(value));
        set_f64(self.cpu(), row.cpu as f64, 0.05, |value| self.set_cpu(value));
        set_i64(self.rss(), row.rss as i64, |value| self.set_rss(value));
        set_i64(self.vsz(), row.vsz as i64, |value| self.set_vsz(value));
        set_f64(self.read_bps(), row.read_bps, 1.0, |value| self.set_read_bps(value));
        set_f64(self.write_bps(), row.write_bps, 1.0, |value| self.set_write_bps(value));
        set_i32(self.threads(), row.threads, |value| self.set_threads(value));
        set_text(self.state(), &row.state_label, |value| self.set_state(value));
        set_i32(self.nice(), row.nice, |value| self.set_nice(value));
        set_text(self.cmdline(), &row.cmdline, |value| self.set_cmdline(value));
        set_text(self.exe(), &row.exe, |value| self.set_exe(value));
        let started = format::format_unix(row.started_unix);
        set_text(self.started(), &started, |value| self.set_started(value));
        set_u64(self.start_ticks(), row.start_ticks, |value| self.set_start_ticks(value));
        if self.userspace() != row.userspace {
            self.set_userspace(row.userspace);
        }
    }

    pub fn summary(&self) -> String {
        format!(
            "{name}\nPID {pid} · parent {ppid} · {user} (uid {uid})\nState {state} · {threads} threads · nice {nice}\nCPU {cpu} · memory {rss} · virtual {vsz}\nRead {read} · write {write}\nStarted {started}\nExecutable {exe}\n\n{cmd}",
            name = self.name(),
            pid = self.pid(),
            ppid = self.ppid(),
            user = self.user(),
            uid = self.uid(),
            state = self.state(),
            threads = self.threads(),
            nice = self.nice(),
            cpu = percent(self.cpu() as f32),
            rss = bytes(self.rss().max(0) as u64),
            vsz = bytes(self.vsz().max(0) as u64),
            read = rate(self.read_bps()),
            write = rate(self.write_bps()),
            started = self.started(),
            exe = if self.exe().is_empty() { "—".to_string() } else { self.exe() },
            cmd = if self.cmdline().is_empty() { "—".to_string() } else { self.cmdline() },
        )
    }
}

mod process {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[derive(Default, Properties)]
    #[properties(wrapper_type = super::ProcessObject)]
    pub struct ProcessObject {
        #[property(get, set)]
        name: RefCell<String>,
        #[property(get, set)]
        pid: Cell<i32>,
        #[property(get, set)]
        ppid: Cell<i32>,
        #[property(get, set)]
        uid: Cell<u32>,
        #[property(get, set)]
        user: RefCell<String>,
        #[property(get, set)]
        cpu: Cell<f64>,
        #[property(get, set)]
        rss: Cell<i64>,
        #[property(get, set)]
        vsz: Cell<i64>,
        #[property(get, set)]
        read_bps: Cell<f64>,
        #[property(get, set)]
        write_bps: Cell<f64>,
        #[property(get, set)]
        threads: Cell<i32>,
        #[property(get, set)]
        state: RefCell<String>,
        #[property(get, set)]
        nice: Cell<i32>,
        #[property(get, set)]
        cmdline: RefCell<String>,
        #[property(get, set)]
        exe: RefCell<String>,
        #[property(get, set)]
        started: RefCell<String>,
        #[property(get, set)]
        start_ticks: Cell<u64>,
        #[property(get, set)]
        userspace: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ProcessObject {
        const NAME: &'static str = "ShadowProcess";
        type Type = super::ProcessObject;
    }

    #[glib::derived_properties]
    impl ObjectImpl for ProcessObject {}
}

glib::wrapper! {
    pub struct ConnObject(ObjectSubclass<conn::ConnObject>);
}

impl ConnObject {
    pub fn from_row(row: &ConnRow) -> Self {
        let object: Self = glib::Object::builder().build();
        object.apply(row);
        object
    }

    pub fn apply(&self, row: &ConnRow) {
        set_text(self.proto(), &row.proto, |value| self.set_proto(value));
        set_text(self.local(), &row.local, |value| self.set_local(value));
        set_text(self.remote(), &row.remote, |value| self.set_remote(value));
        set_text(self.state(), &row.state, |value| self.set_state(value));
        set_text(self.process(), &row.process, |value| self.set_process(value));
        set_i32(self.pid(), row.pid, |value| self.set_pid(value));
        set_u64(self.inode(), row.inode, |value| self.set_inode(value));
    }
}

mod conn {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[derive(Default, Properties)]
    #[properties(wrapper_type = super::ConnObject)]
    pub struct ConnObject {
        #[property(get, set)]
        proto: RefCell<String>,
        #[property(get, set)]
        local: RefCell<String>,
        #[property(get, set)]
        remote: RefCell<String>,
        #[property(get, set)]
        state: RefCell<String>,
        #[property(get, set)]
        process: RefCell<String>,
        #[property(get, set)]
        pid: Cell<i32>,
        #[property(get, set)]
        inode: Cell<u64>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ConnObject {
        const NAME: &'static str = "ShadowConnection";
        type Type = super::ConnObject;
    }

    #[glib::derived_properties]
    impl ObjectImpl for ConnObject {}
}

glib::wrapper! {
    pub struct ServiceObject(ObjectSubclass<service::ServiceObject>);
}

impl ServiceObject {
    pub fn from_row(row: &ServiceRow) -> Self {
        let object: Self = glib::Object::builder().build();
        object.apply(row);
        object
    }

    pub fn apply(&self, row: &ServiceRow) {
        set_text(self.unit(), &row.unit, |value| self.set_unit(value));
        set_text(self.load(), &row.load, |value| self.set_load(value));
        set_text(self.active(), &row.active, |value| self.set_active(value));
        set_text(self.sub(), &row.sub, |value| self.set_sub(value));
        set_text(self.description(), &row.description, |value| self.set_description(value));
        set_text(self.enabled(), &row.enabled, |value| self.set_enabled(value));
        if self.user_unit() != row.user_unit {
            self.set_user_unit(row.user_unit);
        }
        let scope = if row.user_unit { "User" } else { "System" };
        set_text(self.scope(), scope, |value| self.set_scope(value));
    }
}

mod service {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[derive(Default, Properties)]
    #[properties(wrapper_type = super::ServiceObject)]
    pub struct ServiceObject {
        #[property(get, set)]
        unit: RefCell<String>,
        #[property(get, set)]
        load: RefCell<String>,
        #[property(get, set)]
        active: RefCell<String>,
        #[property(get, set)]
        sub: RefCell<String>,
        #[property(get, set)]
        description: RefCell<String>,
        #[property(get, set)]
        enabled: RefCell<String>,
        #[property(get, set)]
        scope: RefCell<String>,
        #[property(get, set)]
        user_unit: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ServiceObject {
        const NAME: &'static str = "ShadowService";
        type Type = super::ServiceObject;
    }

    #[glib::derived_properties]
    impl ObjectImpl for ServiceObject {}
}

glib::wrapper! {
    pub struct StartupObject(ObjectSubclass<startup::StartupObject>);
}

impl StartupObject {
    pub fn from_row(row: &StartupRow) -> Self {
        let object: Self = glib::Object::builder().build();
        object.apply(row);
        object
    }

    pub fn apply(&self, row: &StartupRow) {
        set_text(self.name(), &row.name, |value| self.set_name(value));
        set_text(self.exec(), &row.exec, |value| self.set_exec(value));
        set_text(self.file_name(), &row.file_name, |value| self.set_file_name(value));
        set_text(self.source(), &row.source, |value| self.set_source(value));
        if self.hidden() != row.hidden {
            self.set_hidden(row.hidden);
        }
        let state = if row.hidden { "Disabled" } else { "Enabled" };
        set_text(self.state(), state, |value| self.set_state(value));
    }
}

mod startup {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[derive(Default, Properties)]
    #[properties(wrapper_type = super::StartupObject)]
    pub struct StartupObject {
        #[property(get, set)]
        name: RefCell<String>,
        #[property(get, set)]
        exec: RefCell<String>,
        #[property(get, set)]
        file_name: RefCell<String>,
        #[property(get, set)]
        source: RefCell<String>,
        #[property(get, set)]
        state: RefCell<String>,
        #[property(get, set)]
        hidden: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for StartupObject {
        const NAME: &'static str = "ShadowStartup";
        type Type = super::StartupObject;
    }

    #[glib::derived_properties]
    impl ObjectImpl for StartupObject {}
}

fn set_text(current: String, next: &str, apply: impl FnOnce(String)) {
    if current != next {
        apply(next.to_string());
    }
}

fn set_i32(current: i32, next: i32, apply: impl FnOnce(i32)) {
    if current != next {
        apply(next);
    }
}

fn set_i64(current: i64, next: i64, apply: impl FnOnce(i64)) {
    if current != next {
        apply(next);
    }
}

fn set_u32(current: u32, next: u32, apply: impl FnOnce(u32)) {
    if current != next {
        apply(next);
    }
}

fn set_u64(current: u64, next: u64, apply: impl FnOnce(u64)) {
    if current != next {
        apply(next);
    }
}

fn set_f64(current: f64, next: f64, epsilon: f64, apply: impl FnOnce(f64)) {
    if (current - next).abs() > epsilon {
        apply(next);
    }
}
