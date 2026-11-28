use super::hyperlink::openable_url;
use super::{
    glyphs, input::selection_columns, viewport_start, BufferSnapshot, RunKind, TerminalEventProxy,
    TerminalView,
};
use crate::colors::{palette_for, theme_selection, Palette};
use crate::keybinds::{self, Action};
use crate::settings::ScrollbarVisibility;
use crate::theme::ThemeChoice;
use alacritty_terminal::{
    grid::Dimensions,
    index::{Column, Line},
    term::cell::{Flags, Hyperlink},
    term::Term,
    vte::ansi,
};
use gpui_kit::component::{
    h_flex,
    kbd::Kbd,
    menu::{ContextMenuExt, PopupMenuItem},
    v_flex, ActiveTheme,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    canvas, div, fill, font, point, px, relative, size, Bounds, Context, DispatchPhase, Entity,
    FontFeatures, FontStyle, FontWeight, Hsla, InteractiveElement, IntoElement, Keystroke,
    MouseButton, MouseExitEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Render, SharedString,
    StatefulInteractiveElement, StrikethroughStyle, Styled, TextAlign, TextRun, UnderlineStyle,
    Window,
};

pub const DEFAULT_COLS: usize = 80;
pub const DEFAULT_ROWS: usize = 24;
pub const DEFAULT_CELL_WIDTH: f32 = 8.0;
pub const DEFAULT_CELL_HEIGHT: f32 = 24.0;
pub const DEFAULT_FONT_SIZE: f32 = 15.0;

const FIRST_UNGROUPED: char = '\u{0500}';
const CONTEXTUAL_SCRIPTS: std::ops::RangeInclusive<char> = '\u{0590}'..='\u{0dff}';

/// Cell attributes drawn as text styles; the others only affect colors.
const TEXT_STYLE: Flags = Flags::BOLD
    .union(Flags::ITALIC)
    .union(Flags::ALL_UNDERLINES)
    .union(Flags::STRIKEOUT);

impl TerminalView {
    pub(super) fn buffer_segments_for_term(
        term: &Term<TerminalEventProxy>,
        theme: ThemeChoice,
        bold_is_bright: bool,
        min_contrast: f32,
        start_line: usize,
        end_line: usize,
        // The link under the pointer: its cells are underlined.
        hovered_link: Option<&Hyperlink>,
    ) -> BufferSnapshot {
        let content = term.renderable_content();
        let palette =
            Palette::new(content.colors, palette_for(theme)).with_min_contrast(min_contrast);
        let cursor = content.cursor;
        let grid_ref = term.grid();
        let total_lines = grid_ref.total_lines();
        let clamped_end = end_line.min(total_lines);
        let clamped_start = start_line.min(clamped_end);
        let screen_lines = grid_ref.screen_lines();
        let history_size = total_lines.saturating_sub(screen_lines);
        let cols = grid_ref.columns();
        let mut cursor_position = None;

        let mut segments = Vec::with_capacity(clamped_end - clamped_start);
        for line_idx in clamped_start..clamped_end {
            let grid_line = Line(line_idx as i32 - history_size as i32);
            let mut runs: Vec<super::CellRender> = Vec::new();
            for col_idx in 0..cols {
                let cell = &grid_ref[grid_line][Column(col_idx)];
                // The right half of a wide character: covered by that character's run.
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                let wide = cell.flags.contains(Flags::WIDE_CHAR);
                let (fg, bg) = palette.fg_bg(cell, bold_is_bright);
                let is_cursor = cursor.point.line == grid_line
                    && cursor.point.column == Column(col_idx)
                    && cursor.shape != ansi::CursorShape::Hidden;
                let mut style = cell.flags & TEXT_STYLE;
                if hovered_link.is_some() && cell.hyperlink().as_ref() == hovered_link {
                    style |= Flags::UNDERLINE;
                }
                if is_cursor {
                    cursor_position = Some(super::CellPosition {
                        line: line_idx,
                        column: col_idx,
                    });
                }

                let kind = if glyphs::is_builtin(cell.c) {
                    RunKind::Builtin
                } else if wide
                    || (cell.c >= FIRST_UNGROUPED && !CONTEXTUAL_SCRIPTS.contains(&cell.c))
                {
                    RunKind::Single
                } else {
                    RunKind::Text
                };

                // Extend the current run when the style matches; wide characters
                // always get a run of their own, exactly two cells wide.
                let extends = runs.last().is_some_and(|run| {
                    kind != RunKind::Single
                        && run.kind == kind
                        && run.cells == run.text.chars().count()
                        && run.fg == fg
                        && run.bg == bg
                        && run.is_cursor == is_cursor
                        && run.style == style
                });
                if !extends {
                    runs.push(super::CellRender {
                        text: String::new(),
                        column: col_idx,
                        cells: 0,
                        fg,
                        bg,
                        is_cursor,
                        style,
                        kind,
                    });
                }
                let run = runs.last_mut().expect("a run was just ensured");
                run.text.push(if cell.c == '\t' { ' ' } else { cell.c });
                if let Some(extra) = cell.zerowidth() {
                    run.text.extend(extra.iter());
                }
                run.cells += if wide { 2 } else { 1 };
            }
            segments.push(runs);
        }

        BufferSnapshot {
            segments_by_line: segments,
            palette,
            columns: cols,
            start_line: clamped_start,
            cursor_shape: cursor.shape,
            cursor_position,
        }
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.update_cell_metrics(window, cx);

        // One consistent snapshot under a single lock: the PTY thread may be
        // parsing more output concurrently.
        let (buffer, selection, history, hovered_link) = {
            let term = self.term.lock();
            // The link under the pointer, as the grid holds it now: output,
            // scrolling or a resize may have changed it since the pointer moved.
            let hovered_link = self
                .hover_position
                .and_then(|position| self.link_in(&term, position));
            // The visible screen, starting at alacritty's display offset.
            let start = viewport_start(&term);
            let buffer = Self::buffer_segments_for_term(
                &term,
                self.theme,
                self.settings.bold_text.bright_colors(),
                self.settings.minimum_contrast,
                start,
                start + term.grid().screen_lines(),
                hovered_link.as_ref(),
            );
            let selection = term.selection.as_ref().and_then(|s| s.to_range(&term));
            let grid = term.grid();
            (
                buffer,
                selection,
                grid.total_lines().saturating_sub(grid.screen_lines()),
                hovered_link,
            )
        };
        self.hovered_link = hovered_link.clone();
        let palette = buffer.palette;
        let cursor_shape = buffer.cursor_shape;
        let block_cursor = matches!(
            cursor_shape,
            ansi::CursorShape::Block | ansi::CursorShape::HollowBlock
        );
        let cursor_position = buffer.cursor_position.filter(|_| self.cursor_visible);
        let cell_height = self.cell_height;
        let view = cx.entity();
        let (selection_background, selection_text) = theme_selection(self.theme);
        let selection_background = Hsla::from(selection_background);
        let selection_text = selection_text.map(Hsla::from);

        let mut lines_view = v_flex()
            .id("terminal-lines")
            .w_full()
            .when_some(self.error.clone(), |this, err| this.child(div().child(err)));

        for (idx, segments) in buffer.segments_by_line.into_iter().enumerate() {
            let line = buffer.start_line + idx;
            // Runs are absolutely positioned, so the row gets its height explicitly.
            let mut line_row = div()
                .id(("line", line as u32))
                .relative()
                .w_full()
                .h(px(cell_height));

            // Selections are in alacritty grid lines (negative = scrollback).
            let grid_line = Line(line as i32 - history as i32);
            let selected = selection
                .as_ref()
                .and_then(|range| selection_columns(range, grid_line, buffer.columns));
            let selected_text = |column: usize| {
                selection_text.filter(|_| {
                    selected.is_some_and(|(start, end)| (start..=end).contains(&column))
                })
            };
            let mut cursor_background = None;

            // Each run is placed at its column with its exact width, so the text
            // stays on the cell grid that selection, cursor and mouse use.
            let mut row = RowPaint::default();
            let room_after: Vec<bool> = (0..segments.len())
                .map(|i| {
                    segments
                        .get(i + 1)
                        .is_none_or(|next| next.text.starts_with(' '))
                })
                .collect();
            for (seg, room) in segments.into_iter().zip(room_after) {
                let under_block_cursor = seg.is_cursor && block_cursor && self.cursor_visible;
                let (fg, bg) = if under_block_cursor {
                    (palette.cursor_color(), palette.cursor_bg())
                } else {
                    (seg.fg, seg.bg)
                };
                let color = Hsla::from(fg);
                if bg != palette.default_bg {
                    let background = (seg.column, seg.cells, Hsla::from(bg));
                    row.backgrounds.push(background);
                    if under_block_cursor {
                        cursor_background = Some(background);
                    }
                }
                let selected_text =
                    |column: usize| selected_text(column).filter(|_| !under_block_cursor);
                let mut text = seg.text;
                if seg.kind == RunKind::Builtin {
                    row.builtins.extend(text.chars().enumerate().map(|(i, c)| {
                        let column = seg.column + i;
                        (column, c, selected_text(column).unwrap_or(color))
                    }));
                    text = " ".repeat(seg.cells);
                }
                let decorated = seg
                    .style
                    .intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT);
                if !decorated && text.chars().all(|c| c == ' ') {
                    continue;
                }
                let font_size = (seg.kind == RunKind::Single && !room)
                    .then(|| self.fitting_font_size(&text, seg.cells, window))
                    .flatten()
                    .unwrap_or(self.font_size);
                let mut run_font = font(self.settings.font_family.clone());
                run_font.features = FontFeatures::disable_ligatures();
                if seg.style.contains(Flags::BOLD) && self.settings.bold_text.bold_font() {
                    run_font.weight = FontWeight::BOLD;
                }
                if seg.style.contains(Flags::ITALIC) {
                    run_font.style = FontStyle::Italic;
                }
                let run = TextRun {
                    len: text.len(),
                    font: run_font,
                    color,
                    background_color: None,
                    underline: seg.style.intersects(Flags::ALL_UNDERLINES).then(|| {
                        UnderlineStyle {
                            thickness: px(1.),
                            color: Some(color),
                            wavy: seg.style.contains(Flags::UNDERCURL),
                        }
                    }),
                    strikethrough: seg.style.contains(Flags::STRIKEOUT).then(|| {
                        StrikethroughStyle {
                            thickness: px(1.),
                            color: Some(color),
                        }
                    }),
                };
                let per_cell = seg.kind != RunKind::Single
                    && !text.chars().any(|c| CONTEXTUAL_SCRIPTS.contains(&c));
                let pieces = if per_cell {
                    cell_clusters(&text, seg.cells)
                } else {
                    vec![text.as_str()]
                };
                for (offset, piece) in pieces.into_iter().enumerate() {
                    if !decorated && piece == " " {
                        continue;
                    }
                    let mut run = TextRun {
                        len: piece.len(),
                        ..run.clone()
                    };
                    if let Some(color) = selected_text(seg.column + offset) {
                        run.color = color;
                        if let Some(underline) = run.underline.as_mut() {
                            underline.color = Some(color);
                        }
                        if let Some(strikethrough) = run.strikethrough.as_mut() {
                            strikethrough.color = Some(color);
                        }
                    }
                    let piece = SharedString::from(piece.to_string());
                    row.texts.push((seg.column + offset, piece, font_size, run));
                }
            }
            if let Some((start, end)) = selected {
                row.backgrounds
                    .push((start, end - start + 1, selection_background));
                row.backgrounds.extend(cursor_background);
            }
            line_row = line_row.child(row.into_element(self.cell_width, cell_height));

            // Thin cursors are drawn on top of the glyphs.
            if let Some(pos) = cursor_position.filter(|pos| pos.line == line) {
                let left = pos.column as f32 * self.cell_width;
                let bar = match cursor_shape {
                    ansi::CursorShape::Beam => Some((
                        left,
                        0.0,
                        (self.cell_width * 0.12).round().max(1.0),
                        cell_height,
                    )),
                    ansi::CursorShape::Underline => {
                        let height = (cell_height * 0.15).clamp(1.0, 3.0);
                        Some((left, cell_height - height, self.cell_width, height))
                    }
                    _ => None,
                };
                if let Some((left, top, w, h)) = bar {
                    line_row = line_row.child(
                        div()
                            .absolute()
                            .left(px(left))
                            .top(px(top))
                            .w(px(w))
                            .h(px(h))
                            .bg(palette.cursor_bg()),
                    );
                }
            }

            lines_view = lines_view.child(line_row);
        }
        let content = div()
            .id("terminal-content")
            .size_full()
            .overflow_hidden()
            .font_family(self.settings.font_family.clone())
            .text_size(px(self.font_size))
            .line_height(px(cell_height))
            .whitespace_nowrap()
            // A link under the pointer can be opened (Ctrl+click).
            .map(|this| {
                if hovered_link.is_some() {
                    this.cursor_pointer()
                } else {
                    this.cursor_text()
                }
            })
            .on_hover(cx.listener(|view, hovered: &bool, _, cx| {
                if !*hovered {
                    view.update_link_hover(None, cx);
                }
            }))
            // Wheel: mouse reporting, alternate scroll, zoom, or scrollback.
            .on_scroll(cx.listener(Self::handle_scroll))
            // Inside the container so mouse reporting runs before selection
            // and the context menu, which it suppresses while active.
            .on_any_mouse_down(cx.listener(Self::report_mouse_down))
            .on_mouse_move(cx.listener(Self::report_mouse_move))
            .child(
                canvas(
                    {
                        let view = view.clone();
                        move |bounds, _, cx| {
                            view.update(cx, |view, cx| view.record_bounds(bounds, cx));
                        }
                    },
                    {
                        let view = view.clone();
                        move |_, _, window, _| follow_drags(view, window)
                    },
                )
                .absolute()
                .size_full(),
            )
            .child(lines_view);

        div()
            .id("terminal-view")
            .flex_1()
            .size_full()
            .relative()
            .track_focus(&self.focus_handle)
            .focusable()
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::handle_mouse_down))
            .child(content)
            .children(self.render_scrollbar(cx))
            .children(self.render_link_preview(hovered_link.as_ref(), cx))
            .when(self.bell_flash_visible(), |this| {
                this.child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(Hsla::from(palette.default_fg).opacity(0.15)),
                )
            })
            .context_menu(move |menu, _window, cx| {
                let bindings = view.read(cx).settings.keybinds.clone();
                let keys = |action: Action| keybinds::keys_for(&bindings, &action);
                let (focus_handle, has_selection, link) = {
                    let view = view.read(cx);
                    (
                        view.focus_handle.clone(),
                        view.has_selection(),
                        view.context_link.clone(),
                    )
                };
                let can_paste = cx
                    .read_from_clipboard()
                    .and_then(|item| item.text())
                    .is_some();
                let entry =
                    |label, keys, enabled, action| menu_entry(&view, label, keys, enabled, action);

                let mut menu = menu.action_context(focus_handle);
                // Right-clicked on a link: its actions first.
                if let Some(link) = link {
                    let can_open = openable_url(link.uri()).is_some();
                    let copied = link.clone();
                    menu = menu
                        .item(entry(
                            "menu.open_link",
                            None,
                            can_open,
                            Box::new(move |_, cx| {
                                TerminalView::open_link(&link, cx);
                            }),
                        ))
                        .item(entry(
                            "menu.copy_link",
                            None,
                            true,
                            Box::new(move |_, cx| TerminalView::copy_link(&copied, cx)),
                        ))
                        .separator();
                }
                menu.item(entry(
                    "menu.copy",
                    keys(Action::Copy),
                    has_selection,
                    Box::new(|view, cx| {
                        view.copy_selection_to_clipboard(cx);
                    }),
                ))
                .item(entry(
                    "menu.paste",
                    keys(Action::Paste),
                    can_paste,
                    Box::new(|view, cx| {
                        view.paste_from_clipboard(cx);
                    }),
                ))
                .item(entry(
                    "menu.select_all",
                    keys(Action::SelectAll),
                    true,
                    Box::new(|view, cx| {
                        if view.select_all() {
                            cx.notify();
                        }
                    }),
                ))
                .item(entry(
                    "menu.select_none",
                    keys(Action::SelectNone),
                    has_selection,
                    Box::new(|view, cx| {
                        if view.clear_selection() {
                            cx.notify();
                        }
                    }),
                ))
            })
    }
}

fn follow_drags(view: Entity<TerminalView>, window: &mut Window) {
    let moved = view.clone();
    let exited = view.clone();
    window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
        if phase == DispatchPhase::Capture {
            exited.update(cx, |view, _| view.handle_pointer_lost());
        }
    });
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if phase == DispatchPhase::Capture {
            moved.update(cx, |view, cx| view.handle_drag_move(event, window, cx));
        }
    });
    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
        if phase == DispatchPhase::Capture {
            view.update(cx, |view, cx| {
                view.report_mouse_up(event, window, cx);
                view.handle_mouse_up(event, window, cx);
            });
        }
    });
}

fn cell_clusters(text: &str, cells: usize) -> Vec<&str> {
    let mut starts: Vec<usize> = text.char_indices().map(|(i, _)| i).take(cells).collect();
    starts.push(text.len());
    starts.windows(2).map(|w| &text[w[0]..w[1]]).collect()
}

#[derive(Default)]
struct RowPaint {
    backgrounds: Vec<(usize, usize, Hsla)>,
    texts: Vec<(usize, SharedString, f32, TextRun)>,
    builtins: Vec<(usize, char, Hsla)>,
}

impl RowPaint {
    fn into_element(self, cell_width: f32, cell_height: f32) -> impl IntoElement {
        canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                let at = |column: usize| {
                    point(bounds.left() + px(column as f32 * cell_width), bounds.top())
                };
                for &(column, cells, color) in &self.backgrounds {
                    let end = at(column + cells).x;
                    window.paint_quad(fill(
                        Bounds::from_corners(at(column), point(end, bounds.bottom())),
                        color,
                    ));
                }
                for (column, text, font_size, run) in self.texts {
                    let line = window.text_system().shape_line(
                        text,
                        px(font_size),
                        &[run],
                        Some(px(cell_width)),
                    );
                    let _ = line.paint(
                        at(column),
                        px(cell_height),
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
                for &(column, c, color) in &self.builtins {
                    let cell = Bounds::new(at(column), size(px(cell_width), px(cell_height)));
                    glyphs::paint(c, cell, color, window);
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}

type MenuAction = Box<dyn Fn(&mut TerminalView, &mut Context<TerminalView>)>;

/// A context menu entry: its translated label, its shortcut if any, and
/// what it does to the terminal.
fn menu_entry(
    view: &Entity<TerminalView>,
    label: &'static str,
    keys: Option<Keystroke>,
    enabled: bool,
    action: MenuAction,
) -> PopupMenuItem {
    let view = view.clone();
    PopupMenuItem::element(move |_, _| {
        h_flex()
            .w_full()
            .gap_4()
            .items_center()
            .justify_between()
            .child(crate::i18n::tr(label))
            .children(keys.clone().map(Kbd::new))
    })
    .on_click(move |_, _, cx| view.update(cx, |view, cx| action(view, cx)))
    .disabled(!enabled)
}

impl TerminalView {
    fn fitting_font_size(&self, text: &str, cells: usize, window: &Window) -> Option<f32> {
        let text = SharedString::from(text.to_string());
        let run = TextRun {
            len: text.len(),
            font: font(self.settings.font_family.clone()),
            color: Hsla::default(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = window
            .text_system()
            .shape_line(text, px(self.font_size), &[run], None);
        let width = f32::from(line.width);
        let available = cells as f32 * self.cell_width;
        (width > available * 1.05).then_some(self.font_size * available / width)
    }

    /// Where the link under the pointer leads, at the bottom of the terminal
    /// like a browser's status bar, with how to open it. It moves to the
    /// right when the pointer is near the bottom left, so it never covers
    /// the link itself.
    fn render_link_preview(
        &self,
        link: Option<&Hyperlink>,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement> {
        let link = link?;
        let bounds = self.last_bounds?;
        let theme = cx.theme();
        let near_bottom_left = self.hover_position.is_some_and(|position| {
            position.x < bounds.center().x
                && position.y > bounds.bottom() - px(3. * self.cell_height)
        });
        let hint = openable_url(link.uri()).map(|_| {
            let key = if cfg!(target_os = "macos") {
                "⌘"
            } else {
                "Ctrl"
            };
            rust_i18n::t!("link.open_hint", key = key).to_string()
        });
        Some(
            h_flex()
                .absolute()
                .bottom_0()
                .map(|this| {
                    if near_bottom_left {
                        this.right_0()
                    } else {
                        this.left_0()
                    }
                })
                .max_w(relative(0.8))
                .gap_2()
                .px_2()
                .py(px(2.))
                .bg(theme.popover)
                .border_1()
                .border_color(theme.border)
                .text_color(theme.popover_foreground)
                .text_sm()
                .child(div().min_w_0().truncate().child(link.uri().to_string()))
                .children(hint.map(|hint| {
                    div()
                        .flex_none()
                        .text_color(theme.muted_foreground)
                        .child(hint)
                })),
        )
    }

    /// A thumb showing where the viewport is in the scrollback (display only).
    fn render_scrollbar(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let viewport_height: f32 = self.last_bounds?.size.height.into();
        let term = self.term.lock();
        let grid = term.grid();
        let screen = grid.screen_lines() as f32;
        let history = grid.total_lines().saturating_sub(grid.screen_lines()) as f32;
        match self.settings.scrollbar {
            ScrollbarVisibility::Never => return None,
            ScrollbarVisibility::Auto if history == 0.0 || viewport_height <= 0.5 => return None,
            _ => {}
        }

        let thumb_height =
            (screen / (screen + history) * viewport_height).clamp(20.0, viewport_height);
        let track_height = (viewport_height - thumb_height).max(0.0);
        // 1.0 at the bottom (display offset 0), 0.0 at the top of the history.
        let progress = if history == 0.0 {
            1.0
        } else {
            1.0 - grid.display_offset() as f32 / history
        };

        Some(
            div()
                .absolute()
                .right(px(-self.settings.padding.min(4.0)))
                .top(px(progress * track_height))
                .w(px(8.0))
                .h(px(thumb_height))
                .bg(cx.theme().border.alpha(0.65)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::{SimpleDimensions, TerminalEventProxy};
    use super::*;
    use alacritty_terminal::{term::Config, vte::ansi};
    use futures::channel::mpsc;
    use std::time::Instant;

    #[test]
    fn splits_runs_into_cells() {
        assert_eq!(cell_clusters("abc", 3), ["a", "b", "c"]);
        assert_eq!(cell_clusters("abe\u{301}", 3), ["a", "b", "e\u{301}"]);
    }

    #[test]
    fn renders_tabs_as_spaces() {
        let config = Config {
            scrolling_history: 10,
            ..Config::default()
        };

        let (tx, _rx) = mpsc::unbounded();
        let proxy = TerminalEventProxy { tx };
        let mut term = Term::new(config, &SimpleDimensions::new(16, DEFAULT_ROWS), proxy);
        let mut parser: ansi::Processor = ansi::Processor::new();
        parser.advance(&mut term, b"\t\x1b[31mred\x1b[0m\n");

        let snapshot = TerminalView::buffer_segments_for_term(
            &term,
            ThemeChoice::HamiMelonDark,
            false,
            0.0,
            0,
            1,
            None,
        );
        let line = snapshot
            .segments_by_line
            .first()
            .expect("line 0")
            .iter()
            .map(|seg| seg.text.as_str())
            .collect::<String>();

        let prefix: String = line.chars().take_while(|c| *c != 'r').collect();
        assert!(!prefix.contains('\t'));
        assert!(prefix.chars().all(|c| c == ' '));
        assert_eq!(prefix.len(), 8);
    }

    #[test]
    fn wide_characters_keep_following_text_on_the_grid() {
        let (tx, _rx) = mpsc::unbounded();
        let mut term = Term::new(
            Config::default(),
            &SimpleDimensions::new(16, DEFAULT_ROWS),
            TerminalEventProxy { tx },
        );
        let mut parser: ansi::Processor = ansi::Processor::new();
        parser.advance(&mut term, "月 bar".as_bytes());

        let snapshot = TerminalView::buffer_segments_for_term(
            &term,
            ThemeChoice::HamiMelonDark,
            false,
            0.0,
            0,
            1,
            None,
        );
        let runs: Vec<(usize, usize, &str)> = snapshot.segments_by_line[0]
            .iter()
            .map(|run| (run.column, run.cells, run.text.as_str()))
            .take(2)
            .collect();
        // The wide character covers columns 0-1 on its own; no stray space for
        // its spacer cell, so "bar" starts at column 3 like in the grid.
        assert_eq!(runs[0], (0, 2, "月"));
        assert_eq!(runs[1].0, 2);
        assert!(runs[1].2.starts_with(" bar"), "{:?}", runs[1].2);
    }

    #[test]
    #[ignore]
    fn profile_buffer_segments_large_history() {
        let lines = 10_000;
        let cols = 120;

        let config = Config {
            scrolling_history: lines,
            ..Config::default()
        };

        let (tx, _rx) = mpsc::unbounded();
        let proxy = TerminalEventProxy { tx };
        let mut term = Term::new(config, &SimpleDimensions::new(cols, DEFAULT_ROWS), proxy);

        let mut parser: ansi::Processor = ansi::Processor::new();
        let line_content = format!("{}\n", "a".repeat(cols.saturating_sub(1)));

        let feed_started = Instant::now();
        for _ in 0..lines {
            parser.advance(&mut term, line_content.as_bytes());
        }
        let feed_elapsed = feed_started.elapsed();

        let snapshot_started = Instant::now();
        let snapshot = TerminalView::buffer_segments_for_term(
            &term,
            ThemeChoice::HamiMelonDark,
            false,
            0.0,
            0,
            lines,
            None,
        );
        let snapshot_elapsed = snapshot_started.elapsed();

        let window_lines = 200;
        let range_start = lines.saturating_sub(window_lines);
        let range_snapshot_started = Instant::now();
        let range_snapshot = TerminalView::buffer_segments_for_term(
            &term,
            ThemeChoice::HamiMelonDark,
            false,
            0.0,
            range_start,
            lines,
            None,
        );
        let range_snapshot_elapsed = range_snapshot_started.elapsed();

        let segment_count: usize = snapshot.segments_by_line.iter().map(|row| row.len()).sum();
        let range_segment_count: usize = range_snapshot
            .segments_by_line
            .iter()
            .map(|row| row.len())
            .sum();

        println!(
            "loaded {} lines x {} cols -> feed {:?}, snapshot {:?}, segments {} | window snapshot {:?}, segments {} (start {})",
            lines,
            cols,
            feed_elapsed,
            snapshot_elapsed,
            segment_count,
            range_snapshot_elapsed,
            range_segment_count,
            range_start
        );
    }
}
