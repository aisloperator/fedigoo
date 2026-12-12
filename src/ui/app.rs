//! The main window, navigation, account handling and streaming.

use super::{anchor, compose, fit, frame, login, pages, paging, prefs, timeline::Timeline, zoom};
use crate::api::{self, Api};
use crate::config::Config;
use crate::json::Value;
use crate::model::{self, Status};
use gtk::{gdk, gio, glib, prelude::*};
use soup::prelude::*;
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;

const CSS: &str = include_str!("style.css");

/// One entry on the navigation stack.
struct Page {
    widget: gtk::Widget,
    title: String,
    /// Keeps the page's controller (e.g. its `Timeline`) alive while the
    /// page is shown.
    keep: Option<Rc<dyn Any>>,
    refresh: Option<Rc<dyn Fn()>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Root {
    Home,
    Notifications,
    Mentions,
    Local,
    Federated,
    Explore,
    Search,
    Conversations,
    Bookmarks,
    Favourites,
    Lists,
    FollowedTags,
    FollowRequests,
    Profile,
    Mutes,
    Blocks,
    Filters,
}

const ROOTS: &[(Root, &str, &str)] = &[
    (Root::Home, "Home", "user-home-symbolic"),
    (
        Root::Notifications,
        "Notifications",
        "preferences-system-notifications-symbolic",
    ),
    (Root::Mentions, "Mentions", "fedigoo-mention-symbolic"),
    (
        Root::Conversations,
        "Private mentions",
        "mail-unread-symbolic",
    ),
    (Root::Local, "Local", "network-server-symbolic"),
    (Root::Federated, "Federated", "network-workgroup-symbolic"),
    (Root::Explore, "Explore", "web-browser-symbolic"),
    (Root::Search, "Search", "system-search-symbolic"),
    (Root::Bookmarks, "Bookmarks", "user-bookmarks-symbolic"),
    (Root::Favourites, "Favorites", "starred-symbolic"),
    (Root::Lists, "Lists", "view-list-symbolic"),
    (
        Root::FollowedTags,
        "Followed hashtags",
        "fedigoo-hashtag-symbolic",
    ),
    (Root::FollowRequests, "Follow requests", "list-add-symbolic"),
    (Root::Profile, "My profile", "user-info-symbolic"),
    (
        Root::Mutes,
        "Muted accounts",
        "notifications-disabled-symbolic",
    ),
    (
        Root::Blocks,
        "Blocked accounts",
        "action-unavailable-symbolic",
    ),
    (Root::Filters, "Filters", "fedigoo-filter-symbolic"),
];

pub struct App {
    pub window: gtk::ApplicationWindow,
    pub config: RefCell<Config>,
    api: RefCell<Api>,
    pub me: RefCell<Option<model::Account>>,
    pub max_chars: Cell<usize>,
    pub max_poll_options: Cell<usize>,
    pub max_media: Cell<usize>,
    nav: RefCell<Vec<Page>>,
    /// The sidebar entry whose page is at the bottom of `nav`, if any.
    root: Cell<Option<Root>>,
    stack: gtk::Stack,
    back_btn: gtk::Button,
    compose_btn: gtk::Button,
    refresh_btn: gtk::Button,
    title: gtk::Label,
    subtitle: gtk::Label,
    sidebar: gtk::ListBox,
    notif_badge: gtk::Label,
    /// The unread count on the Notifications icon, for icons-only mode.
    notif_dot: gtk::Label,
    side_labels: Vec<gtk::Label>,
    side_scroll: gtk::ScrolledWindow,
    /// Switches the sidebar between icons with labels and icons only.
    side_toggle: gtk::Button,
    unread: Cell<u32>,
    /// The newest notification id this session has told the server is read
    /// (the `notifications` marker), so it is only ever moved forward.
    read_marker: RefCell<String>,
    /// The current account's avatar: switch, add and log out of accounts.
    account_btn: gtk::MenuButton,
    account_img: gtk::Image,
    /// The main ("hamburger") menu: profile, preferences, help.
    menu_btn: gtk::MenuButton,
    toast: gtk::Revealer,
    toast_label: gtk::Label,
    live: RefCell<Vec<std::rc::Weak<Timeline>>>,
    threads: RefCell<Vec<std::rc::Weak<pages::ThreadView>>>,
    profiles: RefCell<Vec<std::rc::Weak<pages::ProfileView>>>,
    /// Accounts and domains blocked or muted this session.
    hidden: RefCell<model::Hidden>,
    /// Every post widget built, with the (id, acct) of the accounts it
    /// involves, so blocks and mutes can hide them wherever they are shown.
    posts: RefCell<Vec<(glib::WeakRef<gtk::Widget>, Vec<(String, String)>)>>,
    /// Size at which `posts` is next pruned of dead widgets.
    posts_cap: Cell<usize>,
    /// Parts of a post widget about one account (in a combined
    /// notification), hidden by themselves rather than with their row.
    parts: RefCell<Vec<(glib::WeakRef<gtk::Widget>, Vec<(String, String)>)>>,
    stream: RefCell<Option<soup::WebsocketConnection>>,
    /// Labels showing the zoom level (in the main menu), updated on change.
    zoom_labels: RefCell<Vec<glib::WeakRef<gtk::Label>>>,
    /// Bumped on every account switch so stale async work can bail out.
    generation: Cell<u32>,
}

impl App {
    pub fn new(gtk_app: &gtk::Application) -> Rc<App> {
        if let Some(display) = gdk::Display::default() {
            let css = gtk::CssProvider::new();
            css.load_from_string(CSS);
            gtk::style_context_add_provider_for_display(
                &display,
                &css,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }

        let window = gtk::ApplicationWindow::builder()
            .application(gtk_app)
            .title("FediGoo")
            .default_width(1000)
            .default_height(820)
            .icon_name(crate::APP_ID)
            .build();

        let header = gtk::HeaderBar::new();
        let back_btn = gtk::Button::from_icon_name("go-previous-symbolic");
        back_btn.set_tooltip_text(Some("Back (Alt+Left, Backspace)"));
        back_btn.set_visible(false);
        let compose_btn = gtk::Button::from_icon_name("document-edit-symbolic");
        compose_btn.set_tooltip_text(Some("New post (Ctrl+N)"));
        let refresh_btn = gtk::Button::from_icon_name("view-refresh-symbolic");
        refresh_btn.set_tooltip_text(Some("Refresh (F5)"));
        // The current account's avatar, as a menu of accounts.
        let account_img = gtk::Image::new();
        account_img.set_pixel_size(24);
        account_img.add_css_class("avatar");
        let account_btn = gtk::MenuButton::new();
        account_btn.set_child(Some(&account_img));
        account_btn.add_css_class("account-button");
        header.pack_start(&back_btn);
        header.pack_start(&account_btn);
        header.pack_start(&compose_btn);
        header.pack_start(&refresh_btn);

        let title = gtk::Label::new(Some("FediGoo"));
        title.add_css_class("title");
        let subtitle = gtk::Label::new(None);
        subtitle.add_css_class("subtitle");
        subtitle.set_visible(false);
        let tbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
        tbox.set_valign(gtk::Align::Center);
        tbox.append(&title);
        tbox.append(&subtitle);
        header.set_title_widget(Some(&tbox));

        let menu_btn = gtk::MenuButton::new();
        menu_btn.set_icon_name("open-menu-symbolic");
        menu_btn.set_tooltip_text(Some("Main menu"));
        header.pack_end(&menu_btn);
        // The header bar is the title bar only where the app should draw its
        // own (see `frame`); elsewhere it's a toolbar under the window
        // manager's title bar, without window buttons.
        let client_side = gdk::Display::default().is_some_and(|d| frame::client_side(&d));
        if client_side {
            window.set_titlebar(Some(&header));
        } else {
            header.set_show_title_buttons(false);
        }

        let sidebar = gtk::ListBox::new();
        sidebar.add_css_class("navigation-sidebar");
        // GTK's own selection follows keyboard focus, so the highlight is
        // managed by `sync_sidebar_selection` instead; rows still activate.
        sidebar.set_selection_mode(gtk::SelectionMode::None);
        // The unread count shows after the label, or, in icons-only mode,
        // as a small bubble on the icon's corner.
        let notif_badge = gtk::Label::new(None);
        notif_badge.add_css_class("badge");
        notif_badge.set_visible(false);
        let notif_dot = gtk::Label::new(None);
        notif_dot.add_css_class("badge");
        notif_dot.add_css_class("badge-dot");
        notif_dot.set_halign(gtk::Align::End);
        notif_dot.set_valign(gtk::Align::Start);
        notif_dot.set_can_target(false);
        notif_dot.set_visible(false);
        let mut side_labels = Vec::new();
        for (root, label, icon) in ROOTS {
            let b = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            b.set_margin_start(6);
            b.set_margin_end(6);
            b.set_margin_top(4);
            b.set_margin_bottom(4);
            let img = gtk::Image::from_icon_name(icon);
            if *root == Root::Notifications {
                let o = gtk::Overlay::new();
                img.add_css_class("badge-host");
                o.set_child(Some(&img));
                o.add_overlay(&notif_dot);
                b.append(&o);
            } else {
                b.append(&img);
            }
            let l = gtk::Label::new(Some(label));
            l.set_xalign(0.0);
            l.set_hexpand(true);
            b.append(&l);
            if *root == Root::Notifications {
                b.append(&notif_badge);
            }
            sidebar.append(&b);
            if let Some(row) = sidebar.last_child() {
                row.update_property(&[gtk::accessible::Property::Label(label)]);
            }
            side_labels.push(l);
        }
        let side_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&sidebar)
            .build();
        let side_toggle = gtk::Button::new();
        side_toggle.add_css_class("flat");
        side_toggle.add_css_class("sidebar-toggle");
        let side_col = gtk::Box::new(gtk::Orientation::Vertical, 0);
        side_col.add_css_class("sidebar-column");
        side_col.append(&side_scroll);
        side_col.append(&side_toggle);

        let stack = gtk::Stack::new();
        // The pages zoom (Ctrl++ and so on); the header bar and sidebar don't.
        stack.add_css_class(zoom::ZOOMED);
        stack.set_transition_type(gtk::StackTransitionType::Crossfade);
        stack.set_hexpand(true);
        stack.set_vexpand(true);

        let toast_label = gtk::Label::new(None);
        toast_label.set_wrap(true);
        toast_label.set_max_width_chars(70);
        let toast_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        toast_box.add_css_class("toast");
        toast_box.append(&toast_label);
        let toast = gtk::Revealer::builder()
            .child(&toast_box)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::End)
            .margin_bottom(18)
            .transition_type(gtk::RevealerTransitionType::SlideUp)
            .can_target(false)
            .build();
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&stack));
        overlay.add_overlay(&toast);

        let main = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        main.append(&side_col);
        main.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        main.append(&overlay);
        if client_side {
            window.set_child(Some(&main));
        } else {
            main.set_vexpand(true);
            let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
            column.append(&header);
            column.append(&main);
            window.set_child(Some(&column));
        }

        let app = Rc::new(App {
            window,
            config: RefCell::new(Config::load()),
            api: RefCell::new(Api::new("", None)),
            me: RefCell::new(None),
            max_chars: Cell::new(500),
            max_poll_options: Cell::new(4),
            max_media: Cell::new(4),
            nav: RefCell::new(Vec::new()),
            root: Cell::new(None),
            stack,
            back_btn,
            compose_btn,
            refresh_btn,
            title,
            subtitle,
            sidebar,
            notif_badge,
            notif_dot,
            side_labels,
            side_scroll,
            side_toggle,
            unread: Cell::new(0),
            read_marker: RefCell::default(),
            account_btn,
            account_img,
            menu_btn,
            toast,
            toast_label,
            live: RefCell::new(Vec::new()),
            threads: RefCell::new(Vec::new()),
            profiles: RefCell::new(Vec::new()),
            hidden: RefCell::default(),
            posts: RefCell::new(Vec::new()),
            posts_cap: Cell::new(256),
            parts: RefCell::new(Vec::new()),
            stream: RefCell::new(None),
            zoom_labels: RefCell::new(Vec::new()),
            generation: Cell::new(0),
        });
        app.connect_signals(gtk_app);
        app.apply_sidebar_mode();
        zoom::apply(app.config.borrow().settings.zoom);
        app.rebuild_account_menu();
        app.start();
        app
    }

    fn connect_signals(self: &Rc<Self>, gtk_app: &gtk::Application) {
        // The avatar takes the whole size of a header button, edges included:
        // New post's border box once it's laid out, which is when two frames
        // agree (the first has a provisional size).  `measure` would include
        // its CSS margins, and `height` leaves out its border and padding.
        let a = self.clone();
        let last = Cell::new(0);
        self.account_btn.add_tick_callback(move |_, _| {
            let height = a
                .compose_btn
                .compute_bounds(&a.compose_btn)
                .map_or(0, |b| b.height().round() as i32);
            if height <= 0 || height != last.replace(height) {
                return glib::ControlFlow::Continue;
            }
            a.account_img.set_pixel_size(height);
            glib::ControlFlow::Break
        });
        let a = self.clone();
        self.window.connect_realize(move |w| {
            let Some(surface) = w.surface() else { return };
            // Media thumbnails are limited to about half the window height.
            fit::set_window_height(surface.height());
            // A resize keeps the post at the top of the view.  The surface
            // has its new size here, but the widgets don't yet.
            let b = a.clone();
            surface.connect_width_notify(move |_| b.hold_scroll_position());
            let b = a.clone();
            surface.connect_height_notify(move |s| {
                b.hold_scroll_position();
                fit::set_window_height(s.height());
            });
            surface.connect_layout(|_, _, _| anchor::restore());
        });
        let a = self.clone();
        self.back_btn.connect_clicked(move |_| a.pop());
        let a = self.clone();
        self.compose_btn
            .connect_clicked(move |_| compose::open(&a, compose::Mode::New));
        let a = self.clone();
        self.refresh_btn.connect_clicked(move |_| a.refresh());
        // Paging through posts with PgUp/PgDn, Space and Backspace.  Caught
        // before the focused widget, which would otherwise take them (a list
        // row moves its cursor, for example); see `paging::key_action`.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let a = self.clone();
        keys.connect_key_pressed(move |_, key, _, mods| {
            if paging::handle_key(&a, key, mods) {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        self.window.add_controller(keys);
        // Clicks and taps tell paging that focus no longer came from the
        // keyboard.  A legacy controller sees every event without taking
        // part in gestures.
        let pointer = gtk::EventControllerLegacy::new();
        pointer.set_propagation_phase(gtk::PropagationPhase::Capture);
        pointer.connect_event(|_, ev| {
            if matches!(
                ev.event_type(),
                gdk::EventType::ButtonPress | gdk::EventType::TouchBegin
            ) {
                paging::pointer_pressed();
            }
            glib::Propagation::Proceed
        });
        self.window.add_controller(pointer);
        let a = self.clone();
        self.side_toggle.connect_clicked(move |_| {
            {
                let mut c = a.config.borrow_mut();
                c.settings.compact_sidebar = !c.settings.compact_sidebar;
                c.save();
            }
            a.apply_sidebar_mode();
        });
        let a = self.clone();
        self.sidebar.connect_row_activated(move |_, row| {
            if let Some((root, ..)) = ROOTS.get(row.index() as usize) {
                a.show_root(*root);
            }
        });

        let actions: [(&str, &[&str], Box<dyn Fn(&Rc<App>)>); 5] = [
            (
                "compose",
                &["<Control>n"],
                Box::new(|a| compose::open(a, compose::Mode::New)),
            ),
            ("refresh", &["F5", "<Control>r"], Box::new(|a| a.refresh())),
            ("back", &["<Alt>Left", "Escape"], Box::new(|a| a.pop())),
            (
                "search",
                &["<Control>f"],
                Box::new(|a| a.show_root(Root::Search)),
            ),
            ("quit", &["<Control>q"], Box::new(|a| a.window.close())),
        ];
        for (name, accels, f) in actions {
            let act = gio::SimpleAction::new(name, None);
            let a = self.clone();
            act.connect_activate(move |_, _| f(&a));
            self.window.add_action(&act);
            gtk_app.set_accels_for_action(&format!("win.{name}"), accels);
        }
        // Zoom, as in web browsers.  Ctrl+= is Ctrl++ without Shift on
        // US-style keyboards.
        let zooms: [(&str, &[&str], fn(u32) -> Option<u32>); 3] = [
            (
                "zoom-in",
                &["<Control>plus", "<Control>equal", "<Control>KP_Add"],
                zoom::zoom_in,
            ),
            (
                "zoom-out",
                &["<Control>minus", "<Control>KP_Subtract"],
                zoom::zoom_out,
            ),
            ("zoom-reset", &["<Control>0", "<Control>KP_0"], |l| {
                (l != zoom::DEFAULT).then_some(zoom::DEFAULT)
            }),
        ];
        for (name, accels, step) in zooms {
            let act = gio::SimpleAction::new(name, None);
            let a = self.clone();
            act.connect_activate(move |_, _| {
                let level = a.config.borrow().settings.zoom;
                if let Some(level) = step(level) {
                    a.set_zoom(level);
                }
            });
            self.window.add_action(&act);
            gtk_app.set_accels_for_action(&format!("win.{name}"), accels);
        }
        self.update_zoom_ui();
        let a = self.clone();
        self.window.connect_close_request(move |_| {
            if let Some(ws) = a.stream.borrow_mut().take() {
                ws.close(1000, None);
            }
            glib::Propagation::Proceed
        });
    }

    pub fn api(&self) -> Api {
        self.api.borrow().clone()
    }

    pub fn my_id(&self) -> String {
        self.me
            .borrow()
            .as_ref()
            .map(|m| m.id.clone())
            .unwrap_or_default()
    }

    pub fn generation(&self) -> u32 {
        self.generation.get()
    }

    /// Runs `fut` on the main loop, reporting any error as a toast.
    pub fn spawn(self: &Rc<Self>, fut: impl Future<Output = Result<(), String>> + 'static) {
        let a = self.clone();
        glib::spawn_future_local(async move {
            if let Err(e) = fut.await {
                a.toast(&e);
            }
        });
    }

    pub fn toast(&self, msg: &str) {
        self.toast_label.set_text(msg);
        self.toast.set_reveal_child(true);
        let toast = self.toast.downgrade();
        let label = self.toast_label.downgrade();
        let text = msg.to_string();
        glib::timeout_add_seconds_local_once(4, move || {
            // Only hide if no newer toast replaced this one.
            if let (Some(t), Some(l)) = (toast.upgrade(), label.upgrade())
                && l.text() == text
            {
                t.set_reveal_child(false);
            }
        });
    }

    pub fn open_url(&self, url: &str) {
        gtk::UriLauncher::new(url).launch(Some(&self.window), gio::Cancellable::NONE, |_| {});
    }

    pub fn copy_text(&self, text: &str) {
        self.window.clipboard().set_text(text);
        self.toast("Copied to clipboard");
    }

    // ----- Accounts -----

    fn start(self: &Rc<Self>) {
        let has = self.config.borrow().active_account().is_some();
        if has {
            let idx = self.config.borrow().active;
            self.activate_account(idx);
        } else {
            self.show_welcome();
        }
    }

    fn show_welcome(self: &Rc<Self>) {
        *self.me.borrow_mut() = None;
        self.sidebar.set_sensitive(false);
        self.compose_btn.set_sensitive(false);
        self.refresh_btn.set_sensitive(false);
        let b = gtk::Box::new(gtk::Orientation::Vertical, 18);
        b.set_valign(gtk::Align::Center);
        b.set_halign(gtk::Align::Center);
        let t = gtk::Label::new(None);
        t.set_markup("<span size='xx-large' weight='bold'>Welcome to FediGoo</span>");
        b.append(&t);
        let l = gtk::Label::new(Some(
            "A Mastodon client for the Linux desktop.\nLog in to your instance to get started.",
        ));
        l.set_justify(gtk::Justification::Center);
        l.add_css_class("dim-label");
        b.append(&l);
        let btn = gtk::Button::with_label("Log in…");
        btn.add_css_class("suggested-action");
        btn.add_css_class("pill");
        btn.set_halign(gtk::Align::Center);
        let a = self.clone();
        btn.connect_clicked(move |_| login::open(&a));
        b.append(&btn);
        self.reset_nav();
        self.root.set(None);
        self.push("FediGoo", b, None, None);
    }

    pub fn add_account(self: &Rc<Self>, account: crate::config::Account) {
        let idx = {
            let mut c = self.config.borrow_mut();
            c.accounts
                .retain(|x| !(x.instance == account.instance && x.id == account.id));
            c.accounts.push(account);
            c.active = c.accounts.len() - 1;
            c.save();
            c.active
        };
        self.activate_account(idx);
    }

    pub fn activate_account(self: &Rc<Self>, idx: usize) {
        let Some(acc) = self.config.borrow().accounts.get(idx).cloned() else {
            return;
        };
        {
            let mut c = self.config.borrow_mut();
            c.active = idx;
            c.save();
        }
        self.generation.set(self.generation.get().wrapping_add(1));
        if let Some(ws) = self.stream.borrow_mut().take() {
            ws.close(1000, None);
        }
        *self.api.borrow_mut() = Api::new(&acc.instance, Some(&acc.token));
        *self.me.borrow_mut() = None;
        *self.hidden.borrow_mut() = model::Hidden::default();
        self.set_unread(0);
        self.read_marker.borrow_mut().clear();
        self.sidebar.set_sensitive(true);
        // Until this server says otherwise.
        self.set_live_feed_enabled(Root::Local, true);
        self.set_live_feed_enabled(Root::Federated, true);
        self.compose_btn.set_sensitive(true);
        self.refresh_btn.set_sensitive(true);
        self.window
            .set_title(Some(&format!("FediGoo — {}", acc.full_acct())));
        self.rebuild_account_menu();
        self.show_root(Root::Home);

        let a = self.clone();
        let api = self.api();
        let generation = self.generation();
        self.spawn(async move {
            let v = api.get("/api/v1/accounts/verify_credentials", &[]).await?;
            if a.generation() != generation {
                return Ok(());
            }
            let me = model::Account::from_json(&v);
            {
                // Keep the stored name and avatar fresh for the account menu.
                let mut c = a.config.borrow_mut();
                if let Some(x) = c.accounts.get_mut(idx) {
                    x.display_name = me.name().to_string();
                    x.avatar = me.avatar.clone();
                    x.acct = me.acct.clone();
                }
                c.save();
            }
            *a.me.borrow_mut() = Some(me);
            a.rebuild_account_menu();
            let streaming = a.load_instance_info(&api).await;
            // Before the stream starts counting, so none is counted twice.
            a.load_unread(&api, generation).await;
            if a.config.borrow().settings.stream_updates {
                a.connect_stream(streaming, generation);
            }
            Ok(())
        });
    }

    /// Shows how many notifications arrived since they were last read, here
    /// or in another client: the server's `notifications` marker says where
    /// reading stopped.
    async fn load_unread(&self, api: &Api, generation: u32) {
        let count = self.count_unread(api, generation).await;
        if self.generation() != generation || self.on_notifications_page() {
            return;
        }
        if let Some(n) = count {
            self.set_unread(n);
        }
    }

    async fn count_unread(&self, api: &Api, generation: u32) -> Option<u32> {
        let v = api
            .get("/api/v1/markers", &[("timeline[]", "notifications")])
            .await
            .ok()?;
        if self.generation() != generation {
            return None;
        }
        let Some(last) = v["notifications"]["last_read_id"].nonempty_str() else {
            // No client has recorded reading any, so the server would count
            // every notification ever (#39). Start counting from now on.
            let v = api
                .get("/api/v1/notifications", &[("limit", "1")])
                .await
                .ok()?;
            if self.generation() == generation
                && let Some(newest) = v.arr().first()
            {
                self.notifications_seen(newest["id"].str());
            }
            return Some(0);
        };
        // So that a late page load can't move the marker back.
        if model::id_newer(last, &self.read_marker.borrow()) {
            *self.read_marker.borrow_mut() = last.to_string();
        }
        if let Ok(v) = api.get("/api/v1/notifications/unread_count", &[]).await
            && !v["count"].is_null()
        {
            return Some(v["count"].i64().max(0) as u32);
        }
        // Before Mastodon 4.3 (and elsewhere): count them from the marker.
        let v = api
            .get(
                "/api/v1/notifications",
                &[("since_id", last), ("limit", "40")],
            )
            .await
            .ok()?;
        Some(v.arr().len() as u32)
    }

    /// Whether the Notifications page (all of them, not Mentions) is showing.
    pub fn on_notifications_page(&self) -> bool {
        self.title.text() == "Notifications" && self.nav.borrow().len() == 1
    }

    /// Records that the user has seen notifications up to `id` (the newest
    /// one shown on the Notifications page), moving the server's marker so
    /// the next start, or another client, doesn't count them as new.
    pub fn notifications_seen(&self, id: &str) {
        if !model::id_newer(id, &self.read_marker.borrow()) {
            return;
        }
        *self.read_marker.borrow_mut() = id.to_string();
        let api = self.api();
        let id = id.to_string();
        // Failing only means they show as new next time: not worth a toast.
        glib::spawn_future_local(async move {
            let _ = api
                .post_form("/api/v1/markers", &[("notifications[last_read_id]", &id)])
                .await;
        });
    }

    /// Reads instance limits; returns the streaming base URL.
    async fn load_instance_info(&self, api: &Api) -> String {
        let fallback = format!("wss://{}", api.host);
        let Ok(v) = api.get("/api/v2/instance", &[]).await else {
            return fallback;
        };
        let conf = &v["configuration"];
        let n = conf["statuses"]["max_characters"].i64();
        if n > 0 {
            self.max_chars.set(n as usize);
        }
        let n = conf["polls"]["max_options"].i64();
        if n > 0 {
            self.max_poll_options.set(n as usize);
        }
        let n = conf["statuses"]["max_media_attachments"].i64();
        if n > 0 {
            self.max_media.set(n as usize);
        }
        // Servers may turn off the live feeds ("public", "authenticated" or
        // "disabled"); a logged-in user can't see disabled ones.
        let feeds = &conf["timelines_access"]["live_feeds"];
        self.set_live_feed_enabled(Root::Local, feeds["local"].str() != "disabled");
        self.set_live_feed_enabled(Root::Federated, feeds["remote"].str() != "disabled");
        conf["urls"]["streaming"]
            .nonempty_str()
            .map(str::to_string)
            .unwrap_or(fallback)
    }

    /// Greys out a live feed's sidebar row when the server has turned it off.
    fn set_live_feed_enabled(&self, root: Root, enabled: bool) {
        let Some(i) = ROOTS.iter().position(|(r, ..)| *r == root) else {
            return;
        };
        if let Some(row) = self.sidebar.row_at_index(i as i32) {
            row.set_sensitive(enabled);
        }
        self.update_sidebar_tooltips();
    }

    /// Shows the sidebar with labels, or icons only, as the settings say.
    fn apply_sidebar_mode(&self) {
        let compact = self.config.borrow().settings.compact_sidebar;
        for l in &self.side_labels {
            l.set_visible(!compact);
            if let Some(b) = l.parent() {
                b.set_halign(if compact {
                    gtk::Align::Center
                } else {
                    gtk::Align::Fill
                });
            }
        }
        if compact {
            self.sidebar.add_css_class("compact");
        } else {
            self.sidebar.remove_css_class("compact");
        }
        // With labels hidden the column shrinks to the icons' width.
        self.side_scroll
            .set_width_request(if compact { -1 } else { 200 });
        self.side_toggle.set_icon_name(if compact {
            "go-next-symbolic"
        } else {
            "go-previous-symbolic"
        });
        self.side_toggle.set_tooltip_text(Some(if compact {
            "Show labels"
        } else {
            "Show icons only"
        }));
        self.side_toggle.set_halign(if compact {
            gtk::Align::Center
        } else {
            gtk::Align::End
        });
        self.update_unread_badge();
        self.update_sidebar_tooltips();
    }

    fn set_unread(&self, n: u32) {
        self.unread.set(n);
        self.update_unread_badge();
        self.update_sidebar_tooltips();
    }

    fn update_unread_badge(&self) {
        let n = self.unread.get();
        let compact = self.config.borrow().settings.compact_sidebar;
        let text = if n > 99 {
            "99+".to_string()
        } else {
            n.to_string()
        };
        self.notif_badge.set_text(&text);
        self.notif_dot.set_text(&text);
        self.notif_badge.set_visible(n > 0 && !compact);
        self.notif_dot.set_visible(n > 0 && compact);
    }

    /// Row tooltips: the label in icons-only mode, plus why a row is greyed out.
    fn update_sidebar_tooltips(&self) {
        let compact = self.config.borrow().settings.compact_sidebar;
        for (i, (root, label, _)) in ROOTS.iter().enumerate() {
            let Some(row) = self.sidebar.row_at_index(i as i32) else {
                continue;
            };
            let off = matches!(root, Root::Local | Root::Federated) && !row.is_sensitive();
            let unread = self.unread.get();
            let tip = if off && compact {
                Some(format!("{label}: this server has turned off this feed"))
            } else if off {
                Some("This server has turned off this feed".to_string())
            } else if compact && *root == Root::Notifications && unread > 0 {
                Some(format!("{label} ({unread} new)"))
            } else if compact {
                Some(label.to_string())
            } else {
                None
            };
            row.set_tooltip_text(tip.as_deref());
        }
    }

    pub fn log_out(self: &Rc<Self>) {
        let (acc, app) = {
            let c = self.config.borrow();
            let Some(acc) = c.active_account().cloned() else {
                return;
            };
            let app = c.app_for(&acc.instance).cloned();
            (acc, app)
        };
        // Revoke the token on the server; best effort.
        if let Some(reg) = app {
            let api = Api::new(&acc.instance, None);
            let token = acc.token.clone();
            glib::spawn_future_local(async move {
                let _ = api
                    .post_form(
                        "/oauth/revoke",
                        &[
                            ("client_id", &reg.client_id),
                            ("client_secret", &reg.client_secret),
                            ("token", &token),
                        ],
                    )
                    .await;
            });
        }
        let next = {
            let mut c = self.config.borrow_mut();
            c.accounts
                .retain(|x| !(x.instance == acc.instance && x.id == acc.id));
            c.active = 0;
            c.save();
            (!c.accounts.is_empty()).then_some(0)
        };
        self.generation.set(self.generation.get().wrapping_add(1));
        if let Some(ws) = self.stream.borrow_mut().take() {
            ws.close(1000, None);
        }
        self.window.set_title(Some("FediGoo"));
        match next {
            Some(i) => self.activate_account(i),
            None => {
                self.rebuild_account_menu();
                self.show_welcome();
            }
        }
        self.toast(&format!("Logged out of {}", acc.full_acct()));
    }

    /// Rebuilds the account menu (on the avatar button) and the main menu,
    /// after accounts change.
    pub fn rebuild_account_menu(self: &Rc<Self>) {
        let (accounts, active) = {
            let c = self.config.borrow();
            (c.accounts.clone(), c.active)
        };
        let current = accounts.get(active);

        // The avatar button shows the current account.
        match current {
            Some(acc) if !acc.avatar.is_empty() => {
                self.account_img.set_icon_name(None);
                api::load_image(&self.account_img, &acc.avatar);
            }
            _ => self
                .account_img
                .set_icon_name(Some("avatar-default-symbolic")),
        }
        self.account_btn.set_tooltip_text(Some(&match current {
            Some(acc) => format!("Accounts (current: @{})", acc.full_acct()),
            None => "Accounts".to_string(),
        }));

        // Accounts: one row each, then add and log out.
        let (pop, b) = menu_popover();
        for (i, acc) in accounts.iter().enumerate() {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let img = gtk::Image::new();
            img.set_pixel_size(28);
            img.add_css_class("avatar");
            api::load_image(&img, &acc.avatar);
            row.append(&img);
            let l = gtk::Label::new(None);
            let name = if acc.display_name.is_empty() {
                &acc.acct
            } else {
                &acc.display_name
            };
            l.set_markup(&format!(
                "{}\n<small>{}</small>",
                glib::markup_escape_text(name),
                glib::markup_escape_text(&acc.full_acct())
            ));
            l.set_xalign(0.0);
            l.set_hexpand(true);
            row.append(&l);
            if i == active {
                row.append(&gtk::Image::from_icon_name("object-select-symbolic"));
            }
            let btn = gtk::Button::builder().child(&row).build();
            btn.add_css_class("flat");
            let a = self.clone();
            btn.connect_clicked(glib::clone!(
                #[weak]
                pop,
                move |_| {
                    pop.popdown();
                    a.activate_account(i);
                }
            ));
            b.append(&btn);
        }
        if !accounts.is_empty() {
            b.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        }
        self.menu_item(&pop, &b, "Add account…", Box::new(login::open));
        if !accounts.is_empty() {
            self.menu_item(
                &pop,
                &b,
                "Log out of this account",
                Box::new(|a| {
                    let a = a.clone();
                    let dlg = gtk::AlertDialog::builder()
                        .message("Log out?")
                        .detail("The access token for this account will be revoked.")
                        .buttons(["Cancel", "Log out"])
                        .cancel_button(0)
                        .default_button(1)
                        .build();
                    let win = a.window.clone();
                    glib::spawn_future_local(async move {
                        if dlg.choose_future(Some(&win)).await == Ok(1) {
                            a.log_out();
                        }
                    });
                }),
            );
        }
        self.account_btn.set_popover(Some(&pop));

        // The main menu.
        let (pop, b) = menu_popover();
        if !accounts.is_empty() {
            self.menu_item(&pop, &b, "Edit profile…", Box::new(pages::edit_profile));
        }
        self.menu_item(&pop, &b, "Preferences…", Box::new(prefs::open));
        self.add_zoom_submenu(&pop, &b);
        self.menu_item(
            &pop,
            &b,
            "Keyboard shortcuts",
            Box::new(|a| {
                a.toast("Ctrl+N new post · F5 refresh · Alt+Left/Esc back · Ctrl+F search · Ctrl+Enter send · Ctrl++/Ctrl+−/Ctrl+0 zoom · Ctrl+Q quit")
            }),
        );
        self.menu_item(
            &pop,
            &b,
            "About FediGoo",
            Box::new(|a| {
                gtk::AboutDialog::builder()
                    .program_name("FediGoo")
                    .version(env!("CARGO_PKG_VERSION"))
                    // Credits and license are stated on the main page and also
                    // in the standard fields (which add Credits/License tabs).
                    .comments(
                        "A Mastodon client for the Linux desktop.\n\n\
                         Built with Rust and GTK 4.\n\n\
                         Created by AI Sloperator with Claude Code.\n\n\
                         No license is given.",
                    )
                    .logo_icon_name(crate::APP_ID)
                    .authors(["AI Sloperator"])
                    .license_type(gtk::License::Custom)
                    .license("No license is given.")
                    .website("https://www.aisloperator.com/")
                    .website_label("www.aisloperator.com")
                    .transient_for(&a.window)
                    .modal(true)
                    .build()
                    .present();
            }),
        );
        self.menu_btn.set_popover(Some(&pop));
    }

    /// Zooms the view to `level` (one of `zoom::LEVELS`) and remembers it.
    pub fn set_zoom(&self, level: u32) {
        {
            let mut c = self.config.borrow_mut();
            c.settings.zoom = level;
            c.save();
        }
        // Keep the post at the top of the view in place, as for a resize:
        // every post rewraps at the new size.
        self.hold_scroll_position();
        zoom::apply(level);
        self.update_zoom_ui();
        self.toast(&format!("Zoom {level}%"));
    }

    /// Enables the zoom actions that can go somewhere, and updates the
    /// level shown in the menu.
    fn update_zoom_ui(&self) {
        let level = self.config.borrow().settings.zoom;
        for (name, enabled) in [
            ("zoom-in", zoom::zoom_in(level).is_some()),
            ("zoom-out", zoom::zoom_out(level).is_some()),
            ("zoom-reset", level != zoom::DEFAULT),
        ] {
            if let Some(act) = self
                .window
                .lookup_action(name)
                .and_downcast::<gio::SimpleAction>()
            {
                act.set_enabled(enabled);
            }
        }
        self.zoom_labels.borrow_mut().retain(|w| match w.upgrade() {
            Some(l) => {
                l.set_text(&format!("{level}%"));
                true
            }
            None => false,
        });
    }

    /// Adds "Zoom ›" to the main menu `b`, opening a submenu (Zoom in, Zoom
    /// out, Actual size) that slides in within `pop`.  The submenu's items
    /// keep the menu open, so the effect can be seen and repeated.
    fn add_zoom_submenu(&self, pop: &gtk::Popover, b: &gtk::Box) {
        let level_label = || {
            let l = gtk::Label::new(Some(&format!("{}%", self.config.borrow().settings.zoom)));
            l.add_css_class("dim-label");
            self.zoom_labels.borrow_mut().push(l.downgrade());
            l
        };
        let stack = gtk::Stack::new();
        stack.set_transition_type(gtk::StackTransitionType::SlideLeftRight);
        stack.set_vhomogeneous(false);
        stack.set_hhomogeneous(false);
        stack.set_interpolate_size(true);

        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let l = gtk::Label::new(Some("Zoom"));
        l.set_xalign(0.0);
        l.set_hexpand(true);
        row.append(&l);
        row.append(&level_label());
        row.append(&gtk::Image::from_icon_name("go-next-symbolic"));
        let open = gtk::Button::builder().child(&row).build();
        open.add_css_class("flat");
        // The padding of the plain items (labels only), to line up with them.
        open.add_css_class("text-button");
        open.set_tooltip_text(Some("Zoom in, zoom out or reset"));
        open.connect_clicked(glib::clone!(
            #[weak]
            stack,
            move |_| stack.set_visible_child_name("zoom")
        ));
        b.append(&open);

        let sub = gtk::Box::new(gtk::Orientation::Vertical, 2);
        sub.set_margin_top(6);
        sub.set_margin_bottom(6);
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        head.append(&gtk::Image::from_icon_name("go-previous-symbolic"));
        let l = gtk::Label::new(None);
        l.set_markup("<b>Zoom</b>");
        l.set_xalign(0.0);
        l.set_hexpand(true);
        head.append(&l);
        head.append(&level_label());
        let back = gtk::Button::builder().child(&head).build();
        back.add_css_class("flat");
        // The padding of the plain items (labels only), to line up with them.
        back.add_css_class("text-button");
        back.set_tooltip_text(Some("Back to the menu"));
        back.connect_clicked(glib::clone!(
            #[weak]
            stack,
            move |_| stack.set_visible_child_name("main")
        ));
        sub.append(&back);
        sub.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        for (label, keys, action) in [
            ("Zoom in", "Ctrl++", "win.zoom-in"),
            ("Zoom out", "Ctrl+−", "win.zoom-out"),
            ("Actual size (100%)", "Ctrl+0", "win.zoom-reset"),
        ] {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 16);
            let l = gtk::Label::new(Some(label));
            l.set_xalign(0.0);
            l.set_hexpand(true);
            row.append(&l);
            let k = gtk::Label::new(Some(keys));
            k.add_css_class("dim-label");
            row.append(&k);
            let btn = gtk::Button::builder().child(&row).build();
            btn.add_css_class("flat");
            btn.set_action_name(Some(action));
            btn.add_css_class("text-button");
            sub.append(&btn);
        }

        pop.set_child(None::<&gtk::Widget>);
        stack.add_named(b, Some("main"));
        stack.add_named(&sub, Some("zoom"));
        pop.set_child(Some(&stack));
        // Open on the main menu again next time.
        pop.connect_closed(glib::clone!(
            #[weak]
            stack,
            move |_| {
                stack.set_transition_type(gtk::StackTransitionType::None);
                stack.set_visible_child_name("main");
                stack.set_transition_type(gtk::StackTransitionType::SlideLeftRight);
            }
        ));
    }

    /// Adds a plain menu entry to `b`, in `pop`: it closes the menu, then runs `f`.
    fn menu_item(
        self: &Rc<Self>,
        pop: &gtk::Popover,
        b: &gtk::Box,
        label: &str,
        f: Box<dyn Fn(&Rc<App>)>,
    ) {
        let btn = gtk::Button::with_label(label);
        btn.add_css_class("flat");
        if let Some(l) = btn.child().and_downcast::<gtk::Label>() {
            l.set_xalign(0.0);
        }
        let a = self.clone();
        btn.connect_clicked(glib::clone!(
            #[weak]
            pop,
            move |_| {
                pop.popdown();
                f(&a);
            }
        ));
        b.append(&btn);
    }

    // ----- Navigation -----

    fn reset_nav(&self) {
        for p in self.nav.borrow_mut().drain(..) {
            self.stack.remove(&p.widget);
        }
    }

    /// Pushes a page.  `keep` is held for as long as the page exists.
    pub fn push(
        &self,
        title: &str,
        widget: impl IsA<gtk::Widget>,
        keep: Option<Rc<dyn Any>>,
        refresh: Option<Rc<dyn Fn()>>,
    ) {
        let widget = widget.upcast::<gtk::Widget>();
        self.stack.add_child(&widget);
        self.stack.set_visible_child(&widget);
        self.nav.borrow_mut().push(Page {
            widget,
            title: title.to_string(),
            keep,
            refresh,
        });
        self.update_header();
    }

    pub fn push_timeline(&self, title: &str, tl: Rc<Timeline>) {
        let t = tl.clone();
        self.push_timeline_with_refresh(title, tl, Rc::new(move || t.reload()));
    }

    /// Pushes a timeline page whose Reload does more than reload the
    /// timeline (e.g. a profile's header too).
    pub fn push_timeline_with_refresh(&self, title: &str, tl: Rc<Timeline>, refresh: Rc<dyn Fn()>) {
        self.live.borrow_mut().retain(|w| w.strong_count() > 0);
        self.live.borrow_mut().push(Rc::downgrade(&tl));
        let w = tl.widget();
        self.push(title, w, Some(tl), Some(refresh));
    }

    /// Changes the title of the page showing `widget`, if it's still open.
    pub fn retitle_page(&self, widget: gtk::Widget, title: &str) {
        let mut nav = self.nav.borrow_mut();
        let Some(p) = nav.iter_mut().find(|p| p.widget == widget) else {
            return;
        };
        p.title = title.to_string();
        drop(nav);
        self.update_header();
    }

    /// Whether there's a page to go back to (the Back button is showing).
    pub fn can_go_back(&self) -> bool {
        self.nav.borrow().len() > 1
    }

    pub fn pop(&self) {
        let removed = {
            let mut nav = self.nav.borrow_mut();
            if nav.len() <= 1 {
                return;
            }
            nav.pop()
        };
        if let Some(p) = removed {
            if let Some(top) = self.nav.borrow().last() {
                self.stack.set_visible_child(&top.widget);
                // It may have been hidden through a window resize; its widgets
                // get the new size with the next layout.
                anchor::capture(&top.widget);
            }
            self.stack.remove(&p.widget);
        }
        self.update_header();
    }

    fn update_header(&self) {
        let nav = self.nav.borrow();
        self.back_btn.set_visible(nav.len() > 1);
        if let Some(p) = nav.last() {
            self.title.set_text(&p.title);
            self.refresh_btn.set_sensitive(p.refresh.is_some());
        }
        let acc = self.config.borrow().active_account().map(|a| a.full_acct());
        self.subtitle.set_visible(acc.is_some());
        self.subtitle.set_text(&acc.unwrap_or_default());
        drop(nav);
        self.sync_sidebar_selection();
    }

    /// Highlights the sidebar entry only while its own page is showing, not
    /// while a thread, profile or other page is pushed on top of it.
    fn sync_sidebar_selection(&self) {
        let showing_root = self.nav.borrow().len() <= 1;
        let current = self
            .root
            .get()
            .filter(|_| showing_root)
            .and_then(|root| ROOTS.iter().position(|(r, ..)| *r == root));
        // The theme's :selected style, without GTK's focus-driven selection.
        for i in 0..ROOTS.len() {
            let Some(row) = self.sidebar.row_at_index(i as i32) else {
                continue;
            };
            let on = current == Some(i);
            if on {
                row.set_state_flags(gtk::StateFlags::SELECTED, false);
            } else {
                row.unset_state_flags(gtk::StateFlags::SELECTED);
            }
            row.update_state(&[gtk::accessible::State::Selected(Some(on))]);
        }
    }

    /// The page on top of the navigation stack and the controller it keeps.
    fn hold_scroll_position(&self) {
        if let Some((page, _)) = self.current_page() {
            anchor::capture(&page);
        }
    }

    pub(super) fn current_page(&self) -> Option<(gtk::Widget, Option<Rc<dyn Any>>)> {
        self.nav
            .borrow()
            .last()
            .map(|p| (p.widget.clone(), p.keep.clone()))
    }

    pub fn refresh(&self) {
        let r = self.nav.borrow().last().and_then(|p| p.refresh.clone());
        if let Some(r) = r {
            r();
        }
    }

    pub fn show_root(self: &Rc<Self>, root: Root) {
        self.root.set(Some(root));
        self.reset_nav();
        // Highlight it now: some root pages (My profile) are pushed later.
        self.sync_sidebar_selection();
        if root == Root::Notifications {
            self.set_unread(0);
        }
        let title = ROOTS
            .iter()
            .find(|(r, ..)| *r == root)
            .map(|r| r.1)
            .unwrap_or("");
        pages::root_page(self, root, title);
    }

    // ----- Link routing -----

    /// Handles a click on a link inside post or profile text.  Mentions and
    /// hashtags open inside the app (hashtags from `html::to_markup` always
    /// on the user's server); other links open in the browser, except
    /// links to posts/profiles on other instances, which are resolved first.
    pub fn activate_link(self: &Rc<Self>, uri: &str, status: Option<&Status>) {
        if let Some(tag) = crate::html::hashtag_link(uri) {
            pages::open_hashtag(self, tag);
            return;
        }
        if let Some(st) = status {
            if let Some(m) = st.mentions.iter().find(|m| m.url == uri) {
                pages::open_profile_id(self, &m.id);
                return;
            }
            if let Some(tag) = hashtag_from_url(uri)
                && st.tags.iter().any(|t| t.eq_ignore_ascii_case(&tag))
            {
                pages::open_hashtag(self, &tag);
                return;
            }
        }
        if let Some(tag) = hashtag_from_url(uri) {
            pages::open_hashtag(self, &tag);
            return;
        }
        let Ok(parsed) = glib::Uri::parse(uri, glib::UriFlags::NONE) else {
            self.open_url(uri);
            return;
        };
        let path = parsed.path().to_string();
        let looks_fedi =
            path.starts_with("/@") || path.starts_with("/users/") || path.contains("/statuses/");
        if !looks_fedi {
            self.open_url(uri);
            return;
        }
        let a = self.clone();
        let api = self.api();
        let uri = uri.to_string();
        glib::spawn_future_local(async move {
            let res = api
                .get(
                    "/api/v2/search",
                    &[("q", &uri), ("resolve", "true"), ("limit", "1")],
                )
                .await
                .unwrap_or(Value::Null);
            if let Some(s) = res["statuses"].arr().first() {
                pages::open_thread(&a, &Status::from_json(s));
            } else if let Some(acc) = res["accounts"].arr().first() {
                pages::open_profile(&a, model::Account::from_json(acc));
            } else {
                a.open_url(&uri);
            }
        });
    }

    // ----- Live updates -----

    fn connect_stream(self: &Rc<Self>, base: String, generation: u32) {
        let api = self.api();
        let Some(token) = api.token.clone() else {
            return;
        };
        let base = base.trim_end_matches('/').to_string();
        let url = format!("{base}/api/v1/streaming?stream=user");
        let Ok(msg) = soup::Message::new("GET", &url) else {
            return;
        };
        if let Some(h) = msg.request_headers() {
            h.append("Authorization", &format!("Bearer {token}"));
        }
        let a = self.clone();
        glib::spawn_future_local(async move {
            let res = api::session()
                .websocket_connect_async_future(&msg, None, &[], glib::Priority::DEFAULT)
                .await;
            if a.generation() != generation {
                if let Ok(ws) = res {
                    ws.close(1000, None);
                }
                return;
            }
            let ws = match res {
                Ok(ws) => ws,
                Err(e) => {
                    eprintln!("fedigoo: streaming unavailable: {e}");
                    a.reconnect_later(base, generation);
                    return;
                }
            };
            ws.set_keepalive_interval(30);
            let a2 = a.clone();
            ws.connect_message(move |_, _kind, bytes| {
                if let Ok(v) = Value::parse(&String::from_utf8_lossy(bytes)) {
                    a2.on_stream_event(&v);
                }
            });
            let a3 = a.clone();
            let base2 = base.clone();
            ws.connect_closed(move |_| {
                if a3.generation() == generation {
                    a3.stream.borrow_mut().take();
                    a3.reconnect_later(base2.clone(), generation);
                }
            });
            *a.stream.borrow_mut() = Some(ws);
        });
    }

    fn reconnect_later(self: &Rc<Self>, base: String, generation: u32) {
        let a = self.clone();
        glib::timeout_add_seconds_local_once(20, move || {
            if a.generation() == generation && a.config.borrow().settings.stream_updates {
                a.connect_stream(base, generation);
            }
        });
    }

    pub fn stop_stream(&self) {
        if let Some(ws) = self.stream.borrow_mut().take() {
            ws.close(1000, None);
        }
    }

    pub fn restart_stream(self: &Rc<Self>) {
        self.generation.set(self.generation.get().wrapping_add(1));
        self.stop_stream();
        if self.config.borrow().settings.stream_updates {
            let a = self.clone();
            let api = self.api();
            let generation = self.generation();
            glib::spawn_future_local(async move {
                let base = a.load_instance_info(&api).await;
                a.connect_stream(base, generation);
            });
        }
    }

    pub fn register_profile(&self, view: &Rc<pages::ProfileView>) {
        let mut profiles = self.profiles.borrow_mut();
        profiles.retain(|w| w.strong_count() > 0);
        profiles.push(Rc::downgrade(view));
    }

    /// Called with the server's copy of the user's account after they
    /// changed their profile (`update_credentials`), while account
    /// `generation` was active: everything showing it updates without a
    /// manual refresh (#43).
    pub fn profile_saved(self: &Rc<Self>, v: &Value, generation: u32) {
        if self.generation() != generation {
            return;
        }
        let me = model::Account::from_json(v);
        {
            // The account menu shows the stored name and avatar.
            let mut c = self.config.borrow_mut();
            let active = c.active;
            if let Some(x) = c.accounts.get_mut(active).filter(|x| x.id == me.id) {
                x.display_name = me.name().to_string();
                x.avatar = me.avatar.clone();
                x.acct = me.acct.clone();
                c.save();
            }
        }
        self.rebuild_account_menu();
        let profiles: Vec<_> = self
            .profiles
            .borrow()
            .iter()
            .filter_map(|w| w.upgrade())
            .filter(|p| p.shows(&me.id))
            .collect();
        *self.me.borrow_mut() = Some(me.clone());
        // Its posts show the name and avatar too.
        for p in profiles {
            p.show(&me);
            p.reload_posts();
        }
    }

    pub fn register_thread(&self, view: &Rc<pages::ThreadView>) {
        let mut threads = self.threads.borrow_mut();
        threads.retain(|w| w.strong_count() > 0);
        threads.push(Rc::downgrade(view));
    }

    /// Called with the server's copy of a post the user just published or
    /// edited, so open views show it without a manual refresh.
    pub fn status_posted(&self, v: &Value) {
        let st = Status::from_json(v);
        // Edits: update the post wherever a timeline shows it. New posts:
        // add them to the timelines that list them (#44). The author is the
        // user.
        let me = st.account.id.clone();
        for tl in self.live_timelines() {
            if st.edited_at.is_some() {
                tl.on_stream("status.update", v);
            } else {
                tl.own_post(v, &me);
            }
        }
        // Replies and edits: reload any open thread they belong to.
        let threads: Vec<_> = self
            .threads
            .borrow()
            .iter()
            .filter_map(|w| w.upgrade())
            .collect();
        for t in threads {
            let parent_shown = st.in_reply_to_id.as_deref().is_some_and(|p| t.shows(p));
            if parent_shown || t.shows(&st.id) {
                t.reload_and_show(&st.id);
            }
        }
    }

    /// Registers a post widget and the accounts it involves (see
    /// `model::status_accounts`), hiding it at once if one is blocked or
    /// muted.
    pub fn track_post(&self, w: &gtk::Widget, who: Vec<(String, String)>) {
        if self.hidden.borrow().hides_any(&who) {
            set_post_hidden(w, true);
        }
        let mut posts = self.posts.borrow_mut();
        if posts.len() >= self.posts_cap.get() {
            posts.retain(|(w, _)| w.upgrade().is_some());
            self.posts_cap.set((posts.len() * 2).max(256));
        }
        posts.push((w.downgrade(), who));
    }

    /// Registers part of a post widget about one account (`who`), such as
    /// one liker's line in a combined notification: blocking or muting them
    /// hides just this part, not the whole row.
    pub fn track_part(&self, w: &gtk::Widget, who: Vec<(String, String)>) {
        if self.hidden.borrow().hides_any(&who) {
            w.set_visible(false);
        }
        let mut parts = self.parts.borrow_mut();
        if parts.len() % 256 == 255 {
            parts.retain(|(w, _)| w.upgrade().is_some());
        }
        parts.push((w.downgrade(), who));
    }

    /// Whether any of these accounts is blocked or muted.
    pub fn hides_any(&self, who: &[(String, String)]) -> bool {
        self.hidden.borrow().hides_any(who)
    }

    /// The newest notification the user has seen, as far as this app knows
    /// (the server's marker, or newer), or "" if not known yet.
    pub fn notifications_read_marker(&self) -> String {
        self.read_marker.borrow().clone()
    }

    /// Updates the blocked/muted set (after the server has accepted the
    /// change) and hides or re-shows posts in every open view to match.
    pub fn change_hidden(&self, f: impl FnOnce(&mut model::Hidden)) {
        f(&mut self.hidden.borrow_mut());
        let hidden = self.hidden.borrow();
        for (w, who) in self.posts.borrow().iter() {
            if let Some(w) = w.upgrade() {
                set_post_hidden(&w, hidden.hides_any(who));
            }
        }
        for (w, who) in self.parts.borrow().iter() {
            if let Some(w) = w.upgrade() {
                w.set_visible(!hidden.hides_any(who));
            }
        }
    }

    fn live_timelines(&self) -> Vec<Rc<Timeline>> {
        self.live
            .borrow()
            .iter()
            .filter_map(|w| w.upgrade())
            .collect()
    }

    fn on_stream_event(&self, v: &Value) {
        let event = v["event"].str();
        let payload = v["payload"].str();
        match event {
            "update" | "notification" | "status.update" => {
                let Ok(item) = Value::parse(payload) else {
                    return;
                };
                for tl in self.live_timelines() {
                    tl.on_stream(event, &item);
                }
                if event == "notification" && !self.on_notifications_page() {
                    self.set_unread(self.unread.get() + 1);
                }
            }
            "delete" => {
                for tl in self.live_timelines() {
                    tl.remove_status(payload);
                }
            }
            _ => {}
        }
    }
}

/// Hides or shows a post: its whole list row if it's in one (so no empty
/// row is left behind), else the widget itself until it's put in a row.
pub(super) fn set_post_hidden(w: &gtk::Widget, hide: bool) {
    if let Some(row) = w.ancestor(gtk::ListBoxRow::static_type()) {
        row.set_visible(!hide);
        return;
    }
    w.set_visible(!hide);
    if hide {
        w.connect_notify_local(Some("parent"), |w, _| {
            if !w.is_visible()
                && let Some(row) = w.parent().and_downcast::<gtk::ListBoxRow>()
            {
                row.set_visible(false);
                w.set_visible(true);
            }
        });
    }
}

fn hashtag_from_url(uri: &str) -> Option<String> {
    let (_, rest) = uri.split_once("/tags/")?;
    let tag = rest.split(['/', '?', '#']).next()?;
    let tag = glib::Uri::unescape_string(tag, None)
        .map(|s| s.to_string())
        .unwrap_or_else(|| tag.to_string());
    (!tag.is_empty()).then_some(tag)
}

/// An empty menu: a popover around a column of entries.
fn menu_popover() -> (gtk::Popover, gtk::Box) {
    let pop = gtk::Popover::new();
    let b = gtk::Box::new(gtk::Orientation::Vertical, 2);
    b.set_margin_top(6);
    b.set_margin_bottom(6);
    pop.set_child(Some(&b));
    (pop, b)
}
