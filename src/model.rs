//! Typed views of the Mastodon API entities that the UI works with.

use crate::html;
use crate::json::Value;
use std::collections::HashSet;

fn s(v: &Value) -> String {
    v.str().to_string()
}

fn opt(v: &Value) -> Option<String> {
    v.nonempty_str().map(str::to_string)
}

#[derive(Clone, Debug, Default)]
pub struct Field {
    pub name: String,
    pub value_html: String,
    pub verified: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Account {
    pub id: String,
    pub username: String,
    pub acct: String,
    pub display_name: String,
    pub url: String,
    pub avatar: String,
    pub header: String,
    pub note_html: String,
    pub locked: bool,
    pub bot: bool,
    pub followers_count: i64,
    pub following_count: i64,
    pub statuses_count: i64,
    pub created_at: String,
    pub fields: Vec<Field>,
    /// Present only in verify_credentials responses.
    pub source_note: Option<String>,
    pub source_privacy: Option<String>,
    pub source_sensitive: bool,
    pub moved_to: Option<Box<Account>>,
}

impl Account {
    pub fn from_json(v: &Value) -> Account {
        Account {
            id: s(&v["id"]),
            username: s(&v["username"]),
            acct: s(&v["acct"]),
            display_name: s(&v["display_name"]),
            url: s(&v["url"]),
            avatar: s(&v["avatar"]),
            header: s(&v["header"]),
            note_html: s(&v["note"]),
            locked: v["locked"].bool(),
            bot: v["bot"].bool(),
            followers_count: v["followers_count"].i64(),
            following_count: v["following_count"].i64(),
            statuses_count: v["statuses_count"].i64(),
            created_at: s(&v["created_at"]),
            fields: v["fields"]
                .arr()
                .iter()
                .map(|f| Field {
                    name: s(&f["name"]),
                    value_html: s(&f["value"]),
                    verified: !f["verified_at"].is_null(),
                })
                .collect(),
            source_note: v["source"]["note"].opt_str().map(str::to_string),
            source_privacy: v["source"]["privacy"].opt_str().map(str::to_string),
            source_sensitive: v["source"]["sensitive"].bool(),
            moved_to: match &v["moved"] {
                Value::Obj(_) => Some(Box::new(Account::from_json(&v["moved"]))),
                _ => None,
            },
        }
    }

    /// Display name, falling back to the user name.
    pub fn name(&self) -> &str {
        if self.display_name.trim().is_empty() {
            &self.username
        } else {
            &self.display_name
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Media {
    pub id: String,
    pub kind: String,
    pub url: String,
    pub preview_url: String,
    pub remote_url: Option<String>,
    pub description: Option<String>,
    /// Width / height from the server's metadata; 0 when not given.
    pub aspect: f64,
}

/// Aspect ratio from attachment `meta`, preferring the preview's size.
fn aspect(meta: &Value) -> f64 {
    for key in ["small", "original"] {
        let m = &meta[key];
        let (w, h) = (m["width"].f64(), m["height"].f64());
        if w > 0.0 && h > 0.0 {
            return w / h;
        }
        if m["aspect"].f64() > 0.0 {
            return m["aspect"].f64();
        }
    }
    0.0
}

impl Media {
    pub fn from_json(v: &Value) -> Media {
        Media {
            id: s(&v["id"]),
            kind: s(&v["type"]),
            url: s(&v["url"]),
            preview_url: opt(&v["preview_url"]).unwrap_or_else(|| s(&v["url"])),
            remote_url: opt(&v["remote_url"]),
            description: opt(&v["description"]),
            aspect: aspect(&v["meta"]),
        }
    }

    pub fn is_image(&self) -> bool {
        self.kind == "image"
    }
}

#[derive(Clone, Debug, Default)]
pub struct Mention {
    pub id: String,
    pub acct: String,
    pub url: String,
}

#[derive(Clone, Debug, Default)]
pub struct PollOption {
    pub title: String,
    pub votes: i64,
}

#[derive(Clone, Debug, Default)]
pub struct Poll {
    pub id: String,
    pub expires_at: Option<String>,
    pub expired: bool,
    pub multiple: bool,
    pub votes_count: i64,
    pub voters_count: Option<i64>,
    pub voted: bool,
    pub own_votes: Vec<i64>,
    pub options: Vec<PollOption>,
}

impl Poll {
    pub fn from_json(v: &Value) -> Poll {
        Poll {
            id: s(&v["id"]),
            expires_at: opt(&v["expires_at"]),
            expired: v["expired"].bool(),
            multiple: v["multiple"].bool(),
            votes_count: v["votes_count"].i64(),
            voters_count: (!v["voters_count"].is_null()).then(|| v["voters_count"].i64()),
            voted: v["voted"].bool(),
            own_votes: v["own_votes"].arr().iter().map(Value::i64).collect(),
            options: v["options"]
                .arr()
                .iter()
                .map(|o| PollOption {
                    title: s(&o["title"]),
                    votes: o["votes_count"].i64(),
                })
                .collect(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Card {
    pub url: String,
    pub title: String,
    pub description: String,
    pub image: Option<String>,
    pub provider: String,
}

impl Card {
    /// A Markdown link `[title](url)`. The title falls back to the URL; its
    /// whitespace is collapsed to single spaces (a line break would end the
    /// link) and characters that Markdown would take as syntax get a
    /// backslash. In the URL, spaces, parentheses and angle brackets are
    /// percent-encoded so that the link's destination ends where it should.
    pub fn markdown_link(&self) -> String {
        let title = self.title.split_whitespace().collect::<Vec<_>>().join(" ");
        let title = if title.is_empty() { &self.url } else { &title };
        format!(
            "[{}]({})",
            html::markdown_escape(title),
            html::markdown_dest(&self.url)
        )
    }
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub id: String,
    pub uri: String,
    pub url: Option<String>,
    pub created_at: String,
    pub edited_at: Option<String>,
    pub account: Account,
    pub content_html: String,
    pub spoiler_text: String,
    pub sensitive: bool,
    pub visibility: String,
    pub language: Option<String>,
    pub replies_count: i64,
    pub reblogs_count: i64,
    pub favourites_count: i64,
    pub favourited: bool,
    pub reblogged: bool,
    pub bookmarked: bool,
    pub pinned: bool,
    pub muted: bool,
    pub in_reply_to_id: Option<String>,
    pub in_reply_to_account_id: Option<String>,
    pub reblog: Option<Box<Status>>,
    pub media: Vec<Media>,
    pub mentions: Vec<Mention>,
    pub tags: Vec<String>,
    pub poll: Option<Poll>,
    pub card: Option<Card>,
    pub application: Option<String>,
    /// Set when one of the user's filters matched this post.
    pub filtered: Option<FilterMatch>,
}

/// What the user's filters say about a post (the API's `filtered`).
#[derive(Clone, Debug, PartialEq)]
pub enum FilterMatch {
    /// Show it collapsed, behind the filter's title.  Also used for "blur"
    /// and unknown actions, which the API says to treat like "warn".
    Warn(String),
    /// Don't show it at all.  Holds the filter's title.
    Hide(String),
}

impl FilterMatch {
    fn from_results(results: &[Value]) -> Option<FilterMatch> {
        let title = |r: &Value| s(&r["filter"]["title"]);
        if let Some(r) = results
            .iter()
            .find(|r| r["filter"]["filter_action"].str() == "hide")
        {
            return Some(FilterMatch::Hide(title(r)));
        }
        results.first().map(|r| FilterMatch::Warn(title(r)))
    }
}

impl Status {
    pub fn from_json(v: &Value) -> Status {
        let filtered = FilterMatch::from_results(v["filtered"].arr());
        Status {
            id: s(&v["id"]),
            uri: s(&v["uri"]),
            url: opt(&v["url"]),
            created_at: s(&v["created_at"]),
            edited_at: opt(&v["edited_at"]),
            account: Account::from_json(&v["account"]),
            content_html: s(&v["content"]),
            spoiler_text: s(&v["spoiler_text"]),
            sensitive: v["sensitive"].bool(),
            visibility: s(&v["visibility"]),
            language: opt(&v["language"]),
            replies_count: v["replies_count"].i64(),
            reblogs_count: v["reblogs_count"].i64(),
            favourites_count: v["favourites_count"].i64(),
            favourited: v["favourited"].bool(),
            reblogged: v["reblogged"].bool(),
            bookmarked: v["bookmarked"].bool(),
            pinned: v["pinned"].bool(),
            muted: v["muted"].bool(),
            in_reply_to_id: opt(&v["in_reply_to_id"]),
            in_reply_to_account_id: opt(&v["in_reply_to_account_id"]),
            reblog: match &v["reblog"] {
                Value::Obj(_) => Some(Box::new(Status::from_json(&v["reblog"]))),
                _ => None,
            },
            media: v["media_attachments"]
                .arr()
                .iter()
                .map(Media::from_json)
                .collect(),
            mentions: v["mentions"]
                .arr()
                .iter()
                .map(|m| Mention {
                    id: s(&m["id"]),
                    acct: s(&m["acct"]),
                    url: s(&m["url"]),
                })
                .collect(),
            tags: v["tags"].arr().iter().map(|t| s(&t["name"])).collect(),
            poll: match &v["poll"] {
                Value::Obj(_) => Some(Poll::from_json(&v["poll"])),
                _ => None,
            },
            card: match &v["card"] {
                Value::Obj(_) => Some(Card {
                    url: s(&v["card"]["url"]),
                    title: s(&v["card"]["title"]),
                    description: s(&v["card"]["description"]),
                    image: opt(&v["card"]["image"]),
                    provider: s(&v["card"]["provider_name"]),
                }),
                _ => None,
            },
            application: opt(&v["application"]["name"]),
            filtered,
        }
    }

    /// The filter verdict for this post or, for a boost, the boosted post;
    /// "hide" wins over "warn".
    pub fn filter_match(&self) -> Option<&FilterMatch> {
        let inner = self.reblog.as_deref().and_then(|r| r.filtered.as_ref());
        match (self.filtered.as_ref(), inner) {
            (Some(h @ FilterMatch::Hide(_)), _) | (_, Some(h @ FilterMatch::Hide(_))) => Some(h),
            (own, inner) => own.or(inner),
        }
    }

    /// A copy with every filter verdict cleared ("Show anyway").
    pub fn unfiltered(&self) -> Status {
        let mut st = self.clone();
        st.filtered = None;
        if let Some(r) = st.reblog.as_mut() {
            r.filtered = None;
        }
        st
    }

    /// The status whose content is shown: the boosted one for a boost.
    pub fn shown(&self) -> &Status {
        self.reblog.as_deref().unwrap_or(self)
    }

    pub fn link(&self) -> String {
        self.url.clone().unwrap_or_else(|| self.uri.clone())
    }

    /// The post as Markdown, to paste elsewhere (#45): first a link to it
    /// naming the author (with the full @user@server; `home` is the user's
    /// server, which local accounts' `acct` leaves out) and the time in UTC,
    /// then the content warning, the text, the poll's options and each
    /// attachment with its description. No counts.
    pub fn markdown(&self, home: &str) -> String {
        let acct = if self.account.acct.contains('@') {
            self.account.acct.clone()
        } else {
            format!("{}@{home}", self.account.acct)
        };
        let title = [
            self.account
                .name()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
            format!("@{acct}"),
            crate::util::utc_minute(&self.created_at),
        ]
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
        let mut parts = vec![format!(
            "[{}]({})",
            html::markdown_escape(&title),
            html::markdown_dest(&self.link())
        )];
        if !self.spoiler_text.trim().is_empty() {
            parts.push(format!(
                "Content warning: {}",
                html::markdown_text(&self.spoiler_text)
            ));
        }
        let text = html::to_markdown(&self.content_html);
        if !text.is_empty() {
            parts.push(text);
        }
        if let Some(poll) = &self.poll {
            let options: Vec<String> = poll
                .options
                .iter()
                .map(|o| format!("- {}", html::markdown_text(&o.title)))
                .collect();
            parts.push(options.join("\n"));
        }
        for m in &self.media {
            let kind = match m.kind.as_str() {
                "image" => "Image",
                "gifv" => "GIF",
                "video" => "Video",
                "audio" => "Audio",
                _ => "Attachment",
            };
            let link = format!("[{kind}]({})", html::markdown_dest(&m.url));
            let alt = m.description.as_deref().unwrap_or("").trim();
            parts.push(if alt.is_empty() {
                format!("{link} (no description)")
            } else {
                format!("{link}: {}", html::markdown_text(alt))
            });
        }
        parts.join("\n\n")
    }
}

#[derive(Clone, Debug, Default)]
pub struct Notification {
    pub id: String,
    pub kind: String,
    pub created_at: String,
    pub account: Account,
    pub status: Option<Status>,
}

impl Notification {
    pub fn from_json(v: &Value) -> Notification {
        Notification {
            id: s(&v["id"]),
            kind: s(&v["type"]),
            created_at: s(&v["created_at"]),
            account: Account::from_json(&v["account"]),
            status: match &v["status"] {
                Value::Obj(_) => Some(Status::from_json(&v["status"])),
                _ => None,
            },
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Relationship {
    pub following: bool,
    pub followed_by: bool,
    pub requested: bool,
    pub blocking: bool,
    pub muting: bool,
    pub domain_blocking: bool,
    pub showing_reblogs: bool,
    pub notifying: bool,
}

impl Relationship {
    pub fn from_json(v: &Value) -> Relationship {
        Relationship {
            following: v["following"].bool(),
            followed_by: v["followed_by"].bool(),
            requested: v["requested"].bool(),
            blocking: v["blocking"].bool(),
            muting: v["muting"].bool(),
            domain_blocking: v["domain_blocking"].bool(),
            showing_reblogs: v["showing_reblogs"].bool(),
            notifying: v["notifying"].bool(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Tag {
    pub name: String,
    /// Accounts using the tag over the last few days, when reported.
    pub recent_uses: i64,
}

impl Tag {
    pub fn from_json(v: &Value) -> Tag {
        Tag {
            name: s(&v["name"]),
            recent_uses: v["history"]
                .arr()
                .iter()
                .take(2)
                .map(|h| h["accounts"].i64())
                .sum(),
        }
    }
}

/// The key under which favorite and boost notifications about the same post
/// are shown as one (#46): their type and post, so favorites and boosts stay
/// apart, and whether the notification is newer than `floor` (the read
/// marker when the list was loaded), so that new ones don't merge into ones
/// already seen. None for other notifications.
pub fn notification_group_key(n: &Notification, floor: &str) -> Option<String> {
    let st = n.status.as_ref()?;
    if !matches!(n.kind.as_str(), "favourite" | "reblog") {
        return None;
    }
    let age = if id_newer(&n.id, floor) {
        "new"
    } else {
        "seen"
    };
    Some(format!("{age}:{}:{}", n.kind, st.id))
}

/// Whether item id `a` is newer than `b`.  Mastodon ids are decimal numbers
/// in strings, too long for an integer type everywhere, and other servers
/// use fixed-length sortable ids (ULIDs, flake ids): ordering by length,
/// then by text, is right for both.  An empty id is older than any other.
pub fn id_newer(a: &str, b: &str) -> bool {
    (a.len(), a) > (b.len(), b)
}

/// Accounts and domains the user has blocked or muted while the app is
/// running, so views can drop their posts at once.  (The server filters what
/// it sends after that, but not what's already loaded.)
#[derive(Default)]
pub struct Hidden {
    accounts: HashSet<String>,
    domains: HashSet<String>,
}

impl Hidden {
    pub fn add_account(&mut self, id: &str) {
        self.accounts.insert(id.to_string());
    }

    pub fn remove_account(&mut self, id: &str) {
        self.accounts.remove(id);
    }

    pub fn add_domain(&mut self, domain: &str) {
        self.domains.insert(domain.to_lowercase());
    }

    pub fn remove_domain(&mut self, domain: &str) {
        self.domains.remove(&domain.to_lowercase());
    }

    /// Whether the account with `id` and `acct` (`user` or `user@domain`)
    /// is hidden.  Domain blocks cover subdomains too, as on the server.
    pub fn hides(&self, id: &str, acct: &str) -> bool {
        if self.accounts.contains(id) {
            return true;
        }
        let Some((_, domain)) = acct.split_once('@') else {
            return false;
        };
        let domain = domain.to_lowercase();
        self.domains.iter().any(|d| {
            domain == *d
                || domain
                    .strip_suffix(d.as_str())
                    .is_some_and(|rest| rest.ends_with('.'))
        })
    }

    pub fn hides_any(&self, who: &[(String, String)]) -> bool {
        who.iter().any(|(id, acct)| self.hides(id, acct))
    }
}

/// The (id, acct) of every account a post involves: its author, and for a
/// boost also the booster.
pub fn status_accounts(st: &Status) -> Vec<(String, String)> {
    let mut who = vec![(st.account.id.clone(), st.account.acct.clone())];
    let shown = &st.shown().account;
    if shown.id != st.account.id {
        who.push((shown.id.clone(), shown.acct.clone()));
    }
    who
}

/// The places a filter can apply, as (API value, label).
pub const FILTER_CONTEXTS: [(&str, &str); 5] = [
    ("home", "Home and lists"),
    ("notifications", "Notifications"),
    ("public", "Public timelines"),
    ("thread", "Threads"),
    ("account", "Profiles"),
];

/// A keyword or hashtag in a filter.  `id` is empty for one not yet saved.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FilterKeyword {
    pub id: String,
    pub keyword: String,
    pub whole_word: bool,
}

/// One of the user's filters (`/api/v2/filters`).
#[derive(Clone, Debug, Default)]
pub struct Filter {
    pub id: String,
    pub title: String,
    pub context: Vec<String>,
    /// "warn", "hide" or "blur".
    pub action: String,
    pub expires_at: Option<String>,
    pub keywords: Vec<FilterKeyword>,
}

impl Filter {
    pub fn from_json(v: &Value) -> Filter {
        Filter {
            id: s(&v["id"]),
            title: s(&v["title"]),
            context: v["context"].arr().iter().map(s).collect(),
            action: s(&v["filter_action"]),
            expires_at: opt(&v["expires_at"]),
            keywords: v["keywords"]
                .arr()
                .iter()
                .map(|k| FilterKeyword {
                    id: s(&k["id"]),
                    keyword: s(&k["keyword"]),
                    whole_word: k["whole_word"].bool(),
                })
                .collect(),
        }
    }
}

/// Expiry chosen in the filter editor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Expiry {
    /// Leave an existing filter's expiry as it is.
    Unchanged,
    Never,
    /// This many seconds from now.
    In(i64),
}

/// The JSON body that creates a filter (`old` is None) or updates `old` to
/// match the edited fields.  Keywords keep their ids; ones removed from
/// `old` are sent with `_destroy`.
pub fn filter_body(
    title: &str,
    context: &[String],
    action: &str,
    expiry: Expiry,
    keywords: &[FilterKeyword],
    old: Option<&Filter>,
) -> Value {
    let mut attrs: Vec<Value> = keywords
        .iter()
        .filter(|k| !k.keyword.trim().is_empty())
        .map(|k| {
            let mut o = vec![
                ("keyword".to_string(), Value::from(k.keyword.trim())),
                ("whole_word".to_string(), k.whole_word.into()),
            ];
            if !k.id.is_empty() {
                o.push(("id".to_string(), k.id.as_str().into()));
            }
            Value::Obj(o)
        })
        .collect();
    if let Some(old) = old {
        for k in &old.keywords {
            if !keywords.iter().any(|n| n.id == k.id) {
                attrs.push(Value::Obj(vec![
                    ("id".to_string(), k.id.as_str().into()),
                    ("_destroy".to_string(), true.into()),
                ]));
            }
        }
    }
    let mut body = vec![
        ("title".to_string(), Value::from(title.trim())),
        (
            "context".to_string(),
            context
                .iter()
                .map(|c| Value::from(c.as_str()))
                .collect::<Vec<_>>()
                .into(),
        ),
        ("filter_action".to_string(), action.into()),
        ("keywords_attributes".to_string(), attrs.into()),
    ];
    match expiry {
        Expiry::Unchanged => {}
        // A new filter never expires by default; an existing one is cleared.
        Expiry::Never if old.is_none() => {}
        Expiry::Never => body.push(("expires_in".to_string(), Value::Null)),
        Expiry::In(secs) => body.push(("expires_in".to_string(), secs.into())),
    }
    Value::Obj(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_ids() {
        assert!(id_newer("115000000000000002", "115000000000000001"));
        assert!(id_newer("100", "99"));
        assert!(!id_newer("99", "100"));
        assert!(!id_newer("5", "5"));
        assert!(id_newer("1", ""));
        assert!(!id_newer("", "1"));
        assert!(id_newer(
            "01HZB0000000000000000000B",
            "01HZB0000000000000000000A"
        ));
    }

    fn filtered(actions: &[(&str, &str)]) -> String {
        let results: Vec<String> = actions
            .iter()
            .map(|(title, action)| {
                format!(r#"{{"filter":{{"title":"{title}","filter_action":"{action}"}}}}"#)
            })
            .collect();
        format!("[{}]", results.join(","))
    }

    fn status(own: &str, reblog: Option<&str>) -> Status {
        let reblog = reblog.map_or("null".to_string(), |r| {
            format!(r#"{{"id":"2","filtered":{r}}}"#)
        });
        Status::from_json(
            &Value::parse(&format!(
                r#"{{"id":"1","filtered":{own},"reblog":{reblog}}}"#
            ))
            .unwrap(),
        )
    }

    #[test]
    fn filter_matches() {
        use FilterMatch::*;
        assert_eq!(status("[]", None).filter_match(), None);
        assert_eq!(
            status(&filtered(&[("a", "warn")]), None).filter_match(),
            Some(&Warn("a".into()))
        );
        // "blur" and unknown actions are treated like "warn".
        assert_eq!(
            status(&filtered(&[("b", "blur")]), None).filter_match(),
            Some(&Warn("b".into()))
        );
        // "hide" wins over "warn", in the post or in the boosted post.
        assert_eq!(
            status(&filtered(&[("a", "warn"), ("h", "hide")]), None).filter_match(),
            Some(&Hide("h".into()))
        );
        let boost = status(
            &filtered(&[("a", "warn")]),
            Some(&filtered(&[("h", "hide")])),
        );
        assert_eq!(boost.filter_match(), Some(&Hide("h".into())));
        assert_eq!(boost.unfiltered().filter_match(), None);
    }

    fn kw(id: &str, keyword: &str, whole_word: bool) -> FilterKeyword {
        FilterKeyword {
            id: id.into(),
            keyword: keyword.into(),
            whole_word,
        }
    }

    #[test]
    fn filter_bodies() {
        let ctx = vec!["home".to_string(), "public".to_string()];
        // New filter: no ids, blank keywords dropped, no expiry sent for "never".
        let body = filter_body(
            " Spoilers ",
            &ctx,
            "warn",
            Expiry::Never,
            &[kw("", "#show", false), kw("", "  ", true)],
            None,
        );
        assert_eq!(
            body.to_string(),
            r##"{"title":"Spoilers","context":["home","public"],"filter_action":"warn","keywords_attributes":[{"keyword":"#show","whole_word":false}]}"##
        );

        let old = Filter {
            id: "9".into(),
            keywords: vec![kw("1", "keep", true), kw("2", "drop", false)],
            ..Default::default()
        };
        // Update: kept keyword keeps its id, removed one is destroyed,
        // "never" clears the expiry.
        let body = filter_body(
            "T",
            &ctx,
            "hide",
            Expiry::Never,
            &[kw("1", "kept", false), kw("", "new", true)],
            Some(&old),
        );
        assert_eq!(
            body.to_string(),
            r#"{"title":"T","context":["home","public"],"filter_action":"hide","keywords_attributes":[{"keyword":"kept","whole_word":false,"id":"1"},{"keyword":"new","whole_word":true},{"id":"2","_destroy":true}],"expires_in":null}"#
        );
        let expiry =
            |e| filter_body("T", &ctx, "warn", e, &[], Some(&old))["expires_in"].to_string();
        assert_eq!(expiry(Expiry::In(3600)), "3600");
        assert!(
            filter_body("T", &ctx, "warn", Expiry::Unchanged, &[], Some(&old))["expires_in"]
                .is_null()
        );
        assert!(
            !filter_body("T", &ctx, "warn", Expiry::Unchanged, &[], Some(&old))
                .to_string()
                .contains("expires_in")
        );
    }

    #[test]
    fn hidden_accounts_and_domains() {
        let mut h = Hidden::default();
        assert!(!h.hides("1", "alice"));
        h.add_account("1");
        assert!(h.hides("1", "alice"));
        assert!(!h.hides("2", "bob@example.com"));
        h.add_domain("Example.com");
        assert!(h.hides("2", "bob@example.com"));
        assert!(h.hides("3", "carol@social.EXAMPLE.com"));
        assert!(!h.hides("4", "dave@notexample.com"));
        assert!(!h.hides("5", "erin"));
        h.remove_domain("example.com");
        h.remove_account("1");
        assert!(!h.hides("1", "alice") && !h.hides("2", "bob@example.com"));
    }

    #[test]
    fn media_aspect() {
        let m = |meta: &str| {
            let v = Value::parse(&format!(r#"{{"type":"image","meta":{meta}}}"#)).unwrap();
            Media::from_json(&v).aspect
        };
        assert_eq!(m(r#"{"small":{"width":400,"height":200}}"#), 2.0);
        assert_eq!(m(r#"{"original":{"aspect":0.5}}"#), 0.5);
        assert_eq!(m("null"), 0.0);
    }

    #[test]
    fn notification_groups() {
        let n = |id: &str, kind: &str, post: Option<&str>| Notification {
            id: id.into(),
            kind: kind.into(),
            status: post.map(|p| Status {
                id: p.into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        // The issue's example, newest first: liked-A, liked-A, boosted-A,
        // liked-B, liked-A, liked-B make three groups.
        let events = [
            n("16", "favourite", Some("A")),
            n("15", "favourite", Some("A")),
            n("14", "reblog", Some("A")),
            n("13", "favourite", Some("B")),
            n("12", "favourite", Some("A")),
            n("11", "favourite", Some("B")),
        ];
        let keys: Vec<String> = events
            .iter()
            .map(|e| notification_group_key(e, "10").unwrap())
            .collect();
        let mut groups: Vec<(&String, usize)> = Vec::new();
        for k in &keys {
            match groups.iter_mut().find(|(g, _)| *g == k) {
                Some((_, count)) => *count += 1,
                None => groups.push((k, 1)),
            }
        }
        let sizes: Vec<usize> = groups.iter().map(|(_, c)| *c).collect();
        assert_eq!(sizes, [3, 1, 2]);
        // Ones already seen (at or before the marker) don't join new ones.
        assert_ne!(
            notification_group_key(&n("10", "favourite", Some("A")), "10"),
            notification_group_key(&n("11", "favourite", Some("A")), "10")
        );
        assert_eq!(
            notification_group_key(&n("9", "favourite", Some("A")), "10"),
            notification_group_key(&n("3", "favourite", Some("A")), "10")
        );
        // Without a marker, everything is new.
        assert!(
            notification_group_key(&n("3", "reblog", Some("A")), "")
                .unwrap()
                .starts_with("new:")
        );
        // Other kinds, and notifications without a post, stay alone.
        assert_eq!(
            notification_group_key(&n("5", "mention", Some("A")), ""),
            None
        );
        assert_eq!(notification_group_key(&n("5", "follow", None), ""), None);
    }

    #[test]
    fn status_markdown() {
        let st = Status {
            url: Some("https://example.social/@exampleuser/123456789".into()),
            created_at: "2026-12-25T23:59:41.000Z".into(),
            account: Account {
                acct: "exampleuser@mastodon.social".into(),
                display_name: "Jane Smith".into(),
                ..Default::default()
            },
            content_html: "<p>Look at <i>this</i>!</p>".into(),
            replies_count: 5,
            favourites_count: 9,
            media: vec![
                Media {
                    kind: "image".into(),
                    url: "https://files.x/a.png".into(),
                    description: Some("A cat\non a mat_".into()),
                    ..Default::default()
                },
                Media {
                    kind: "gifv".into(),
                    url: "https://files.x/b.mp4".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert_eq!(
            st.markdown("home.example"),
            "[Jane Smith @exampleuser@mastodon.social 2026-12-25T23:59Z](https://example.social/@exampleuser/123456789)\n\n\
             Look at *this*!\n\n\
             [Image](https://files.x/a.png): A cat  \non a mat\\_\n\n\
             [GIF](https://files.x/b.mp4) (no description)"
        );
        // A local account (no server in acct), no display name, a content
        // warning and a poll; the URL falls back to the URI.
        let st = Status {
            uri: "https://home.example/users/bob/statuses/1".into(),
            created_at: "2026-01-02T03:04:05.000+02:00".into(),
            account: Account {
                acct: "bob".into(),
                username: "bob".into(),
                ..Default::default()
            },
            spoiler_text: "food *spoilers*".into(),
            content_html: "<p>Which?</p>".into(),
            poll: Some(Poll {
                options: vec![
                    PollOption {
                        title: "Tea".into(),
                        votes: 3,
                    },
                    PollOption {
                        title: "#coffee".into(),
                        votes: 4,
                    },
                ],
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(
            st.markdown("home.example"),
            "[bob @bob@home.example 2026-01-02T01:04Z](https://home.example/users/bob/statuses/1)\n\n\
             Content warning: food \\*spoilers\\*\n\n\
             Which?\n\n\
             - Tea\n- \\#coffee"
        );
    }

    #[test]
    fn card_markdown_links() {
        let card = |title: &str, url: &str| Card {
            title: title.into(),
            url: url.into(),
            ..Default::default()
        };
        assert_eq!(
            card("Rust 1.90 is out", "https://blog.rust-lang.org/x").markdown_link(),
            "[Rust 1.90 is out](https://blog.rust-lang.org/x)"
        );
        // Markdown syntax in the title is escaped, line breaks collapsed.
        assert_eq!(
            card(" The [best] *new*\n  thing_s ", "https://e.x/a").markdown_link(),
            r"[The \[best\] \*new\* thing\_s](https://e.x/a)"
        );
        // Parentheses and spaces in the URL can't end the destination early.
        assert_eq!(
            card("Rust", "https://en.wikipedia.org/wiki/Rust_(language) x").markdown_link(),
            "[Rust](https://en.wikipedia.org/wiki/Rust_%28language%29%20x)"
        );
        // No title: the URL is the text.
        assert_eq!(
            card("  ", "https://e.x/a_b").markdown_link(),
            r"[https://e.x/a\_b](https://e.x/a_b)"
        );
    }
}
