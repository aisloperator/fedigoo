//! Widgets for a single post, a notification and a conversation.

use super::{app::App, compose, media, pages};
use crate::api;
use crate::html;
use crate::json::{Value, obj};
use crate::model::{self, Account, Notification, Poll, Status};
use crate::util;
use gtk::{gdk, gio, glib, pango, prelude::*};
use std::cell::RefCell;
use std::rc::Rc;

pub fn avatar(url: &str, size: i32) -> gtk::Image {
    let img = gtk::Image::from_icon_name("avatar-default-symbolic");
    // Avatars zoom with the text.
    super::zoom::set_pixel_size(&img, size);
    img.add_css_class("avatar");
    api::load_image(&img, url);
    img
}

pub fn avatar_button(app: &Rc<App>, acc: &Account, size: i32) -> gtk::Button {
    let b = gtk::Button::builder()
        .child(&avatar(&acc.avatar, size))
        .build();
    b.add_css_class("flat");
    b.add_css_class("avatar-button");
    b.set_valign(gtk::Align::Start);
    b.set_tooltip_text(Some(&format!("@{}", acc.acct)));
    // One click opens the profile, so show the same hand as over a link.
    b.set_cursor_from_name(Some("pointer"));
    let a = app.clone();
    let acc = acc.clone();
    b.connect_clicked(move |_| pages::open_profile(&a, acc.clone()));
    b
}

/// A wrapping label for HTML content whose links route through the app.
pub fn rich_label(app: &Rc<App>, html_text: &str, status: Option<&Status>) -> gtk::Label {
    let l = gtk::Label::new(None);
    l.set_markup(&html::to_markup(html_text));
    l.set_wrap(true);
    l.set_wrap_mode(pango::WrapMode::WordChar);
    l.set_xalign(0.0);
    l.set_halign(gtk::Align::Fill);
    l.set_hexpand(true);
    l.set_max_width_chars(70);
    l.set_width_chars(10);
    l.add_css_class("content");
    let a = app.clone();
    let st = status.cloned();
    l.connect_activate_link(move |_, uri| {
        a.activate_link(uri, st.as_ref());
        glib::Propagation::Stop
    });
    no_hashtag_menu(&l);
    l
}

/// Keeps GtkLabel's link menu (Open Link, Copy Link Address) off hashtags,
/// whose targets are ours, not URLs: a right click or the menu keys over one
/// do nothing.  `current_uri` is the link under the pointer, or the focused one.
fn no_hashtag_menu(l: &gtk::Label) {
    let on_hashtag = |l: &gtk::Label| {
        l.current_uri()
            .is_some_and(|u| html::hashtag_link(&u).is_some())
    };
    let press = gtk::EventControllerLegacy::new();
    press.set_propagation_phase(gtk::PropagationPhase::Capture);
    press.connect_event(glib::clone!(
        #[weak]
        l,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, ev| {
            let right = ev
                .downcast_ref::<gdk::ButtonEvent>()
                .is_some_and(|b| b.event_type() == gdk::EventType::ButtonPress && b.button() == 3);
            if right && on_hashtag(&l) {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        }
    ));
    l.add_controller(press);
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(glib::clone!(
        #[weak]
        l,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, key, _, mods| {
            let menu = key == gdk::Key::Menu
                || (key == gdk::Key::F10 && mods.contains(gdk::ModifierType::SHIFT_MASK));
            if menu && on_hashtag(&l) {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        }
    ));
    l.add_controller(keys);
}

fn name_markup(acc: &Account) -> String {
    format!(
        "<b>{}</b>{}",
        glib::markup_escape_text(acc.name()),
        if acc.bot { " <small>🤖</small>" } else { "" }
    )
}

/// A post action: an icon plus an optional count.
struct ActionButton {
    button: gtk::Button,
    icon: gtk::Image,
    count: gtk::Label,
}

fn action_button(icon: &str, tooltip: &str) -> ActionButton {
    let button = gtk::Button::new();
    let bx = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let icon = gtk::Image::from_icon_name(icon);
    bx.append(&icon);
    let count = gtk::Label::new(None);
    bx.append(&count);
    button.set_child(Some(&bx));
    button.add_css_class("flat");
    button.add_css_class("action");
    button.set_tooltip_text(Some(tooltip));
    ActionButton {
        button,
        icon,
        count,
    }
}

impl ActionButton {
    /// Shows the on/off state by shape (icon) as well as colour (CSS class).
    fn set_state(&self, on: bool, icons: (&str, &str), class: &str, tooltips: (&str, &str)) {
        self.icon
            .set_icon_name(Some(if on { icons.1 } else { icons.0 }));
        set_class(&self.button, class, on);
        self.button
            .set_tooltip_text(Some(if on { tooltips.1 } else { tooltips.0 }));
    }
}

struct Actions {
    reply: gtk::Label,
    boost: ActionButton,
    fav: ActionButton,
    bookmark: ActionButton,
}

impl Actions {
    fn update(&self, s: &Status) {
        self.reply.set_text(&count_text(s.replies_count));
        self.boost.count.set_text(&count_text(s.reblogs_count));
        self.fav.count.set_text(&count_text(s.favourites_count));
        self.boost.set_state(
            s.reblogged,
            ("fedigoo-boost-symbolic", "fedigoo-boosted-symbolic"),
            "active-boost",
            ("Boost", "Undo boost"),
        );
        self.fav.set_state(
            s.favourited,
            ("fedigoo-favourite-symbolic", "fedigoo-favourited-symbolic"),
            "active-fav",
            ("Favorite", "Unfavorite"),
        );
        self.bookmark.set_state(
            s.bookmarked,
            ("fedigoo-bookmark-symbolic", "fedigoo-bookmarked-symbolic"),
            "active-bookmark",
            ("Bookmark", "Remove bookmark"),
        );
        let can_boost = matches!(s.visibility.as_str(), "public" | "unlisted");
        self.boost.button.set_sensitive(can_boost || s.reblogged);
    }
}

fn count_text(n: i64) -> String {
    if n > 0 { util::count(n) } else { String::new() }
}

fn set_class(w: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        w.add_css_class(class);
    } else {
        w.remove_css_class(class);
    }
}

/// Builds the widget for a post.  `focused` is used for the main post of a
/// thread view, which shows extra detail.
pub fn build(app: &Rc<App>, status: Status, focused: bool) -> gtk::Widget {
    let outer = gtk::Box::new(gtk::Orientation::Vertical, 4);
    outer.add_css_class("status");
    if focused {
        outer.add_css_class("focused");
    }

    let filtered = match status.filter_match() {
        // A "hide" filter: an empty widget whose list row is hidden.  The
        // main post of a thread was opened on purpose, so it gets a warning.
        Some(model::FilterMatch::Hide(_)) if !focused => {
            let w = outer.upcast::<gtk::Widget>();
            super::app::set_post_hidden(&w, true);
            return w;
        }
        Some(model::FilterMatch::Hide(title) | model::FilterMatch::Warn(title)) => {
            Some(title.clone())
        }
        None => None,
    };
    if let Some(title) = filtered {
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let l = gtk::Label::new(Some(&format!("Filtered: {title}")));
        l.add_css_class("dim-label");
        l.set_hexpand(true);
        l.set_xalign(0.0);
        let show = gtk::Button::with_label("Show anyway");
        show.add_css_class("flat");
        bar.append(&l);
        bar.append(&show);
        outer.append(&bar);
        let unfiltered = status.unfiltered();
        let a = app.clone();
        show.connect_clicked(glib::clone!(
            #[weak]
            outer,
            #[weak]
            bar,
            move |_| {
                outer.remove(&bar);
                outer.append(&build(&a, unfiltered.clone(), focused));
            }
        ));
        app.track_post(outer.upcast_ref(), model::status_accounts(&status));
        return outer.upcast();
    }

    if status.reblog.is_some() {
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        line.add_css_class("boost-line");
        line.append(&gtk::Image::from_icon_name(
            "media-playlist-repeat-symbolic",
        ));
        let who = gtk::Button::new();
        let l = gtk::Label::new(None);
        l.set_markup(&format!("{} boosted", name_markup(&status.account)));
        l.set_ellipsize(pango::EllipsizeMode::End);
        who.set_child(Some(&l));
        who.add_css_class("flat");
        who.add_css_class("link-button");
        who.set_cursor_from_name(Some("pointer"));
        let a = app.clone();
        let acc = status.account.clone();
        who.connect_clicked(move |_| pages::open_profile(&a, acc.clone()));
        line.append(&who);
        let t = gtk::Label::new(Some(&util::relative_time(&status.created_at)));
        t.add_css_class("dim-label");
        t.set_hexpand(true);
        t.set_xalign(1.0);
        line.append(&t);
        outer.append(&line);
    }

    let s = status.shown().clone();
    let state = Rc::new(RefCell::new(s.clone()));

    let hbox = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    hbox.append(&avatar_button(
        app,
        &s.account,
        if focused { 52 } else { 44 },
    ));
    let main = gtk::Box::new(gtk::Orientation::Vertical, 4);
    main.set_hexpand(true);
    hbox.append(&main);
    outer.append(&hbox);

    // Header: name, handle, visibility, time.
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let name = gtk::Label::new(None);
    name.set_markup(&name_markup(&s.account));
    name.set_ellipsize(pango::EllipsizeMode::End);
    name.set_xalign(0.0);
    let acct = gtk::Label::new(Some(&format!("@{}", s.account.acct)));
    acct.add_css_class("dim-label");
    acct.set_ellipsize(pango::EllipsizeMode::End);
    acct.set_xalign(0.0);
    acct.set_hexpand(true);
    let names = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    names.append(&name);
    names.append(&acct);
    names.set_hexpand(true);
    head.append(&names);
    let vis = gtk::Image::from_icon_name(util::visibility_icon(&s.visibility));
    vis.set_tooltip_text(Some(util::visibility_label(&s.visibility)));
    vis.add_css_class("dim-label");
    head.append(&vis);
    if s.edited_at.is_some() {
        let e = gtk::Label::new(Some("✎"));
        e.add_css_class("dim-label");
        e.set_tooltip_text(Some(&format!(
            "Edited {}",
            util::absolute_time(s.edited_at.as_deref().unwrap_or(""))
        )));
        head.append(&e);
    }
    let time = gtk::Button::with_label(&util::relative_time(&s.created_at));
    time.add_css_class("flat");
    time.add_css_class("time");
    time.set_cursor_from_name(Some("pointer"));
    time.set_tooltip_text(Some(&util::absolute_time(&s.created_at)));
    let a = app.clone();
    let s2 = s.clone();
    time.connect_clicked(move |_| pages::open_thread(&a, &s2));
    head.append(&time);
    main.append(&head);

    if let Some(rid) = &s.in_reply_to_account_id {
        let who = if *rid == s.account.id {
            "Continued thread".to_string()
        } else {
            s.mentions
                .iter()
                .find(|m| &m.id == rid)
                .map(|m| format!("Replying to @{}", m.acct))
                .unwrap_or_else(|| "Reply".to_string())
        };
        let l = gtk::Label::new(Some(&format!("↩ {who}")));
        l.add_css_class("dim-label");
        l.add_css_class("caption");
        l.set_xalign(0.0);
        main.append(&l);
    }

    // Body, possibly behind a content warning.
    let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
    if !s.spoiler_text.is_empty() {
        let cw = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        cw.add_css_class("cw");
        let l = gtk::Label::new(Some(&s.spoiler_text));
        l.set_wrap(true);
        l.set_wrap_mode(pango::WrapMode::WordChar);
        l.set_xalign(0.0);
        l.set_hexpand(true);
        let toggle = gtk::ToggleButton::with_label("Show more");
        toggle.set_valign(gtk::Align::Center);
        cw.append(&l);
        cw.append(&toggle);
        main.append(&cw);
        let expand = app.config.borrow().settings.expand_content_warnings || focused;
        body.set_visible(expand);
        toggle.set_active(expand);
        if expand {
            toggle.set_label("Show less");
        }
        toggle.connect_toggled(glib::clone!(
            #[weak]
            body,
            move |t| {
                body.set_visible(t.is_active());
                t.set_label(if t.is_active() {
                    "Show less"
                } else {
                    "Show more"
                });
            }
        ));
    }
    main.append(&body);

    let content = rich_label(app, &s.content_html, Some(&s));
    content.set_selectable(focused);
    if s.content_html.trim().is_empty() {
        content.set_visible(false);
    }
    body.append(&content);
    // A long post seen in a feed or among replies shows only its start.
    if !focused
        && let Some(short) =
            html::abbreviated_markup(&s.content_html, ABBREVIATE_TO, ABBREVIATE_OVER)
    {
        body.append(&abbreviate(&content, &short, &s.content_html));
    }

    if !s.media.is_empty() {
        body.append(&media::grid(app, &s.media, s.sensitive));
    }
    if let Some(poll) = &s.poll {
        body.append(&poll_widget(app, poll.clone()));
    }
    if let (Some(card), true) = (&s.card, s.media.is_empty()) {
        body.append(&card_widget(app, card));
    }

    if focused {
        let mut details = util::absolute_time(&s.created_at);
        if let Some(app_name) = &s.application {
            details.push_str(&format!(" · via {app_name}"));
        }
        if let Some(e) = &s.edited_at {
            details.push_str(&format!(" · edited {}", util::absolute_time(e)));
        }
        let d = gtk::Label::new(Some(&details));
        d.add_css_class("dim-label");
        d.set_xalign(0.0);
        d.set_wrap(true);
        main.append(&d);
        let stats = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        for (label, path) in [
            (format!("{} boosts", s.reblogs_count), "reblogged_by"),
            (format!("{} favorites", s.favourites_count), "favourited_by"),
        ] {
            let b = gtk::Button::with_label(&label);
            b.add_css_class("flat");
            let a = app.clone();
            let id = s.id.clone();
            let title = if path == "reblogged_by" {
                "Boosted by"
            } else {
                "Favorited by"
            };
            b.connect_clicked(move |_| {
                pages::open_accounts(&a, title, &format!("/api/v1/statuses/{id}/{path}"));
            });
            stats.append(&b);
        }
        main.append(&stats);
    }

    // Action bar.
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    bar.add_css_class("actions");
    let reply = action_button("mail-reply-sender-symbolic", "Reply");
    // Icons and tooltips of the toggles are set by Actions::update.
    let boost = action_button("fedigoo-boost-symbolic", "");
    let fav = action_button("fedigoo-favourite-symbolic", "");
    let bookmark = action_button("fedigoo-bookmark-symbolic", "");
    let more = gtk::MenuButton::new();
    more.set_icon_name("view-more-symbolic");
    more.add_css_class("flat");
    more.set_tooltip_text(Some("More"));
    bar.append(&reply.button);
    bar.append(&boost.button);
    bar.append(&fav.button);
    bar.append(&bookmark.button);
    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    bar.append(&spacer);
    bar.append(&more);
    main.append(&bar);

    let actions = Rc::new(Actions {
        reply: reply.count,
        boost,
        fav,
        bookmark,
    });
    actions.update(&s);

    let a = app.clone();
    let st = state.clone();
    reply
        .button
        .connect_clicked(move |_| compose::open(&a, compose::Mode::Reply(st.borrow().clone())));

    let toggle =
        |btn: &gtk::Button, on: fn(&Status) -> bool, yes: &'static str, no: &'static str| {
            let a = app.clone();
            let st = state.clone();
            let acts = actions.clone();
            btn.connect_clicked(move |b| {
                let (id, is_on) = {
                    let s = st.borrow();
                    (s.id.clone(), on(&s))
                };
                let verb = if is_on { no } else { yes };
                let api = a.api();
                let st = st.clone();
                let acts = acts.clone();
                b.set_sensitive(false);
                let b = b.downgrade();
                a.spawn(async move {
                    let res = api
                        .post(&format!("/api/v1/statuses/{id}/{verb}"), Value::Null)
                        .await;
                    if let Some(b) = b.upgrade() {
                        b.set_sensitive(true);
                    }
                    let v = res?;
                    // Boosting returns the wrapper status; we want the original.
                    let v = if v["reblog"].is_null() {
                        v
                    } else {
                        v["reblog"].clone()
                    };
                    let mut updated = Status::from_json(&v);
                    // Some servers return stale counters right after toggling.
                    if verb == "favourite" && !updated.favourited {
                        updated.favourited = true;
                    }
                    *st.borrow_mut() = updated.clone();
                    acts.update(&updated);
                    Ok(())
                });
            });
        };
    toggle(&actions.boost.button, |s| s.reblogged, "reblog", "unreblog");
    toggle(
        &actions.fav.button,
        |s| s.favourited,
        "favourite",
        "unfavourite",
    );
    toggle(
        &actions.bookmark.button,
        |s| s.bookmarked,
        "bookmark",
        "unbookmark",
    );

    more.set_popover(Some(&more_menu(app, &state, &content, &outer)));
    let outer = outer.upcast();
    app.track_post(&outer, model::status_accounts(&status));
    outer
}

/// A post whose text is longer than this many characters (500 is a common
/// limit for new posts) is abbreviated outside its own thread view…
const ABBREVIATE_OVER: usize = 600;
/// …to about this many.
const ABBREVIATE_TO: usize = 500;

/// Shows `short` in `content` and returns a "Show more"/"Show less" button
/// that switches it between that and the whole post.  If something else
/// replaces the text (a translation), the button goes away.
fn abbreviate(content: &gtk::Label, short: &str, html_text: &str) -> gtk::Button {
    let full = content.label().to_string();
    let short = short.to_string();
    let btn = gtk::Button::with_label("Show more");
    btn.add_css_class("flat");
    btn.add_css_class("show-more");
    btn.set_halign(gtk::Align::Start);
    btn.set_tooltip_text(Some(&format!(
        "{} characters in all",
        html::to_text(html_text).chars().count()
    )));
    // Set while the button changes the text, so the notify below can tell
    // its own changes from others.
    let ours = Rc::new(std::cell::Cell::new(true));
    content.set_markup(&short);
    ours.set(false);
    let shown = Rc::new(std::cell::Cell::new(false));
    btn.connect_clicked(glib::clone!(
        #[weak]
        content,
        #[strong]
        ours,
        move |b| {
            let whole = !shown.get();
            shown.set(whole);
            let old_height = content.height();
            ours.set(true);
            content.set_markup(if whole { &full } else { &short });
            ours.set(false);
            b.set_label(if whole { "Show less" } else { "Show more" });
            if !whole {
                keep_in_view(
                    b,
                    old_height
                        - content
                            .measure(gtk::Orientation::Vertical, content.width())
                            .1,
                );
            }
        }
    ));
    content.connect_label_notify(glib::clone!(
        #[weak]
        btn,
        move |_| {
            if !ours.get() {
                btn.set_visible(false);
            }
        }
    ));
    btn
}

/// After the text above `btn` got `shrunk` pixels shorter: if that moves
/// the button above the top of its scrolled window (collapsing a long post
/// read to its end), scrolls up by as much, so the button stays where it was
/// on screen, with the post's start above it.
fn keep_in_view(btn: &gtk::Button, shrunk: i32) {
    let Some(sw) = btn
        .ancestor(gtk::ScrolledWindow::static_type())
        .and_downcast::<gtk::ScrolledWindow>()
    else {
        return;
    };
    // Measured against the scrolled content, as in `pages::scroll_to_row`.
    let Some(scrolled) = sw
        .child()
        .and_then(|c| match c.downcast::<gtk::Viewport>() {
            Ok(viewport) => viewport.child(),
            Err(child) => Some(child),
        })
    else {
        return;
    };
    let (Some(bounds), true) = (btn.compute_bounds(&scrolled), shrunk > 0) else {
        return;
    };
    let adj = sw.vadjustment();
    if f64::from(bounds.y()) - f64::from(shrunk) < adj.value() {
        adj.set_value((adj.value() - f64::from(shrunk)).max(0.0));
    }
}

fn more_menu(
    app: &Rc<App>,
    state: &Rc<RefCell<Status>>,
    content: &gtk::Label,
    outer: &gtk::Box,
) -> gtk::Popover {
    let pop = gtk::Popover::new();
    let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
    pop.set_child(Some(&b));
    let s = state.borrow().clone();
    let mine = s.account.id == app.my_id();

    let item = |label: &str, f: Box<dyn Fn()>| {
        let btn = gtk::Button::with_label(label);
        btn.add_css_class("flat");
        if let Some(l) = btn.child().and_downcast::<gtk::Label>() {
            l.set_xalign(0.0);
        }
        btn.connect_clicked(glib::clone!(
            #[weak]
            pop,
            move |_| {
                pop.popdown();
                f();
            }
        ));
        b.append(&btn);
    };
    let a = app.clone();
    let st = state.clone();
    item(
        "Open thread",
        Box::new(move || pages::open_thread(&a, &st.borrow())),
    );
    let a = app.clone();
    let link = s.link();
    item("Open in browser", Box::new(move || a.open_url(&link)));
    let a = app.clone();
    let link = s.link();
    item("Copy link", Box::new(move || a.copy_text(&link)));
    let a = app.clone();
    let text = html::to_text(&s.content_html);
    item("Copy text", Box::new(move || a.copy_text(&text)));
    let a = app.clone();
    let st = state.clone();
    item(
        "Copy post as Markdown",
        Box::new(move || a.copy_text(&st.borrow().markdown(&a.api().host))),
    );

    if s.language.is_some() && !mine {
        let a = app.clone();
        let id = s.id.clone();
        let content = content.downgrade();
        item(
            "Translate",
            Box::new(move || {
                let api = a.api();
                let id = id.clone();
                let content = content.clone();
                a.spawn(async move {
                    let v = api
                        .post(&format!("/api/v1/statuses/{id}/translate"), Value::Null)
                        .await?;
                    if let Some(l) = content.upgrade() {
                        let provider = v["provider"].str();
                        l.set_markup(&format!(
                            "{}\n\n<small><i>Translated from {} by {}</i></small>",
                            html::to_markup(v["content"].str()),
                            glib::markup_escape_text(v["detected_source_language"].str()),
                            glib::markup_escape_text(provider)
                        ));
                    }
                    Ok(())
                });
            }),
        );
    }

    b.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    let simple_post = |path: String, msg: &'static str| {
        let a = app.clone();
        Box::new(move || {
            let api = a.api();
            let path = path.clone();
            let a2 = a.clone();
            a.spawn(async move {
                api.post(&path, Value::Null).await?;
                a2.toast(msg);
                Ok(())
            });
        }) as Box<dyn Fn()>
    };
    item(
        if s.muted {
            "Unmute conversation"
        } else {
            "Mute conversation"
        },
        simple_post(
            format!(
                "/api/v1/statuses/{}/{}",
                s.id,
                if s.muted { "unmute" } else { "mute" }
            ),
            if s.muted {
                "Conversation unmuted"
            } else {
                "Conversation muted"
            },
        ),
    );

    if mine {
        let a = app.clone();
        let st = state.clone();
        item(
            "Edit",
            Box::new(move || compose::open(&a, compose::Mode::Edit(st.borrow().clone()))),
        );
        if matches!(s.visibility.as_str(), "public" | "unlisted") {
            item(
                if s.pinned {
                    "Unpin from profile"
                } else {
                    "Pin on profile"
                },
                simple_post(
                    format!(
                        "/api/v1/statuses/{}/{}",
                        s.id,
                        if s.pinned { "unpin" } else { "pin" }
                    ),
                    if s.pinned {
                        "Unpinned"
                    } else {
                        "Pinned on profile"
                    },
                ),
            );
        }
        for redraft in [false, true] {
            let a = app.clone();
            let st = state.clone();
            let outer = outer.downgrade();
            item(
                if redraft {
                    "Delete & re-draft"
                } else {
                    "Delete"
                },
                Box::new(move || {
                    let a = a.clone();
                    let s = st.borrow().clone();
                    let outer = outer.clone();
                    let dlg = gtk::AlertDialog::builder()
                        .message(if redraft {
                            "Delete and re-draft this post?"
                        } else {
                            "Delete this post?"
                        })
                        .detail("Boosts and favorites will be lost.")
                        .buttons(["Cancel", "Delete"])
                        .cancel_button(0)
                        .default_button(1)
                        .build();
                    let win = a.window.clone();
                    glib::spawn_future_local(async move {
                        if dlg.choose_future(Some(&win)).await != Ok(1) {
                            return;
                        }
                        let api = a.api();
                        match api
                            .request(
                                "DELETE",
                                &format!("/api/v1/statuses/{}", s.id),
                                &[],
                                api::Body::Empty,
                            )
                            .await
                        {
                            Ok(resp) => {
                                if let Some(o) = outer.upgrade() {
                                    o.set_sensitive(false);
                                    o.set_opacity(0.4);
                                }
                                if redraft {
                                    compose::open(
                                        &a,
                                        compose::Mode::Redraft(Box::new(s), resp.json),
                                    );
                                } else {
                                    a.toast("Post deleted");
                                }
                            }
                            Err(e) => a.toast(&e),
                        }
                    });
                }),
            );
        }
    } else {
        let acct = s.account.acct.clone();
        let a = app.clone();
        let acct2 = acct.clone();
        item(
            &format!("Mention @{acct}"),
            Box::new(move || compose::open(&a, compose::Mode::Mention(acct2.clone()))),
        );
        let a = app.clone();
        let acc = s.account.clone();
        item(
            &format!("Mute @{acct}"),
            Box::new(move || pages::confirm_account_action(&a, &acc, "mute")),
        );
        let a = app.clone();
        let acc = s.account.clone();
        item(
            &format!("Block @{acct}"),
            Box::new(move || pages::confirm_account_action(&a, &acc, "block")),
        );
        if let Some((_, domain)) = acct.split_once('@') {
            let a = app.clone();
            let domain = domain.to_string();
            item(
                &format!("Block domain {domain}"),
                Box::new(move || pages::confirm_domain_block(&a, &domain)),
            );
        }
        let a = app.clone();
        let acc = s.account.clone();
        let sid = s.id.clone();
        item(
            &format!("Report @{acct}…"),
            Box::new(move || pages::report(&a, &acc, Some(&sid))),
        );
    }
    pop
}

fn card_widget(app: &Rc<App>, card: &crate::model::Card) -> gtk::Widget {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    if let Some(img) = &card.image {
        let p = gtk::Picture::new();
        p.set_content_fit(gtk::ContentFit::Cover);
        p.set_size_request(80, 80);
        p.set_can_shrink(true);
        api::load_picture(&p, img);
        let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
        frame.set_size_request(80, 80);
        frame.set_overflow(gtk::Overflow::Hidden);
        frame.add_css_class("card-image");
        frame.append(&p);
        b.append(&frame);
    }
    let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
    text.set_valign(gtk::Align::Center);
    text.set_hexpand(true);
    let add = |s: &str, class: &str, lines: i32| {
        if s.is_empty() {
            return;
        }
        let l = gtk::Label::new(Some(s));
        l.set_xalign(0.0);
        l.set_wrap(true);
        l.set_wrap_mode(pango::WrapMode::WordChar);
        l.set_lines(lines);
        l.set_ellipsize(pango::EllipsizeMode::End);
        l.set_max_width_chars(60);
        l.add_css_class(class);
        text.append(&l);
    };
    let host = glib::Uri::parse(&card.url, glib::UriFlags::NONE)
        .ok()
        .and_then(|u| u.host())
        .map(|h| h.to_string())
        .unwrap_or_else(|| card.provider.clone());
    add(&host, "dim-label", 1);
    add(&card.title, "heading", 2);
    add(&card.description, "dim-label", 2);
    b.append(&text);
    let btn = gtk::Button::builder().child(&b).build();
    btn.add_css_class("card");
    btn.set_cursor_from_name(Some("pointer"));
    btn.set_tooltip_text(Some(&card.url));
    let a = app.clone();
    let url = card.url.clone();
    btn.connect_clicked(move |_| a.open_url(&url));
    card_menu(app, &btn, card);
    btn.upcast()
}

/// A context menu on a link card, like the one GtkLabel gives links in the
/// post text, plus "Copy Link as Markdown". It opens on a right click, a
/// long press (touch), or Shift+F10/Menu while the card has focus.
fn card_menu(app: &Rc<App>, btn: &gtk::Button, card: &model::Card) {
    let group = gio::SimpleActionGroup::new();
    let add = |name: &str, f: Box<dyn Fn()>| {
        let action = gio::SimpleAction::new(name, None);
        action.connect_activate(move |_, _| f());
        group.add_action(&action);
    };
    let (a, url) = (app.clone(), card.url.clone());
    add("open", Box::new(move || a.open_url(&url)));
    let (a, url) = (app.clone(), card.url.clone());
    add("copy", Box::new(move || a.copy_text(&url)));
    let (a, md) = (app.clone(), card.markdown_link());
    add("copy-markdown", Box::new(move || a.copy_text(&md)));
    btn.insert_action_group("card", Some(&group));

    let menu = gio::Menu::new();
    menu.append(Some("_Open Link"), Some("card.open"));
    menu.append(Some("Copy _Link Address"), Some("card.copy"));
    menu.append(Some("Copy Link as _Markdown"), Some("card.copy-markdown"));

    // The popover is made for each opening and removed after it closes
    // (deferred, so the chosen action still finds the card's action group
    // through its parent), so the button never has a leftover child.
    let popup = move |btn: &gtk::Button, at: Option<(f64, f64)>| {
        let pop = gtk::PopoverMenu::from_model(Some(&menu));
        pop.set_parent(btn);
        pop.set_has_arrow(false);
        pop.set_halign(gtk::Align::Start);
        if let Some((x, y)) = at {
            let rect = gdk::Rectangle::new(x as i32, y as i32, 1, 1);
            pop.set_pointing_to(Some(&rect));
        }
        pop.connect_closed(|pop| {
            let pop = pop.clone();
            glib::idle_add_local_once(move || pop.unparent());
        });
        pop.popup();
    };
    let popup = Rc::new(popup);

    let click = gtk::GestureClick::new();
    click.set_button(gdk::BUTTON_SECONDARY);
    let p = popup.clone();
    click.connect_pressed(move |g, _, x, y| {
        g.set_state(gtk::EventSequenceState::Claimed);
        if let Some(btn) = g.widget().and_downcast::<gtk::Button>() {
            p(&btn, Some((x, y)));
        }
    });
    btn.add_controller(click);

    let long = gtk::GestureLongPress::new();
    long.set_touch_only(true);
    let p = popup.clone();
    long.connect_pressed(move |g, x, y| {
        g.set_state(gtk::EventSequenceState::Claimed);
        if let Some(btn) = g.widget().and_downcast::<gtk::Button>() {
            p(&btn, Some((x, y)));
        }
    });
    btn.add_controller(long);

    let keys = gtk::ShortcutController::new();
    keys.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("<Shift>F10|Menu"),
        Some(gtk::CallbackAction::new(move |w, _| {
            if let Some(btn) = w.downcast_ref::<gtk::Button>() {
                popup(btn, None);
            }
            glib::Propagation::Stop
        })),
    ));
    btn.add_controller(keys);
}

fn poll_widget(app: &Rc<App>, poll: Poll) -> gtk::Widget {
    let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    fill_poll(app, &holder, poll, false);
    holder.upcast()
}

/// Shows `poll` in `holder`: as choices to vote on, or as results once the
/// user has voted, the poll has closed, or `peek` asks for the results
/// without voting.
fn fill_poll(app: &Rc<App>, holder: &gtk::Box, poll: Poll, peek: bool) {
    while let Some(c) = holder.first_child() {
        holder.remove(&c);
    }
    let b = gtk::Box::new(gtk::Orientation::Vertical, 4);
    b.add_css_class("poll");
    holder.append(&b);
    let can_vote = !poll.voted && !poll.expired;
    let show_results = !can_vote || peek;
    let total = if poll.multiple {
        poll.voters_count.unwrap_or(poll.votes_count)
    } else {
        poll.votes_count
    }
    .max(1);
    let mut checks: Vec<gtk::CheckButton> = Vec::new();
    for (i, opt) in poll.options.iter().enumerate() {
        if show_results {
            let frac = opt.votes as f64 / total as f64;
            let row = gtk::Box::new(gtk::Orientation::Vertical, 2);
            let l = gtk::Label::new(None);
            let mine = if poll.own_votes.contains(&(i as i64)) {
                " ✓"
            } else {
                ""
            };
            l.set_markup(&format!(
                "<b>{:.0}%</b>  {}{}",
                frac * 100.0,
                glib::markup_escape_text(&opt.title),
                mine
            ));
            l.set_xalign(0.0);
            l.set_wrap(true);
            let bar = gtk::LevelBar::for_interval(0.0, 1.0);
            bar.set_value(frac.min(1.0));
            row.append(&l);
            row.append(&bar);
            b.append(&row);
        } else {
            let c = gtk::CheckButton::with_label(&opt.title);
            if !poll.multiple
                && let Some(first) = checks.first()
            {
                c.set_group(Some(first));
            }
            checks.push(c.clone());
            b.append(&c);
        }
    }
    let footer = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    if !show_results {
        let vote = gtk::Button::with_label("Vote");
        vote.add_css_class("suggested-action");
        footer.append(&vote);
        let a = app.clone();
        let id = poll.id.clone();
        let holder_w = holder.downgrade();
        vote.connect_clicked(move |_| {
            let choices: Vec<Value> = checks
                .iter()
                .enumerate()
                .filter(|(_, c)| c.is_active())
                .map(|(i, _)| (i as i64).into())
                .collect();
            if choices.is_empty() {
                a.toast("Pick an option first");
                return;
            }
            let api = a.api();
            let a2 = a.clone();
            let id = id.clone();
            let holder_w = holder_w.clone();
            a.spawn(async move {
                let v = api
                    .post(
                        &format!("/api/v1/polls/{id}/votes"),
                        obj([("choices", choices.into())]),
                    )
                    .await?;
                if let Some(h) = holder_w.upgrade() {
                    fill_poll(&a2, &h, Poll::from_json(&v), false);
                }
                Ok(())
            });
        });
        footer.append(&poll_toggle(app, holder, &poll, "See results", true));
    }
    let people = poll.voters_count.unwrap_or(poll.votes_count);
    let mut info = format!(
        "{} {}",
        people,
        if people == 1 { "person" } else { "people" }
    );
    if poll.expired {
        info.push_str(" · closed");
    } else if let Some(e) = &poll.expires_at {
        info.push_str(&format!(" · {}", util::time_left(e)));
    }
    let l = gtk::Label::new(Some(&info));
    l.add_css_class("dim-label");
    footer.append(&l);
    if show_results && !poll.expired {
        let refresh = gtk::Button::with_label("Refresh");
        refresh.add_css_class("flat");
        let a = app.clone();
        let id = poll.id.clone();
        let holder_w = holder.downgrade();
        refresh.connect_clicked(move |_| {
            let api = a.api();
            let a2 = a.clone();
            let id = id.clone();
            let holder_w = holder_w.clone();
            a.spawn(async move {
                let v = api.get(&format!("/api/v1/polls/{id}"), &[]).await?;
                if let Some(h) = holder_w.upgrade() {
                    fill_poll(&a2, &h, Poll::from_json(&v), peek);
                }
                Ok(())
            });
        });
        footer.append(&refresh);
    }
    if can_vote && peek {
        footer.append(&poll_toggle(app, holder, &poll, "Back to voting", false));
    }
    b.append(&footer);
}

/// A de-emphasised button that re-shows `poll` with or without results.
fn poll_toggle(
    app: &Rc<App>,
    holder: &gtk::Box,
    poll: &Poll,
    label: &str,
    peek: bool,
) -> gtk::Button {
    let btn = gtk::Button::with_label(label);
    btn.add_css_class("flat");
    let a = app.clone();
    let poll = poll.clone();
    let holder_w = holder.downgrade();
    btn.connect_clicked(move |_| {
        if let Some(h) = holder_w.upgrade() {
            fill_poll(&a, &h, poll.clone(), peek);
        }
    });
    btn
}

pub fn notification(app: &Rc<App>, n: Notification) -> gtk::Widget {
    // A post matching a "hide" filter hides its notification too.
    if let Some(model::FilterMatch::Hide(_)) = n.status.as_ref().and_then(|s| s.filter_match()) {
        let w = gtk::Box::new(gtk::Orientation::Vertical, 0).upcast::<gtk::Widget>();
        super::app::set_post_hidden(&w, true);
        return w;
    }
    let mut who = vec![(n.account.id.clone(), n.account.acct.clone())];
    if let Some(st) = &n.status {
        who.extend(model::status_accounts(st));
    }
    let w = notification_widget(app, n);
    app.track_post(&w, who);
    w
}

fn notification_widget(app: &Rc<App>, n: Notification) -> gtk::Widget {
    let (icon, verb) = match n.kind.as_str() {
        "mention" => ("fedigoo-mention-symbolic", "mentioned you"),
        "reblog" => ("media-playlist-repeat-symbolic", "boosted your post"),
        "favourite" => ("starred-symbolic", "favorited your post"),
        "follow" => ("list-add-symbolic", "followed you"),
        "follow_request" => ("list-add-symbolic", "requested to follow you"),
        "poll" => ("view-list-bullet-symbolic", "— a poll has ended"),
        "status" => ("preferences-system-notifications-symbolic", "posted"),
        "update" => (
            "document-edit-symbolic",
            "edited a post you interacted with",
        ),
        "admin.sign_up" => ("avatar-default-symbolic", "signed up"),
        "admin.report" => ("dialog-warning-symbolic", "filed a report"),
        "severed_relationships" => (
            "dialog-warning-symbolic",
            "— some relationships were severed",
        ),
        "moderation_warning" => (
            "dialog-warning-symbolic",
            "— you received a moderation warning",
        ),
        "quote" => ("fedigoo-mention-symbolic", "quoted your post"),
        _ => (
            "preferences-system-notifications-symbolic",
            "sent a notification",
        ),
    };
    // Mentions and new posts read best as full posts.
    if let (Some(st), true) = (&n.status, matches!(n.kind.as_str(), "mention" | "status")) {
        let w = build(app, st.clone(), false);
        if n.kind == "status" {
            let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
            b.append(&header_line(app, icon, &n.account, verb, &n.created_at));
            b.append(&w);
            return b.upcast();
        }
        return w;
    }
    let b = gtk::Box::new(gtk::Orientation::Vertical, 4);
    b.add_css_class("status");
    b.add_css_class("notification");
    b.append(&header_line(app, icon, &n.account, verb, &n.created_at));
    match (&n.status, n.kind.as_str()) {
        (Some(st), _) => {
            let body = post_excerpt(st);
            if let Some(p) = &st.poll
                && n.kind == "poll"
            {
                body.append(&poll_widget(app, p.clone()));
            }
            b.append(&body);
        }
        (None, "follow_request") => {
            b.append(&super::account::follow_request_row(app, &n.account));
        }
        (None, "follow") => {
            b.append(&super::account::row(app, &n.account));
        }
        _ => {}
    }
    b.upcast()
}

/// The start of the post a notification is about, dimmed: its text, or its
/// content warning.
fn post_excerpt(st: &Status) -> gtk::Box {
    let body = gtk::Box::new(gtk::Orientation::Vertical, 4);
    body.set_margin_start(30);
    let text = if st.spoiler_text.is_empty() {
        html::to_text(&st.content_html)
    } else {
        format!("CW: {}", st.spoiler_text)
    };
    let l = gtk::Label::new(Some(&text));
    l.set_wrap(true);
    l.set_wrap_mode(pango::WrapMode::WordChar);
    l.set_lines(4);
    l.set_ellipsize(pango::EllipsizeMode::End);
    l.set_xalign(0.0);
    l.add_css_class("dim-label");
    body.append(&l);
    body
}

/// Up to this many accounts, a combined notification names each one; more
/// get a flow of avatars.
const NAME_ACCOUNTS_UP_TO: usize = 24;

/// Favorite or boost notifications (`ns`, newest first, all of one kind)
/// about the same post, shown as one (#46): every account with its name,
/// avatar and time, or a wrapping flow of avatars for more than
/// `NAME_ACCOUNTS_UP_TO`. Blocking or muting one of them hides just their
/// part.
pub fn notification_group(app: &Rc<App>, ns: &[Notification]) -> gtk::Widget {
    let shown: Vec<&Notification> = ns
        .iter()
        .filter(|n| !app.hides_any(&[(n.account.id.clone(), n.account.acct.clone())]))
        .collect();
    let (Some(first), Some(st)) = (shown.first(), ns.first().and_then(|n| n.status.as_ref()))
    else {
        // All blocked: as `notification` would for each.
        return ns
            .first()
            .map(|n| notification(app, n.clone()))
            .unwrap_or_else(|| gtk::Box::new(gtk::Orientation::Vertical, 0).upcast());
    };
    if shown.len() == 1 || matches!(st.filter_match(), Some(model::FilterMatch::Hide(_))) {
        return notification(app, (*first).clone());
    }
    let (icon, verb) = if first.kind == "reblog" {
        ("media-playlist-repeat-symbolic", "boosted your post")
    } else {
        ("starred-symbolic", "favorited your post")
    };
    let b = gtk::Box::new(gtk::Orientation::Vertical, 4);
    b.add_css_class("status");
    b.add_css_class("notification");

    let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    header.add_css_class("notification-line");
    let i = gtk::Image::from_icon_name(icon);
    i.add_css_class("accent");
    header.append(&i);
    let l = gtk::Label::new(Some(&format!("{} people {verb}", shown.len())));
    l.add_css_class("heading");
    l.set_xalign(0.0);
    l.set_hexpand(true);
    header.append(&l);
    let t = gtk::Label::new(Some(&util::relative_time(&first.created_at)));
    t.set_tooltip_text(Some(&util::absolute_time(&first.created_at)));
    t.add_css_class("dim-label");
    header.append(&t);
    b.append(&header);

    let who = |n: &Notification| vec![(n.account.id.clone(), n.account.acct.clone())];
    if shown.len() <= NAME_ACCOUNTS_UP_TO {
        let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
        list.add_css_class("notification-accounts");
        for n in &shown {
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            line.add_css_class("notification-line");
            line.append(&avatar_button(app, &n.account, 24));
            let name = gtk::Label::new(None);
            name.set_markup(&format!(
                "{} <span alpha='60%'>@{}</span>",
                name_markup(&n.account),
                glib::markup_escape_text(&n.account.acct)
            ));
            name.set_ellipsize(pango::EllipsizeMode::End);
            name.set_xalign(0.0);
            name.set_hexpand(true);
            line.append(&name);
            let t = gtk::Label::new(Some(&util::relative_time(&n.created_at)));
            t.set_tooltip_text(Some(&util::absolute_time(&n.created_at)));
            t.add_css_class("dim-label");
            line.append(&t);
            list.append(&line);
            app.track_part(line.upcast_ref(), who(n));
        }
        b.append(&list);
    } else {
        let flow = gtk::FlowBox::new();
        flow.set_selection_mode(gtk::SelectionMode::None);
        flow.set_max_children_per_line(64);
        flow.set_column_spacing(2);
        flow.set_row_spacing(2);
        flow.add_css_class("notification-accounts");
        for n in &shown {
            let av = avatar_button(app, &n.account, 32);
            av.set_tooltip_text(Some(&format!("{} @{}", n.account.name(), n.account.acct)));
            flow.append(&av);
            if let Some(child) = av.parent() {
                app.track_part(&child, who(n));
            }
        }
        b.append(&flow);
    }
    b.append(&post_excerpt(st));
    // The row hides with its post's author (the user) like a single one.
    app.track_post(b.upcast_ref(), model::status_accounts(st));
    b.upcast()
}

fn header_line(app: &Rc<App>, icon: &str, acc: &Account, verb: &str, time: &str) -> gtk::Box {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    line.add_css_class("notification-line");
    let i = gtk::Image::from_icon_name(icon);
    i.add_css_class("accent");
    line.append(&i);
    line.append(&avatar_button(app, acc, 24));
    let l = gtk::Label::new(None);
    l.set_markup(&format!(
        "{} {}",
        name_markup(acc),
        glib::markup_escape_text(verb)
    ));
    l.set_ellipsize(pango::EllipsizeMode::End);
    l.set_xalign(0.0);
    l.set_hexpand(true);
    line.append(&l);
    let t = gtk::Label::new(Some(&util::relative_time(time)));
    t.set_tooltip_text(Some(&util::absolute_time(time)));
    t.add_css_class("dim-label");
    line.append(&t);
    line
}

pub fn conversation(app: &Rc<App>, conv: &Value, last: Status) -> gtk::Widget {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let names: Vec<String> = conv["accounts"]
        .arr()
        .iter()
        .map(|a| format!("@{}", a["acct"].str()))
        .collect();
    let l = gtk::Label::new(None);
    let unread = if conv["unread"].bool() {
        "<b>●</b> "
    } else {
        ""
    };
    l.set_markup(&format!(
        "{unread}<small>With {}</small>",
        glib::markup_escape_text(&names.join(", "))
    ));
    l.set_xalign(0.0);
    l.set_margin_start(12);
    l.set_margin_top(6);
    l.add_css_class("dim-label");
    b.append(&l);
    b.append(&build(app, last, false));
    if conv["unread"].bool() {
        let api = app.api();
        let id = conv["id"].str().to_string();
        glib::spawn_future_local(async move {
            let _ = api
                .post(&format!("/api/v1/conversations/{id}/read"), Value::Null)
                .await;
        });
    }
    b.upcast()
}
