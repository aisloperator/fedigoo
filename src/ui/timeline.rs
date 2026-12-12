//! A paged, scrollable list of API items (statuses, notifications, accounts…).

use super::{account, app::App, pages, status};
use crate::api::Body;
use crate::json::Value;
use crate::model::{self, Account, Notification, Status, Tag};
use gtk::{glib, prelude::*};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

#[derive(Clone, Debug)]
pub enum Source {
    Statuses(String, Vec<(String, String)>),
    Notifications(Vec<(String, String)>),
    Conversations,
    Accounts(String),
    FollowRequests,
    Tags(String),
    Links,
    Lists,
}

impl Source {
    /// Whether a single click opens a row.  Rows that do nothing but lead
    /// somewhere (trending hashtags and news) open on one click, with the
    /// link cursor; posts and the other rows keep double click (Enter, for
    /// the keyboard), so clicks on their text and buttons don't navigate.
    pub fn single_click(&self) -> bool {
        matches!(self, Source::Tags(_) | Source::Links)
    }

    pub fn statuses(path: &str, query: &[(&str, &str)]) -> Source {
        Source::Statuses(
            path.to_string(),
            query
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        )
    }

    fn request(&self) -> (String, Vec<(String, String)>) {
        let limit = || ("limit".to_string(), "30".to_string());
        match self {
            Source::Statuses(p, q) => {
                let mut q = q.clone();
                q.push(limit());
                (p.clone(), q)
            }
            Source::Notifications(q) => {
                let mut q = q.clone();
                q.push(limit());
                ("/api/v1/notifications".into(), q)
            }
            Source::Conversations => ("/api/v1/conversations".into(), vec![limit()]),
            Source::Accounts(p) => (p.clone(), vec![("limit".into(), "40".into())]),
            Source::FollowRequests => (
                "/api/v1/follow_requests".into(),
                vec![("limit".into(), "40".into())],
            ),
            Source::Tags(p) => (p.clone(), vec![("limit".into(), "20".into())]),
            Source::Links => (
                "/api/v1/trends/links".into(),
                vec![("limit".into(), "20".into())],
            ),
            Source::Lists => ("/api/v1/lists".into(), vec![]),
        }
    }

    /// Whether the user's own new post `st` belongs in this timeline, as the
    /// server would list it, so it can show at once after posting: the stream
    /// only covers Home, and may be off (#44).
    pub fn shows_own_post(&self, st: &Status, my_id: &str) -> bool {
        let Source::Statuses(path, query) = self else {
            return false;
        };
        let set = |k: &str| query.iter().any(|(qk, v)| qk == k && v == "true");
        let public = st.visibility == "public";
        let media_ok = !set("only_media") || !st.media.is_empty();
        if path == "/api/v1/timelines/home" {
            return st.visibility != "direct";
        }
        if path == "/api/v1/timelines/public" {
            return public && !set("remote") && media_ok;
        }
        if let Some(tag) = path.strip_prefix("/api/v1/timelines/tag/") {
            return public
                && st
                    .tags
                    .iter()
                    .any(|t| crate::api::escape(t).eq_ignore_ascii_case(tag));
        }
        if *path == format!("/api/v1/accounts/{my_id}/statuses") {
            // Without replies still lists replies to oneself (threads).
            let reply_to_other =
                st.in_reply_to_id.is_some() && st.in_reply_to_account_id.as_deref() != Some(my_id);
            return st.visibility != "direct"
                && !set("pinned")
                && media_ok
                && !(set("exclude_replies") && reply_to_other);
        }
        false
    }

    /// Whether a streamed item of `event` belongs in this timeline.
    fn accepts(&self, event: &str, item: &Value) -> bool {
        match (self, event) {
            (Source::Statuses(p, _), "update") => p == "/api/v1/timelines/home",
            (Source::Notifications(q), "notification") => {
                let kind = item["type"].str();
                let types: Vec<_> = q
                    .iter()
                    .filter(|(k, _)| k == "types[]")
                    .map(|(_, v)| v)
                    .collect();
                types.is_empty() || types.iter().any(|t| *t == kind)
            }
            _ => false,
        }
    }
}

pub struct Timeline {
    app: Rc<App>,
    me: Weak<Timeline>,
    root: gtk::Box,
    scroller: gtk::ScrolledWindow,
    list: gtk::ListBox,
    more_btn: gtk::Button,
    spinner: gtk::Spinner,
    end_label: gtk::Label,
    new_btn: gtk::Button,
    source: RefCell<Source>,
    next: RefCell<Option<String>>,
    offset: Cell<usize>,
    loading: Cell<bool>,
    epoch: Cell<u32>,
    pending: RefCell<Vec<Value>>,
    /// Status ids shown by each row, for live deletes and edits.
    rows: RefCell<Vec<(Vec<String>, gtk::ListBoxRow)>>,
    activations: RefCell<Vec<(gtk::ListBoxRow, Rc<dyn Fn()>)>>,
    /// Combined favorite/boost notifications (#46), by
    /// `model::notification_group_key`: their row and items, newest first.
    groups: RefCell<HashMap<String, (gtk::ListBoxRow, Vec<Value>)>>,
    /// The notifications read marker when the list was loaded: newer ones
    /// are grouped apart from ones already seen.
    group_floor: RefCell<String>,
}

impl Timeline {
    pub fn new(app: &Rc<App>, source: Source, header: Option<gtk::Widget>) -> Rc<Timeline> {
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        list.set_activate_on_single_click(source.single_click());
        list.add_css_class("timeline");

        let more_btn = gtk::Button::with_label("Load more");
        more_btn.set_halign(gtk::Align::Center);
        more_btn.set_visible(false);
        let spinner = gtk::Spinner::new();
        spinner.set_size_request(24, 24);
        let end_label = gtk::Label::new(Some("Nothing to show here."));
        end_label.add_css_class("dim-label");
        end_label.set_visible(false);
        let footer = gtk::Box::new(gtk::Orientation::Vertical, 6);
        footer.set_margin_top(12);
        footer.set_margin_bottom(24);
        footer.append(&spinner);
        footer.append(&more_btn);
        footer.append(&end_label);

        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.add_css_class("timeline-column");
        if let Some(h) = &header {
            content.append(h);
        }
        content.append(&list);
        content.append(&footer);
        let clamp = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        clamp.set_halign(gtk::Align::Center);
        clamp.append(&content);
        content.set_size_request(380, -1);
        content.set_hexpand(true);
        clamp.set_hexpand(true);

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&clamp)
            .build();

        let new_btn = gtk::Button::with_label("New posts");
        new_btn.add_css_class("suggested-action");
        new_btn.add_css_class("pill");
        new_btn.set_halign(gtk::Align::Center);
        new_btn.set_valign(gtk::Align::Start);
        new_btn.set_margin_top(8);
        new_btn.set_visible(false);
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&scroller));
        overlay.add_overlay(&new_btn);
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&overlay);

        let tl = Rc::new_cyclic(|me| Timeline {
            app: app.clone(),
            me: me.clone(),
            root,
            scroller,
            list,
            more_btn,
            spinner,
            end_label,
            new_btn,
            source: RefCell::new(source),
            next: RefCell::new(None),
            offset: Cell::new(0),
            loading: Cell::new(false),
            epoch: Cell::new(0),
            pending: RefCell::new(Vec::new()),
            rows: RefCell::new(Vec::new()),
            activations: RefCell::new(Vec::new()),
            groups: RefCell::new(HashMap::new()),
            group_floor: RefCell::new(String::new()),
        });

        let w = Rc::downgrade(&tl);
        tl.more_btn.connect_clicked(move |_| {
            if let Some(t) = w.upgrade() {
                t.load_more();
            }
        });
        let w = Rc::downgrade(&tl);
        tl.scroller.connect_edge_reached(move |_, pos| {
            if pos == gtk::PositionType::Bottom
                && let Some(t) = w.upgrade()
            {
                t.load_more();
            }
        });
        let w = Rc::downgrade(&tl);
        tl.new_btn.connect_clicked(move |_| {
            if let Some(t) = w.upgrade() {
                t.show_pending();
            }
        });
        let w = Rc::downgrade(&tl);
        tl.list.connect_row_activated(move |_, row| {
            let Some(t) = w.upgrade() else { return };
            let f = t
                .activations
                .borrow()
                .iter()
                .find(|(r, _)| r == row)
                .map(|(_, f)| f.clone());
            if let Some(f) = f {
                f();
            }
        });
        tl.reload();
        tl
    }

    pub fn widget(&self) -> gtk::Widget {
        self.root.clone().upcast()
    }

    pub fn set_source(&self, source: Source) {
        self.list
            .set_activate_on_single_click(source.single_click());
        *self.source.borrow_mut() = source;
        self.reload();
    }

    pub fn reload(&self) {
        self.epoch.set(self.epoch.get().wrapping_add(1));
        self.list.remove_all();
        self.rows.borrow_mut().clear();
        self.activations.borrow_mut().clear();
        self.groups.borrow_mut().clear();
        *self.group_floor.borrow_mut() = self.app.notifications_read_marker();
        self.pending.borrow_mut().clear();
        self.new_btn.set_visible(false);
        *self.next.borrow_mut() = None;
        self.offset.set(0);
        self.loading.set(false);
        self.fetch(None);
    }

    fn load_more(&self) {
        let next = self.next.borrow().clone();
        if let Some(url) = next
            && !self.loading.get()
        {
            self.fetch(Some(url));
        }
    }

    fn fetch(&self, url: Option<String>) {
        self.loading.set(true);
        self.spinner.set_visible(true);
        self.spinner.start();
        self.more_btn.set_visible(false);
        self.end_label.set_visible(false);
        let (path, query) = match url {
            Some(u) => (u, vec![]),
            None => self.source.borrow().request(),
        };
        let epoch = self.epoch.get();
        let api = self.app.api();
        let me = self.me.clone();
        glib::spawn_future_local(async move {
            let q: Vec<(&str, &str)> = query
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            let res = api.request("GET", &path, &q, Body::Empty).await;
            let Some(t) = me.upgrade() else { return };
            if t.epoch.get() != epoch {
                return;
            }
            t.loading.set(false);
            t.spinner.stop();
            t.spinner.set_visible(false);
            match res {
                Ok(resp) => {
                    let items = resp.json.arr();
                    for item in items {
                        t.append_item(item, false);
                    }
                    if path == t.source.borrow().request().0
                        && let Some(first) = items.first()
                    {
                        t.seen(first);
                    }
                    let offset = t.offset.get() + items.len();
                    t.offset.set(offset);
                    let next = resp.next.or_else(|| {
                        // Trends paginate by offset without a Link header.
                        (path.contains("/trends/") && !items.is_empty()).then(|| {
                            let base = path.split('?').next().unwrap_or(&path);
                            format!("{base}?limit=20&offset={offset}")
                        })
                    });
                    t.more_btn.set_visible(next.is_some());
                    *t.next.borrow_mut() = next;
                    t.end_label.set_visible(t.list.first_child().is_none());
                }
                Err(e) => {
                    t.app.toast(&e);
                    t.end_label.set_text(&format!("Could not load: {e}"));
                    t.end_label.set_visible(true);
                }
            }
        });
    }

    fn make_row(&self, item: &Value) -> Option<(gtk::Widget, Vec<String>, Option<Rc<dyn Fn()>>)> {
        let app = &self.app;
        let source = self.source.borrow().clone();
        Some(match source {
            Source::Statuses(..) => {
                let st = Status::from_json(item);
                let ids = vec![st.id.clone(), st.shown().id.clone()];
                let a = app.clone();
                let s2 = st.clone();
                let act: Rc<dyn Fn()> = Rc::new(move || pages::open_thread(&a, s2.shown()));
                (status::build(app, st, false), ids, Some(act))
            }
            Source::Notifications(_) => {
                let n = Notification::from_json(item);
                let ids = n.status.iter().map(|s| s.id.clone()).collect();
                let a = app.clone();
                let act: Option<Rc<dyn Fn()>> = match n.status.clone() {
                    Some(s) => Some(Rc::new(move || pages::open_thread(&a, &s))),
                    None => {
                        let acc = n.account.clone();
                        Some(Rc::new(move || pages::open_profile(&a, acc.clone())))
                    }
                };
                (status::notification(app, n), ids, act)
            }
            Source::Conversations => {
                let last = &item["last_status"];
                if last.is_null() {
                    return None;
                }
                let st = Status::from_json(last);
                let ids = vec![st.id.clone()];
                let a = app.clone();
                let s2 = st.clone();
                let act: Rc<dyn Fn()> = Rc::new(move || pages::open_thread(&a, &s2));
                (status::conversation(app, item, st), ids, Some(act))
            }
            Source::Accounts(_) => {
                let acc = Account::from_json(item);
                let a = app.clone();
                let acc2 = acc.clone();
                let act: Rc<dyn Fn()> = Rc::new(move || pages::open_profile(&a, acc2.clone()));
                (account::row(app, &acc).upcast(), vec![], Some(act))
            }
            Source::FollowRequests => {
                let acc = Account::from_json(item);
                (
                    account::follow_request_row(app, &acc).upcast(),
                    vec![],
                    None,
                )
            }
            Source::Tags(_) => {
                let tag = Tag::from_json(item);
                let a = app.clone();
                let name = tag.name.clone();
                let act: Rc<dyn Fn()> = Rc::new(move || pages::open_hashtag(&a, &name));
                (account::tag_row(&tag).upcast(), vec![], Some(act))
            }
            Source::Links => {
                let a = app.clone();
                let url = item["url"].str().to_string();
                let act: Rc<dyn Fn()> = Rc::new(move || a.open_url(&url));
                (account::link_row(app, item).upcast(), vec![], Some(act))
            }
            Source::Lists => {
                let id = item["id"].str().to_string();
                let title = item["title"].str().to_string();
                let a = app.clone();
                let act: Rc<dyn Fn()> = Rc::new(move || pages::open_list(&a, &id, &title));
                (
                    pages::list_row(app, item, self.me.clone()).upcast(),
                    vec![],
                    Some(act),
                )
            }
        })
    }

    /// Adds a favorite or boost notification to the row of others of its
    /// kind about the same post, if there is one, rebuilding it; a newer one
    /// moves it to the top. Returns the key to start a group under if not.
    fn join_group(&self, item: &Value, at_top: bool) -> Result<(), Option<String>> {
        if !matches!(*self.source.borrow(), Source::Notifications(_)) {
            return Err(None);
        }
        let n = Notification::from_json(item);
        let Some(key) = model::notification_group_key(&n, &self.group_floor.borrow()) else {
            return Err(None);
        };
        let mut groups = self.groups.borrow_mut();
        let Some((row, items)) = groups.get_mut(&key) else {
            return Err(Some(key));
        };
        if items.iter().any(|i| i["id"].str() == n.id) {
            return Ok(());
        }
        if at_top {
            items.insert(0, item.clone());
            self.list.remove(row);
            self.list.prepend(row);
        } else {
            items.push(item.clone());
        }
        let ns: Vec<Notification> = items.iter().map(Notification::from_json).collect();
        row.set_child(Some(&status::notification_group(&self.app, &ns)));
        Ok(())
    }

    fn append_item(&self, item: &Value, at_top: bool) {
        let key = match self.join_group(item, at_top) {
            Ok(()) => return,
            Err(key) => key,
        };
        let Some((w, ids, act)) = self.make_row(item) else {
            return;
        };
        let row = gtk::ListBoxRow::new();
        row.set_child(Some(&w));
        row.set_activatable(act.is_some());
        if act.is_some() && self.source.borrow().single_click() {
            row.set_cursor_from_name(Some("pointer"));
        }
        if at_top {
            self.list.prepend(&row);
        } else {
            self.list.append(&row);
        }
        if let Some(f) = act {
            self.activations.borrow_mut().push((row.clone(), f));
        }
        if let Some(key) = key {
            self.groups
                .borrow_mut()
                .insert(key, (row.clone(), vec![item.clone()]));
        }
        self.rows.borrow_mut().push((ids, row));
    }

    fn contains(&self, id: &str) -> bool {
        self.rows
            .borrow()
            .iter()
            .any(|(ids, _)| ids.first().is_some_and(|i| i == id))
    }

    pub fn on_stream(&self, event: &str, item: &Value) {
        if event == "status.update" {
            // Edits: rebuild rows that show this status directly (not boosts).
            if !matches!(*self.source.borrow(), Source::Statuses(..)) {
                return;
            }
            let id = item["id"].str();
            let st = Status::from_json(item);
            for (ids, row) in self.rows.borrow().iter() {
                if ids.first().is_some_and(|i| i == id) {
                    row.set_child(Some(&status::build(&self.app, st.clone(), false)));
                }
            }
            return;
        }
        if self.source.borrow().accepts(event, item) {
            self.add_new(item);
        }
    }

    /// Shows the user's own new post (the server's copy, `item`) if this
    /// timeline lists it; a new direct message reloads Private mentions.
    pub fn own_post(&self, item: &Value, my_id: &str) {
        let st = Status::from_json(item);
        let source = self.source.borrow().clone();
        if source.shows_own_post(&st, my_id) {
            self.add_new(item);
        } else if matches!(source, Source::Conversations) && st.visibility == "direct" {
            self.reload();
        }
    }

    /// Adds a new item at the top, or behind the "N new items" button if the
    /// view is scrolled down or others are already waiting.
    fn add_new(&self, item: &Value) {
        if self.loading.get() {
            return;
        }
        let id = item["id"].str();
        if self.contains(id) || self.pending.borrow().iter().any(|p| p["id"].str() == id) {
            return;
        }
        let at_top = self.scroller.vadjustment().value() < 1.0;
        if at_top && self.pending.borrow().is_empty() {
            self.append_item(item, true);
            self.end_label.set_visible(false);
            self.seen(item);
        } else {
            self.pending.borrow_mut().push(item.clone());
            let n = self.pending.borrow().len();
            self.new_btn
                .set_label(&format!("{n} new item{}", if n == 1 { "" } else { "s" }));
            self.new_btn.set_visible(true);
        }
    }

    /// Brings in new posts: the ones waiting behind the "N new items"
    /// button if there are any, else a fresh load.
    pub fn check_new(&self) {
        if self.pending.borrow().is_empty() {
            self.reload();
        } else {
            self.show_pending();
        }
    }

    fn show_pending(&self) {
        let items: Vec<Value> = self.pending.borrow_mut().drain(..).collect();
        for item in &items {
            self.append_item(item, true);
        }
        if let Some(newest) = items.last() {
            self.seen(newest);
        }
        self.new_btn.set_visible(false);
        self.scroller.vadjustment().set_value(0.0);
    }

    /// Notes that `item`, now the top row, has been seen, if this is the
    /// Notifications page (all types) and it's showing: that moves the
    /// server's read marker, which the unread count at startup comes from.
    fn seen(&self, item: &Value) {
        if matches!(&*self.source.borrow(), Source::Notifications(q) if q.is_empty())
            && self.app.on_notifications_page()
        {
            self.app.notifications_seen(item["id"].str());
        }
    }

    pub fn remove_status(&self, id: &str) {
        self.pending.borrow_mut().retain(|p| p["id"].str() != id);
        self.rows.borrow_mut().retain(|(ids, row)| {
            if ids.iter().any(|i| i == id) {
                self.list.remove(row);
                false
            } else {
                true
            }
        });
        let rows = self.rows.borrow();
        self.groups
            .borrow_mut()
            .retain(|_, (row, _)| rows.iter().any(|(_, r)| r == row));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_click_for_navigation_rows_only() {
        assert!(Source::Tags("/api/v1/trends/tags".into()).single_click());
        assert!(Source::Links.single_click());
        assert!(!Source::statuses("/api/v1/trends/statuses", &[]).single_click());
        assert!(!Source::Accounts("/api/v1/mutes".into()).single_click());
    }

    #[test]
    fn own_posts_go_where_the_server_lists_them() {
        let me = "7";
        let post = |vis: &str| Status {
            id: "1".into(),
            visibility: vis.into(),
            ..Default::default()
        };
        let public = post("public");
        let unlisted = post("unlisted");
        let direct = post("direct");
        let reply_to_other = Status {
            in_reply_to_id: Some("5".into()),
            in_reply_to_account_id: Some("9".into()),
            ..post("public")
        };
        let reply_to_self = Status {
            in_reply_to_id: Some("5".into()),
            in_reply_to_account_id: Some(me.into()),
            ..post("public")
        };
        let with_media = Status {
            media: vec![Default::default()],
            ..post("public")
        };
        let tagged = Status {
            tags: vec!["rust".into()],
            ..post("public")
        };

        let home = Source::statuses("/api/v1/timelines/home", &[]);
        assert!(home.shows_own_post(&public, me));
        assert!(home.shows_own_post(&reply_to_other, me));
        assert!(home.shows_own_post(&post("private"), me));
        assert!(!home.shows_own_post(&direct, me));

        let p = "/api/v1/accounts/7/statuses";
        let posts = Source::statuses(p, &[("exclude_replies", "true")]);
        assert!(posts.shows_own_post(&public, me));
        assert!(posts.shows_own_post(&unlisted, me));
        assert!(posts.shows_own_post(&reply_to_self, me));
        assert!(!posts.shows_own_post(&reply_to_other, me));
        assert!(!posts.shows_own_post(&direct, me));
        let all = Source::statuses(p, &[]);
        assert!(all.shows_own_post(&reply_to_other, me));
        let media = Source::statuses(p, &[("only_media", "true")]);
        assert!(media.shows_own_post(&with_media, me));
        assert!(!media.shows_own_post(&public, me));
        let pinned = Source::statuses(p, &[("pinned", "true")]);
        assert!(!pinned.shows_own_post(&public, me));
        let someone_else = Source::statuses("/api/v1/accounts/8/statuses", &[]);
        assert!(!someone_else.shows_own_post(&public, me));

        let local = Source::statuses("/api/v1/timelines/public", &[("local", "true")]);
        assert!(local.shows_own_post(&public, me));
        assert!(!local.shows_own_post(&unlisted, me));
        let remote = Source::statuses("/api/v1/timelines/public", &[("remote", "true")]);
        assert!(!remote.shows_own_post(&public, me));

        let tag = Source::statuses("/api/v1/timelines/tag/Rust", &[]);
        assert!(tag.shows_own_post(&tagged, me));
        assert!(!tag.shows_own_post(&public, me));
        assert!(!tag.shows_own_post(
            &Status {
                visibility: "unlisted".into(),
                ..tagged.clone()
            },
            me
        ));

        assert!(!Source::statuses("/api/v1/bookmarks", &[]).shows_own_post(&public, me));
        assert!(!Source::Conversations.shows_own_post(&direct, me));
    }
}
