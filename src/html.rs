//! Converts the small HTML subset Mastodon emits for post content into Pango
//! markup for `gtk::Label`, or into plain text.

use gtk::glib;

/// The link target given to hashtags: they open in the app, on the user's
/// own server, whatever URL the post's HTML gave them (often the poster's
/// server, or a web search page for bridged posts).
const HASHTAG_LINK: &str = "fedigoo-hashtag:";

/// The tag name (without "#") if `uri` is a hashtag link made by `to_markup`.
pub fn hashtag_link(uri: &str) -> Option<&str> {
    uri.strip_prefix(HASHTAG_LINK).filter(|t| !t.is_empty())
}

/// The tag name if a link's text is a hashtag: "#" and a name of letters,
/// digits, underscores and middle dots, not all digits (so "#40" isn't).
fn hashtag_text(text: &str) -> Option<&str> {
    let name = text.trim().strip_prefix('#')?;
    let ok = name
        .chars()
        .all(|c| c.is_alphanumeric() || c == '_' || c == '·')
        && !name.chars().all(|c| c.is_ascii_digit());
    ok.then_some(name)
}

/// The decoded text of a link, from the tokens after its `<a>` up to its `</a>`.
fn link_text(toks: &[Tok<'_>]) -> String {
    let mut text = String::new();
    for t in toks {
        match t {
            Tok::Text(s) => text.push_str(&decode_entities(s)),
            Tok::Tag(name, _, _) if name == "a" => break,
            Tok::Tag(..) => {}
        }
    }
    text
}

fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        rest = &rest[pos..];
        // Entities are short.  Search bytes: slicing the str at a fixed
        // byte count could split a multi-byte character and panic, and ';'
        // is ASCII, so wherever it's found is a char boundary.
        let end = rest.as_bytes()[..rest.len().min(12)]
            .iter()
            .position(|&b| b == b';');
        let decoded = end.and_then(|end| {
            let ent = &rest[1..end];
            let c = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some('\u{a0}'),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                    u32::from_str_radix(&ent[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                }
                _ if ent.starts_with('#') => ent[1..].parse().ok().and_then(char::from_u32),
                _ => None,
            };
            c.map(|c| (c, end))
        });
        match decoded {
            Some((c, end)) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut search = 0;
    while let Some(i) = lower[search..].find(name) {
        let i = search + i;
        search = i + name.len();
        let before_ok = i == 0 || lower.as_bytes()[i - 1].is_ascii_whitespace();
        let after = lower[search..].trim_start();
        if !before_ok || !after.starts_with('=') {
            continue;
        }
        let val_start = tag.len() - after.len() + 1;
        let v = tag[val_start..].trim_start();
        let (q, body) = match v.chars().next() {
            Some(q @ ('"' | '\'')) => (Some(q), &v[1..]),
            _ => (None, v),
        };
        let end = match q {
            Some(q) => body.find(q).unwrap_or(body.len()),
            None => body
                .find(|c: char| c.is_whitespace() || c == '>')
                .unwrap_or(body.len()),
        };
        return Some(decode_entities(&body[..end]));
    }
    None
}

enum Tok<'a> {
    Text(&'a str),
    /// (name, is_closing, raw tag body)
    Tag(String, bool, &'a str),
}

fn tokenize(html: &str) -> Vec<Tok<'_>> {
    let mut toks = Vec::new();
    let mut rest = html;
    while !rest.is_empty() {
        match rest.find('<') {
            Some(0) => {
                let end = rest.find('>').unwrap_or(rest.len() - 1);
                let body = &rest[1..end];
                let closing = body.starts_with('/');
                let name = body
                    .trim_start_matches('/')
                    .split(|c: char| c.is_whitespace() || c == '/')
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                toks.push(Tok::Tag(name, closing, body));
                rest = &rest[end + 1..];
            }
            Some(n) => {
                toks.push(Tok::Text(&rest[..n]));
                rest = &rest[n..];
            }
            None => {
                toks.push(Tok::Text(rest));
                rest = "";
            }
        }
    }
    toks
}

/// Walks the HTML, calling `emit` with already-decoded text pieces and
/// structural events.
enum Ev<'a> {
    Text(&'a str),
    Newlines(usize),
    LinkStart(String),
    LinkEnd,
    Open(&'static str),
    Close(&'static str),
}

fn walk(html: &str, mut emit: impl FnMut(Ev<'_>)) {
    // Each open <span> records whether it hides its content.
    let mut spans: Vec<bool> = Vec::new();
    let mut hidden = 0usize;
    let mut started = false;
    let mut in_link = false;
    let mut pending_ellipsis = false;
    let mut list_depth = 0usize;
    let toks = tokenize(html);
    for (i, t) in toks.iter().enumerate() {
        match *t {
            Tok::Text(text) => {
                if hidden > 0 {
                    continue;
                }
                let text = decode_entities(text);
                if !text.is_empty() {
                    emit(Ev::Text(&text));
                    started = true;
                }
            }
            Tok::Tag(ref name, closing, raw) => match (name.as_str(), closing) {
                ("p", false) | ("blockquote", false) | ("pre", false) => {
                    if started {
                        emit(Ev::Newlines(2));
                    }
                    if name == "pre" {
                        emit(Ev::Open("tt"));
                    }
                }
                ("pre", true) => emit(Ev::Close("tt")),
                ("br", _) => emit(Ev::Newlines(1)),
                ("ul" | "ol", false) => list_depth += 1,
                ("ul" | "ol", true) => list_depth = list_depth.saturating_sub(1),
                ("li", false) => {
                    if started {
                        emit(Ev::Newlines(1));
                    }
                    emit(Ev::Text(&format!(
                        "{}• ",
                        "  ".repeat(list_depth.saturating_sub(1))
                    )));
                    started = true;
                }
                ("a", false) => {
                    if let Some(href) = attr(raw, "href") {
                        let text = link_text(&toks[i + 1..]);
                        emit(Ev::LinkStart(match hashtag_text(&text) {
                            Some(tag) => format!("{HASHTAG_LINK}{tag}"),
                            None => href,
                        }));
                        in_link = true;
                    }
                }
                ("a", true) => {
                    if in_link {
                        emit(Ev::LinkEnd);
                        in_link = false;
                    }
                }
                ("span", false) => {
                    let class = attr(raw, "class").unwrap_or_default();
                    let hide = class.split_whitespace().any(|c| c == "invisible");
                    if class.split_whitespace().any(|c| c == "ellipsis") {
                        pending_ellipsis = true;
                    }
                    spans.push(hide);
                    if hide {
                        hidden += 1;
                    }
                }
                ("span", true) => {
                    if spans.pop() == Some(true) {
                        hidden -= 1;
                    }
                    if pending_ellipsis {
                        emit(Ev::Text("…"));
                        pending_ellipsis = false;
                    }
                }
                ("b" | "strong", c) => emit(if c { Ev::Close("b") } else { Ev::Open("b") }),
                ("i" | "em", c) => emit(if c { Ev::Close("i") } else { Ev::Open("i") }),
                ("code", c) => emit(if c { Ev::Close("tt") } else { Ev::Open("tt") }),
                ("del" | "s", c) => emit(if c { Ev::Close("s") } else { Ev::Open("s") }),
                ("u", c) => emit(if c { Ev::Close("u") } else { Ev::Open("u") }),
                _ => {}
            },
        }
    }
    if in_link {
        emit(Ev::LinkEnd);
    }
}

/// Pango markup with `<a href>` links, suitable for `Label::set_markup`.
pub fn to_markup(html: &str) -> String {
    markup(html, usize::MAX).0
}

/// The start of the post as markup, as `to_markup`, if its text is longer
/// than `over` characters: about `keep` characters (`keep` ≤ `over`), cut
/// after a whole word where there is one, ending in "…".  None if the post
/// is short enough to show whole.
pub fn abbreviated_markup(html: &str, keep: usize, over: usize) -> Option<String> {
    if to_text(html).chars().count() <= over {
        return None;
    }
    let (m, cut) = markup(html, keep);
    cut.then_some(m)
}

/// Markup for at most `keep` characters of text (newlines included), and
/// whether some text was left out.
fn markup(html: &str, keep: usize) -> (String, bool) {
    let mut out = String::new();
    let mut open: Vec<&'static str> = Vec::new();
    let mut left = keep;
    let mut cut = false;
    walk(html, |ev| match ev {
        _ if cut => {}
        Ev::Text(t) => {
            let n = t.chars().count();
            if n <= left {
                left -= n;
                out.push_str(&glib::markup_escape_text(t));
                return;
            }
            cut = true;
            // The first `left` characters, back to the end of a word if the
            // cut falls inside one and the piece has an earlier word break.
            let end = t.char_indices().nth(left).map_or(t.len(), |(i, _)| i);
            let mut kept = &t[..end];
            if !t[end..].starts_with(char::is_whitespace)
                && let Some(i) = kept.rfind(char::is_whitespace)
            {
                kept = &kept[..i];
            }
            out.push_str(&glib::markup_escape_text(kept.trim_end()));
        }
        Ev::Newlines(n) => {
            // Collapse runs of breaks so that "</p><p>" doesn't triple-space.
            let have = out.chars().rev().take_while(|&c| c == '\n').count();
            for _ in have..n.max(have) {
                if left == 0 {
                    break;
                }
                left -= 1;
                out.push('\n');
            }
        }
        Ev::LinkStart(href) if hashtag_link(&href).is_some() => {
            // No title: the target isn't a URL worth showing.
            let href = glib::markup_escape_text(&href);
            out.push_str(&format!("<a href=\"{href}\">"));
            open.push("a");
        }
        Ev::LinkStart(href) => {
            // GtkLabel shows a link's title as a tooltip, so hovering a
            // link shows where it goes, as in a browser.  The title is
            // itself markup, hence escaped twice.
            let href = glib::markup_escape_text(&href);
            let title = glib::markup_escape_text(&href);
            out.push_str(&format!("<a href=\"{href}\" title=\"{title}\">"));
            open.push("a");
        }
        Ev::LinkEnd | Ev::Close(_) => {
            let want = match ev {
                Ev::Close(t) => t,
                _ => "a",
            };
            // Close in proper nesting order, reopening anything in between.
            if let Some(pos) = open.iter().rposition(|t| *t == want) {
                let reopen: Vec<_> = open.drain(pos..).collect();
                for t in reopen.iter().rev() {
                    out.push_str(&format!("</{t}>"));
                }
                for t in reopen.iter().skip(1) {
                    if *t != "a" {
                        out.push_str(&format!("<{t}>"));
                        open.push(t);
                    }
                }
            }
        }
        Ev::Open(t) => {
            out.push_str(&format!("<{t}>"));
            open.push(t);
        }
    });
    let mut out = out.trim_end().to_string();
    for t in open.iter().rev() {
        out.push_str(&format!("</{t}>"));
    }
    if cut {
        out.push('…');
    }
    (out, cut)
}

/// `text` with a backslash before each character that Markdown could take
/// as inline syntax.
pub fn markdown_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '~') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Escapes what would make the start of a Markdown line a heading, list
/// item, quote or rule (`markdown_escape` has already done `>`).
fn markdown_line_start(line: &str) -> String {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    let rest = &line[digits..];
    if digits > 0
        && (rest.starts_with(". ") || rest.starts_with(") ") || rest == "." || rest == ")")
    {
        return format!("{}\\{}", &line[..digits], rest);
    }
    match line.chars().next() {
        Some('#' | '-' | '+' | '=' | '|') => format!("\\{line}"),
        _ => line.to_string(),
    }
}

/// Plain text (e.g. alt text) as Markdown: escaped, with its line breaks
/// kept as hard breaks.
pub fn markdown_text(text: &str) -> String {
    text.trim()
        .lines()
        .map(|l| markdown_line_start(&markdown_escape(l.trim_end())))
        .collect::<Vec<_>>()
        .join("  \n")
}

/// A URL as a Markdown link destination: spaces, parentheses and angle
/// brackets percent-encoded, so that the destination ends where it should;
/// other whitespace dropped.
pub fn markdown_dest(url: &str) -> String {
    let mut dest = String::new();
    for c in url.chars() {
        match c {
            ' ' => dest.push_str("%20"),
            '(' => dest.push_str("%28"),
            ')' => dest.push_str("%29"),
            '<' => dest.push_str("%3C"),
            '>' => dest.push_str("%3E"),
            c if c.is_whitespace() => {}
            c => dest.push(c),
        }
    }
    dest
}

/// Post HTML as Markdown: paragraphs, hard line breaks (two spaces),
/// emphasis, code, strike-through and links. A link showing its own URL
/// (Mastodon shortens the text of those) becomes an autolink with the whole
/// URL; hashtags stay plain text, since their link may go anywhere.
pub fn to_markdown(html: &str) -> String {
    let mut out = String::new();
    // An open link: where its text starts in `out`, its text unescaped, and
    // its target.
    let mut link: Option<(usize, String, String)> = None;
    let mut line_start = true;
    walk(html, |ev| match ev {
        Ev::Text(t) => {
            if let Some((_, raw, _)) = &mut link {
                raw.push_str(t);
            }
            let escaped = markdown_escape(t);
            if line_start {
                let trimmed = escaped.trim_start();
                out.push_str(&markdown_line_start(trimmed));
                line_start = trimmed.is_empty();
            } else {
                out.push_str(&escaped);
            }
        }
        Ev::Newlines(n) => {
            let have = out.chars().rev().take_while(|&c| c == '\n').count();
            if have == 0 && n == 1 {
                out.push_str("  \n");
            } else if n.max(have) >= 2 && have < 2 {
                // A paragraph break: drop a hard break before it.
                while out.ends_with(' ') || out.ends_with('\n') {
                    out.pop();
                }
                out.push_str("\n\n");
            }
            line_start = true;
        }
        Ev::LinkStart(href) if hashtag_link(&href).is_some() => {}
        Ev::LinkStart(href) => link = Some((out.len(), String::new(), href)),
        Ev::LinkEnd => {
            let Some((start, raw, href)) = link.take() else {
                return;
            };
            let shown = raw.trim().trim_end_matches('…');
            let bare = href.split_once("://").map_or(href.as_str(), |(_, r)| r);
            if !shown.is_empty() && (href.starts_with(shown) || bare.starts_with(shown)) {
                out.truncate(start);
                out.push_str(&format!("<{}>", markdown_dest(&href)));
            } else if out.len() > start {
                out.insert(start, '[');
                out.push_str(&format!("]({})", markdown_dest(&href)));
            }
        }
        Ev::Open(t) | Ev::Close(t) => {
            out.push_str(match t {
                "b" => "**",
                "i" => "*",
                "tt" => "`",
                "s" => "~~",
                _ => "",
            });
            line_start = false;
        }
    });
    out.trim().to_string()
}

pub fn to_text(html: &str) -> String {
    let mut out = String::new();
    walk(html, |ev| match ev {
        Ev::Text(t) => out.push_str(t),
        Ev::Newlines(n) => {
            let have = out.chars().rev().take_while(|&c| c == '\n').count();
            for _ in have..n.max(have) {
                out.push('\n');
            }
        }
        _ => {}
    });
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ampersand_before_multibyte_text() {
        // Seen in a real post: a bare '&' followed by multi-byte characters
        // used to panic, slicing inside 'ƒ' while looking for ';'.
        assert_eq!(decode_entities("a &ƒƒƒƒƒƒƒ b"), "a &ƒƒƒƒƒƒƒ b");
        assert_eq!(decode_entities("&ééééé;"), "&ééééé;");
        assert_eq!(decode_entities("x &amp; ƒ"), "x & ƒ");
        assert_eq!(to_text("<p>Bob &ƒƒƒƒƒƒ</p>"), "Bob &ƒƒƒƒƒƒ");
    }

    #[test]
    fn mastodon_link() {
        let h = r#"<p>Hi <span class="h-card"><a href="https://x.y/@bob" class="u-url mention">@<span>bob</span></a></span> see <a href="https://example.com/very/long/path" rel="nofollow"><span class="invisible">https://</span><span class="ellipsis">example.com/very</span><span class="invisible">/long/path</span></a></p><p>a &amp; b<br>c</p>"#;
        assert_eq!(
            to_markup(h),
            "Hi <a href=\"https://x.y/@bob\" title=\"https://x.y/@bob\">@bob</a> see <a href=\"https://example.com/very/long/path\" title=\"https://example.com/very/long/path\">example.com/very…</a>\n\na &amp; b\nc"
        );
        assert_eq!(to_text(h), "Hi @bob see example.com/very…\n\na & b\nc");
    }

    #[test]
    fn hashtags_link_into_the_app() {
        // Mastodon's markup, and a bridged post's search link: both become
        // in-app links without a URL tooltip.
        let h = r#"<p><a href="https://x.y/tags/Rust" class="mention hashtag" rel="tag">#<span>Rust</span></a> <a href="https://bsky.app/search?q=%23caf%C3%A9">#café</a></p>"#;
        let m = to_markup(h);
        assert_eq!(
            m,
            "<a href=\"fedigoo-hashtag:Rust\">#Rust</a> <a href=\"fedigoo-hashtag:café\">#café</a>"
        );
        assert_eq!(hashtag_link("fedigoo-hashtag:Rust"), Some("Rust"));
        assert_eq!(hashtag_link("fedigoo-hashtag:"), None);
        assert_eq!(hashtag_link("https://x.y/tags/Rust"), None);
        // Not hashtags: issue numbers, spaces, other links.
        assert_eq!(
            to_markup(r#"<a href="https://g.h/i/40">#40</a> <a href="u">#a b</a>"#),
            "<a href=\"https://g.h/i/40\" title=\"https://g.h/i/40\">#40</a> <a href=\"u\" title=\"u\">#a b</a>"
        );
        assert_eq!(hashtag_text("#snake_case·x2"), Some("snake_case·x2"));
        assert_eq!(hashtag_text("#"), None);
    }

    #[test]
    fn markdown_from_post_html() {
        let h = r#"<p>Hi <span class="h-card"><a href="https://x.y/@bob" class="u-url mention">@<span>bob</span></a></span> see <a href="https://example.com/very/long/path" rel="nofollow"><span class="invisible">https://</span><span class="ellipsis">example.com/very</span><span class="invisible">/long/path</span></a></p><p>a &amp; <b>b</b><br>c_d *e* <a href="https://x.y/tags/Rust" class="mention hashtag" rel="tag">#<span>Rust</span></a></p>"#;
        assert_eq!(
            to_markdown(h),
            "Hi [@bob](https://x.y/@bob) see <https://example.com/very/long/path>\n\n\
             a & **b**  \nc\\_d \\*e\\* #Rust"
        );
        // Line starts that Markdown would take as structure.
        assert_eq!(
            to_markdown("<p>#1 thing</p><p>- not a list<br>2. nor this<br>+ this</p>"),
            "\\#1 thing\n\n\\- not a list  \n2\\. nor this  \n\\+ this"
        );
        // Code, strike-through, a link with other text, a ")" in its URL.
        assert_eq!(
            to_markdown(
                r#"<p><code>x</code> <del>y</del> <a href="https://e.x/a_(b)">the [doc]</a></p>"#
            ),
            "`x` ~~y~~ [the \\[doc\\]](https://e.x/a_%28b%29)"
        );
        assert_eq!(markdown_text("  one\n> two \n "), "one  \n\\> two");
        assert_eq!(
            markdown_dest("https://e.x/a b<c>"),
            "https://e.x/a%20b%3Cc%3E"
        );
    }

    #[test]
    fn link_title_escaped() {
        assert_eq!(
            to_markup(r#"<a href="https://e.x/?a=1&amp;b=2">here</a>"#),
            "<a href=\"https://e.x/?a=1&amp;b=2\" title=\"https://e.x/?a=1&amp;amp;b=2\">here</a>"
        );
    }

    #[test]
    fn abbreviates_long_posts_only() {
        assert_eq!(abbreviated_markup("<p>short</p>", 3, 10), None);
        // Over the limit: cut after a whole word, tags closed, "…" outside.
        assert_eq!(
            abbreviated_markup("<p>one <b>two three</b> four</p>", 11, 12).as_deref(),
            Some("one <b>two</b>…")
        );
        // A cut on a word boundary keeps the whole word.
        assert_eq!(
            abbreviated_markup("<p>one two three</p>", 7, 8).as_deref(),
            Some("one two…")
        );
        // A word longer than the rest of the budget is cut inside it.
        assert_eq!(
            abbreviated_markup("<p>abcdefghij</p>", 4, 5).as_deref(),
            Some("abcd…")
        );
        // Paragraph breaks count, and trailing ones are dropped.
        assert_eq!(
            abbreviated_markup("<p>ab</p><p>cd</p><p>ef</p>", 4, 5).as_deref(),
            Some("ab…")
        );
        assert_eq!(
            abbreviated_markup("<p>ab</p><p>cd</p><p>ef</p>", 6, 7).as_deref(),
            Some("ab\n\ncd…")
        );
        // Characters, not bytes; links closed before the "…".
        assert_eq!(
            abbreviated_markup(r#"<p>éé <a href="h">ŷŷŷ ŷŷŷ</a></p>"#, 6, 8).as_deref(),
            Some(r#"éé <a href="h" title="h">ŷŷŷ</a>…"#)
        );
        // Text ending exactly at the budget, with nothing after: not cut.
        assert_eq!(markup("<p>abcd</p>", 4), ("abcd".to_string(), false));
    }

    #[test]
    fn misnested() {
        assert_eq!(to_markup("<b><i>x</b>y</i>"), "<b><i>x</i></b><i>y</i>");
    }
}
