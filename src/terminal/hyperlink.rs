//! Links in the terminal, of two kinds:
//!
//! - OSC 8 hyperlinks: programs mark text as a link
//!   (`ESC ] 8 ; params ; URI ST text ESC ] 8 ; ; ST`) and alacritty stores
//!   the link on each cell it covers.
//! - URLs in plain text, such as the one `git push` prints to open a pull
//!   request: found by searching the text around the pointer.
//!
//! Hovering shows the destination, Ctrl+click (Cmd+click on macOS) opens it,
//! and the context menu can open or copy it.
//!
//! Links are always read from the grid at the moment they are used, never
//! kept: output that overwrites or clears cells, scrolling, resizing and
//! switching screens can't leave a stale link behind.

use super::{CellPosition, TerminalView};
use alacritty_terminal::{
    grid::Dimensions,
    index::{Boundary, Column, Direction, Line, Point as AlacPoint},
    term::{
        cell::{Cell, Flags, Hyperlink},
        search::{Match, RegexIter, RegexSearch},
        Term,
    },
};
use gpui_kit::{ClipboardItem, Context, Pixels, Point};
use std::{cell::RefCell, ops::RangeInclusive};

/// URL schemes Ctrl+click opens. Other links can still be copied.
const OPENABLE_SCHEMES: &[&str] = &["http", "https"];

/// A URL in plain text: `http://` or `https://` (the only ones opened), up to
/// the first character that can't be part of one or usually ends one in
/// running text: whitespace, controls, quotes, `<>`, backticks, `{}|\^`,
/// box-drawing and block characters (TUI borders), and CJK and full-width
/// punctuation (`。`, `、`, `「`, `（`), so a URL in Japanese text stops at
/// the sentence. Other non-ASCII characters, such as a Japanese page name in
/// a Wikipedia URL, are part of it.
///
/// All lowercase: alacritty matches case-insensitively only when the pattern
/// has no uppercase letter, and `HTTPS://` is a valid scheme.
const URL_PATTERN: &str = concat!(
    r#"https?://[^\s\x00-\x1f\x7f-\x9f<>"`{}|\\^"#,
    r"\u{2500}-\u{259f}",
    r"\u{3000}-\u{303f}\u{ff01}-\u{ff0f}\u{ff1a}-\u{ff20}\u{ff3b}-\u{ff40}\u{ff5b}-\u{ff65}",
    r"]+",
);

/// How far above and below the pointer a URL is searched for, on a line the
/// terminal wrapped: bounds the work done on every frame for a very long line.
const MAX_URL_LINES: i32 = 16;

thread_local! {
    /// The compiled search, with the caches it reuses between searches.
    static URL_SEARCH: RefCell<Option<RegexSearch>> =
        RefCell::new(RegexSearch::new(URL_PATTERN).ok());
}

/// A link on the screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Link {
    /// Marked by the program (OSC 8).
    Marked(Hyperlink),
    /// A URL found in plain text, on these cells.
    Found {
        uri: String,
        cells: RangeInclusive<AlacPoint>,
    },
}

impl Link {
    pub(crate) fn uri(&self) -> &str {
        match self {
            Link::Marked(link) => link.uri(),
            Link::Found { uri, .. } => uri,
        }
    }

    /// Whether `cell`, at grid `point`, shows part of this link.
    pub(crate) fn covers(&self, cell: &Cell, point: AlacPoint) -> bool {
        match self {
            Link::Marked(link) => cell.hyperlink().as_ref() == Some(link),
            Link::Found { cells, .. } => cells.contains(&point),
        }
    }
}

/// The grid point shown at `cell` of the screen, given how far the view is
/// scrolled back (lines above the screen are negative).
pub(crate) fn viewport_to_grid(cell: CellPosition, display_offset: usize) -> AlacPoint {
    AlacPoint::new(
        Line(cell.line as i32 - display_offset as i32),
        Column(cell.column),
    )
}

/// `point` if it is in the grid, moved from the right half of a wide
/// character to the character's own cell.
fn in_grid<T>(term: &Term<T>, point: AlacPoint) -> Option<AlacPoint> {
    let grid = term.grid();
    if point.line < grid.topmost_line()
        || point.line > grid.bottommost_line()
        || point.column.0 >= grid.columns()
    {
        return None;
    }
    if grid[point].flags.contains(Flags::WIDE_CHAR_SPACER) && point.column.0 > 0 {
        return Some(AlacPoint::new(point.line, point.column - 1));
    }
    Some(point)
}

/// The link at `point`: one the program marked, else a URL in the text.
pub(crate) fn link_at_point<T>(term: &Term<T>, point: AlacPoint) -> Option<Link> {
    hyperlink_at(term, point)
        .map(Link::Marked)
        .or_else(|| url_at(term, point))
}

/// The OSC 8 link on the cell at `point`, if any.
pub(crate) fn hyperlink_at<T>(term: &Term<T>, point: AlacPoint) -> Option<Hyperlink> {
    let point = in_grid(term, point)?;
    term.grid()[point].hyperlink()
}

/// The plain-text URL covering `point`, if any. The URL may continue on the
/// lines the terminal wrapped it onto, but never past a line break.
pub(crate) fn url_at<T>(term: &Term<T>, point: AlacPoint) -> Option<Link> {
    let point = in_grid(term, point)?;
    // Most cells under the pointer are blank: nothing to search.
    if term.grid()[point].c.is_whitespace() {
        return None;
    }
    let start = term
        .line_search_left(point)
        .max(AlacPoint::new(point.line - MAX_URL_LINES, Column(0)));
    let end = term.line_search_right(point).min(AlacPoint::new(
        point.line + MAX_URL_LINES,
        term.last_column(),
    ));
    URL_SEARCH.with_borrow_mut(|search| {
        let found = RegexIter::new(start, end, Direction::Right, term, search.as_mut()?)
            .take_while(|cells| *cells.start() <= point)
            .find(|cells| cells.contains(&point))?;
        trimmed(term, found).filter(|link| link.covers(&term.grid()[point], point))
    })
}

/// The URL in `cells`, without the punctuation that ends a sentence or
/// encloses the URL around it: `(see https://a.example/x).` links to
/// `https://a.example/x`, but `https://en.wikipedia.org/wiki/Rust_(language)`
/// keeps its balanced parenthesis. `None` if what's left isn't a URL to open.
fn trimmed<T>(term: &Term<T>, cells: Match) -> Option<Link> {
    let (start, mut end) = cells.into_inner();
    let mut uri = term.bounds_to_string(start, end);
    while let Some(last) = uri.chars().last() {
        let unbalanced = |open: char, close: char| {
            last == close && uri.matches(close).count() > uri.matches(open).count()
        };
        let trailing = matches!(last, '.' | ',' | ':' | ';' | '!' | '?' | '\'' | '*')
            || unbalanced('(', ')')
            || unbalanced('[', ']');
        if !trailing {
            break;
        }
        // Each of these takes one cell.
        uri.pop();
        end = end.sub(term, Boundary::Grid, 1);
        // Back over the blank cell a wide character left at the end of the
        // line it didn't fit on.
        if term.grid()[end]
            .flags
            .contains(Flags::LEADING_WIDE_CHAR_SPACER)
        {
            end = end.sub(term, Boundary::Grid, 1);
        }
    }
    openable_url(&uri)?;
    Some(Link::Found {
        uri,
        cells: start..=end,
    })
}

/// The URL to open for a link, normalized: only absolute HTTP(S) URLs with a
/// host. Anything else (`file:`, `javascript:`, malformed text) isn't opened.
pub(crate) fn openable_url(uri: &str) -> Option<String> {
    // The URL parser would quietly strip surrounding spaces and control
    // characters; a link containing any is refused instead.
    if uri.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let url = url::Url::parse(uri).ok()?;
    (OPENABLE_SCHEMES.contains(&url.scheme()) && url.host().is_some()).then(|| url.into())
}

impl TerminalView {
    /// The link under the pointer at `position`, read from `term` (which the
    /// caller has locked).
    pub(crate) fn link_in<T>(&self, term: &Term<T>, position: Point<Pixels>) -> Option<Link> {
        let grid = term.grid();
        let (cell, _) = self.cell_in(position, grid.columns(), grid.screen_lines())?;
        link_at_point(term, viewport_to_grid(cell, grid.display_offset()))
    }

    pub(crate) fn link_at(&self, position: Point<Pixels>) -> Option<Link> {
        self.link_in(&self.term.lock(), position)
    }

    /// Track the pointer for the link preview; redraws when the link under
    /// it changes. `None` when the pointer left the terminal.
    pub(crate) fn update_link_hover(
        &mut self,
        position: Option<Point<Pixels>>,
        cx: &mut Context<Self>,
    ) {
        self.hover_position = position;
        let link = position.and_then(|position| self.link_at(position));
        if link != self.hovered_link {
            self.hovered_link = link;
            cx.notify();
        }
    }

    /// Open `link` in the default browser, if it is an HTTP(S) URL.
    pub(crate) fn open_link(link: &Link, cx: &mut Context<Self>) -> bool {
        match openable_url(link.uri()) {
            Some(url) => {
                cx.open_url(&url);
                true
            }
            None => false,
        }
    }

    pub(crate) fn copy_link(link: &Link, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(link.uri().to_string()));
    }
}

#[cfg(test)]
mod tests {
    use super::super::{SimpleDimensions, TerminalEventProxy};
    use super::*;
    use alacritty_terminal::{
        grid::Scroll,
        term::{Config, Term},
        vte::ansi,
    };
    use futures::channel::mpsc;

    fn term(columns: usize, lines: usize) -> Term<TerminalEventProxy> {
        let (tx, _rx) = mpsc::unbounded();
        let config = Config {
            scrolling_history: 100,
            ..Config::default()
        };
        Term::new(
            config,
            &SimpleDimensions::new(columns, lines),
            TerminalEventProxy { tx },
        )
    }

    fn feed(term: &mut Term<TerminalEventProxy>, bytes: &[u8]) {
        ansi::Processor::<ansi::StdSyncHandler>::new().advance(term, bytes);
    }

    /// The link's URI on the screen cell (line, column), as the pointer sees it.
    fn uri_at(term: &Term<TerminalEventProxy>, line: usize, column: usize) -> Option<String> {
        let point = viewport_to_grid(CellPosition { line, column }, term.grid().display_offset());
        hyperlink_at(term, point).map(|link| link.uri().to_string())
    }

    fn link(uri: &str, text: &str) -> String {
        format!("\x1b]8;;{uri}\x1b\\{text}\x1b]8;;\x1b\\")
    }

    const EXAMPLE: &str = "https://example.com";

    #[test]
    fn finds_the_link_under_its_text_only() {
        let mut term = term(20, 4);
        feed(
            &mut term,
            b"\x1b]8;id=zzy-test;https://example.com\x1b\\Open example\x1b]8;;\x1b\\\r\n",
        );
        for column in 0.."Open example".len() {
            assert_eq!(uri_at(&term, 0, column).as_deref(), Some(EXAMPLE));
        }
        assert_eq!(uri_at(&term, 0, 12), None);
        assert_eq!(uri_at(&term, 1, 0), None);
    }

    #[test]
    fn overwritten_and_erased_cells_lose_the_link() {
        let mut term = term(20, 4);
        feed(&mut term, link(EXAMPLE, "Open example").as_bytes());
        feed(&mut term, b"\rplain");
        assert_eq!(uri_at(&term, 0, 0), None);
        assert_eq!(uri_at(&term, 0, 5), Some(EXAMPLE.into()));
        feed(&mut term, b"\x1b[2K");
        assert_eq!(uri_at(&term, 0, 5), None);
    }

    #[test]
    fn both_halves_of_a_wide_character_are_the_link() {
        let mut term = term(20, 4);
        feed(&mut term, link(EXAMPLE, "月x").as_bytes());
        assert_eq!(uri_at(&term, 0, 0), Some(EXAMPLE.into()));
        assert_eq!(uri_at(&term, 0, 1), Some(EXAMPLE.into()));
        assert_eq!(uri_at(&term, 0, 2), Some(EXAMPLE.into()));
    }

    #[test]
    fn links_scroll_into_the_scrollback() {
        let mut term = term(20, 3);
        feed(&mut term, link(EXAMPLE, "link").as_bytes());
        feed(&mut term, b"\r\n1\r\n2\r\n3");
        // The link line went into the history: not on the screen any more.
        assert!((0..3).all(|line| uri_at(&term, line, 0).is_none()));
        // Scrolled back, the top line of the view is the link again.
        term.scroll_display(Scroll::Delta(1));
        assert_eq!(uri_at(&term, 0, 0), Some(EXAMPLE.into()));
        assert_eq!(uri_at(&term, 1, 0), None);
    }

    #[test]
    fn a_full_screen_program_repaints_links_in_place() {
        let mut term = term(20, 4);
        feed(&mut term, link(EXAMPLE, "shell").as_bytes());
        // Alternate screen, a labeled link at the top, then repainted with
        // another destination, then plain text.
        feed(&mut term, b"\x1b[?1049h\x1b[H");
        assert_eq!(uri_at(&term, 0, 0), None);
        feed(&mut term, link("https://a.example", "[item]").as_bytes());
        assert_eq!(uri_at(&term, 0, 0), Some("https://a.example".into()));
        feed(&mut term, b"\x1b[H");
        feed(&mut term, link("https://b.example", "[item]").as_bytes());
        assert_eq!(uri_at(&term, 0, 3), Some("https://b.example".into()));
        feed(&mut term, b"\x1b[H[item]");
        assert_eq!(uri_at(&term, 0, 3), None);
        // Leaving the program shows the shell's screen and its own link.
        feed(&mut term, b"\x1b[?1049l");
        assert_eq!(uri_at(&term, 0, 0), Some(EXAMPLE.into()));
    }

    #[test]
    fn resizing_keeps_links_on_their_text() {
        let mut term = term(20, 4);
        feed(
            &mut term,
            format!("abcdefghij{}", link(EXAMPLE, "link")).as_bytes(),
        );
        term.resize(SimpleDimensions::new(8, 4));
        // Columns past the new width hold nothing.
        assert_eq!(uri_at(&term, 0, 12), None);
        // Rewrapped: "abcdefgh" moves into the scrollback, the cursor's row
        // "ijlink" stays on screen, its link still on "link" only.
        assert_eq!(uri_at(&term, 0, 1), None);
        assert_eq!(uri_at(&term, 0, 2), Some(EXAMPLE.into()));
        assert_eq!(uri_at(&term, 0, 5), Some(EXAMPLE.into()));
        assert_eq!(uri_at(&term, 0, 6), None);
        term.scroll_display(Scroll::Delta(1));
        assert!((0..8).all(|column| uri_at(&term, 0, column).is_none()));
    }

    /// The link found on the screen cell (line, column), of either kind.
    fn link_on(term: &Term<TerminalEventProxy>, line: usize, column: usize) -> Option<Link> {
        let point = viewport_to_grid(CellPosition { line, column }, term.grid().display_offset());
        link_at_point(term, point)
    }

    fn found_at(term: &Term<TerminalEventProxy>, line: usize, column: usize) -> Option<String> {
        match link_on(term, line, column)? {
            Link::Found { uri, .. } => Some(uri),
            Link::Marked(_) => panic!("expected a URL found in the text"),
        }
    }

    /// The URL found on the first line, hovering each column of `text`.
    fn found_in(text: &str) -> Vec<Option<String>> {
        let mut term = term(80, 4);
        feed(&mut term, text.as_bytes());
        (0..text.chars().count())
            .map(|column| found_at(&term, 0, column))
            .collect()
    }

    #[test]
    fn finds_the_url_git_prints_for_a_pull_request() {
        let mut term = term(80, 6);
        feed(
            &mut term,
            b"remote: Create a pull request for 'feat' on GitHub by visiting:\r\n\
              remote:      https://github.com/kivutar/zzy/pull/new/feat\r\n\
              remote:\r\n",
        );
        let url = "https://github.com/kivutar/zzy/pull/new/feat";
        let first = "remote:      ".len();
        for column in first..first + url.len() {
            assert_eq!(found_at(&term, 1, column).as_deref(), Some(url), "{column}");
        }
        assert_eq!(found_at(&term, 1, first - 1), None);
        assert_eq!(found_at(&term, 1, first + url.len()), None);
        assert_eq!(found_at(&term, 1, 0), None);
        assert!((0..63).all(|column| found_at(&term, 0, column).is_none()));
    }

    #[test]
    fn a_wrapped_url_is_one_link_but_a_line_break_ends_it() {
        let mut term = term(20, 6);
        // 32 characters: wraps onto a second line.
        feed(&mut term, b"$ https://a.example/0123456789ab\r\nnext");
        let url = "https://a.example/0123456789ab";
        assert_eq!(found_at(&term, 0, 2).as_deref(), Some(url));
        assert_eq!(found_at(&term, 1, 0).as_deref(), Some(url));
        assert_eq!(found_at(&term, 1, 11).as_deref(), Some(url));
        assert_eq!(found_at(&term, 1, 12), None);
        // The next line isn't part of it.
        assert_eq!(found_at(&term, 2, 0), None);
        let Some(Link::Found { cells, .. }) = link_on(&term, 1, 3) else {
            panic!("no link");
        };
        assert_eq!(
            cells,
            AlacPoint::new(Line(0), Column(2))..=AlacPoint::new(Line(1), Column(11))
        );
    }

    #[test]
    fn leaves_out_the_punctuation_around_a_url() {
        let url = |text: &str, column: usize| found_in(text)[column].clone();
        let x = Some("https://a.example/x".to_string());
        assert_eq!(url("(see https://a.example/x).", 6), x);
        assert_eq!(url("(see https://a.example/x).", 24), None);
        assert_eq!(url("Done: https://a.example/x.", 8), x);
        assert_eq!(url("https://a.example/x, then", 0), x);
        assert_eq!(url("[docs](https://a.example/x)", 8), x);
        assert_eq!(url("<https://a.example/x>", 1), x);
        assert_eq!(url("\"https://a.example/x\"", 1), x);
        assert_eq!(url("'https://a.example/x'", 1), x);
        assert_eq!(url("`https://a.example/x`", 1), x);
        assert_eq!(url("**https://a.example/x**", 2), x);
        assert_eq!(
            url("https://en.wikipedia.org/wiki/Rust_(language).", 0).as_deref(),
            Some("https://en.wikipedia.org/wiki/Rust_(language)")
        );
        assert_eq!(
            url("https://a.example/?q=1&r=a:b#top!", 0).as_deref(),
            Some("https://a.example/?q=1&r=a:b#top")
        );
    }

    #[test]
    fn a_url_in_japanese_text_stops_at_its_punctuation() {
        let mut term = term(80, 4);
        feed(
            &mut term,
            "詳細はhttps://ja.wikipedia.org/wiki/日本。次へ（https://a.example/x）".as_bytes(),
        );
        let url = "https://ja.wikipedia.org/wiki/日本";
        // "詳細は" takes six cells.
        assert_eq!(found_at(&term, 0, 6).as_deref(), Some(url));
        // Both halves of the wide characters in the URL.
        let ni = 6 + "https://ja.wikipedia.org/wiki/".len();
        for column in ni..ni + 4 {
            assert_eq!(found_at(&term, 0, column).as_deref(), Some(url), "{column}");
        }
        assert_eq!(found_at(&term, 0, ni + 4), None);
        let second = ni + 4 + 2 + 4 + 2;
        assert_eq!(
            found_at(&term, 0, second).as_deref(),
            Some("https://a.example/x")
        );
    }

    #[test]
    fn a_url_in_a_tui_box_stops_at_the_border() {
        assert_eq!(
            found_in("│https://a.example/x│ ┃https://b.example┃")[1].as_deref(),
            Some("https://a.example/x")
        );
        assert_eq!(
            found_in("│https://a.example/x│ ┃https://b.example┃")[23].as_deref(),
            Some("https://b.example")
        );
    }

    #[test]
    fn finds_only_http_urls() {
        for text in [
            "ftp://a.example/x",
            "file:///etc/passwd",
            "a.example/x",
            "www.a.example",
            "https://",
            "https://.",
            "javascript:alert(1)",
        ] {
            assert!(found_in(text).iter().all(Option::is_none), "{text}");
        }
        assert_eq!(
            found_in("HTTPS://A.EXAMPLE/X")[0].as_deref(),
            Some("HTTPS://A.EXAMPLE/X")
        );
        assert_eq!(
            found_in("xhttps://a.example")[1].as_deref(),
            Some("https://a.example")
        );
    }

    #[test]
    fn a_marked_link_wins_over_the_url_it_shows() {
        let mut term = term(40, 4);
        feed(
            &mut term,
            format!(
                "{} https://b.example",
                link(EXAMPLE, "https://shown.example")
            )
            .as_bytes(),
        );
        assert_eq!(
            link_on(&term, 0, 0).map(|link| link.uri().to_string()),
            Some(EXAMPLE.into())
        );
        assert_eq!(found_at(&term, 0, 23).as_deref(), Some("https://b.example"));
    }

    #[test]
    fn urls_are_found_in_the_scrollback() {
        let mut term = term(30, 3);
        feed(&mut term, b"https://a.example/x\r\n1\r\n2\r\n3");
        assert!((0..3).all(|line| found_at(&term, line, 0).is_none()));
        term.scroll_display(Scroll::Delta(1));
        assert_eq!(
            found_at(&term, 0, 0).as_deref(),
            Some("https://a.example/x")
        );
    }

    #[test]
    fn the_underline_covers_the_url_only() {
        let mut term = term(40, 4);
        feed(&mut term, b"see https://a.example/x.");
        let link = link_on(&term, 0, 4).expect("a link");
        let covered: Vec<_> = (0..24)
            .filter(|&column| {
                let point = AlacPoint::new(Line(0), Column(column));
                link.covers(&term.grid()[point], point)
            })
            .collect();
        assert_eq!(covered, (4..23).collect::<Vec<_>>());
    }

    #[test]
    fn opens_only_http_urls() {
        assert_eq!(
            openable_url(EXAMPLE).as_deref(),
            Some("https://example.com/")
        );
        assert_eq!(
            openable_url("HTTP://Example.com/a?b=c").as_deref(),
            Some("http://example.com/a?b=c")
        );
        for uri in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "ftp://example.com",
            "https://",
            "example.com",
            " https://example.com",
            "https://example.com/a b",
            "https://example.com/\n",
            "",
        ] {
            assert_eq!(openable_url(uri), None, "{uri:?}");
        }
    }
}
