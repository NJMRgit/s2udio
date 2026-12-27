use std::{borrow::Cow, collections::HashSet};

use anyhow::Result;
use ratatui::{
    Frame,
    layout::Flex,
    prelude::{Layout, Rect},
    style::Style,
    text::{Line, Span},
    widgets::{Block, Row},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::{Areas, QueuePane};
use crate::{
    config::theme::{AlbumSeparator, properties::{Property, SongProperty}},
    ctx::Ctx,
    mpd::commands::Song,
    shared::{ext::rect::RectExt, song_ext::SongsExt},
    ui::widgets::virtualized_table::VirtualizedTable,
};

/// Round 95: the spinner the queue's Duration column shows for a stream
/// whose duration is not known yet while its parse is in flight — the same
/// braille frames (and step) as the Jellyfin loading indicator, one cell
/// wide, so a spinning cell never shifts the column.
pub(crate) const SPINNER_FRAMES: [&str; 10] =
    ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
pub(crate) const SPINNER_FRAME_MS: u64 = 120;

/// The frame to draw right now (wall clock, so the animation is shared by
/// every spinning row and survives a missing tick). Also used by the info
/// box's `[YouTube] Resolving` row (round 111), so a pending resolve reads
/// as in-progress there too.
pub(crate) fn spinner_frame() -> &'static str {
    let step = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
        / SPINNER_FRAME_MS) as usize;
    SPINNER_FRAMES[step % SPINNER_FRAMES.len()]
}

impl QueuePane {
    /// The `● Audio ○ Video ○ Chapters` toggle, drawn on the row above the
    /// box that contains the queue list (the config reserves a 1-row spacer
    /// there). TabScreen calls this after the box block renders; the active
    /// tab gets the filled dot and clicking a segment switches the mode (`c`
    /// keybind cycles). The ●/○ glyphs are both single-width so the row
    /// never shifts between modes. Audio and Video always show; Chapters
    /// appears when the current track has markers.
    /// The `● Audio ⭘ Video ⭘ Radio` (＋ `Chapters` when the track has
    /// markers) toggle row. Round 62 (Q3) moved it to the TOP of the queue
    /// page, directly under the navbar — the layout reserves a 1-row strip
    /// there and this paints the row onto it (`tab_area` is the Queue
    /// tab's content area, so its top row is the strip). Clicking a
    /// segment switches the mode (`c` keybind cycles the same order).
    pub(crate) fn render_toggle_on_border(
        &mut self,
        frame: &mut Frame,
        tab_area: Rect,
        ctx: &Ctx,
    ) {
        self.toggle_areas = [Rect::default(); 4];
        if tab_area.height == 0 {
            return;
        }
        if ctx.queue_tab.get() == crate::ctx::QueueTabMode::Chapters
            && !Self::chapters_available(ctx)
        {
            ctx.queue_tab.set(crate::ctx::QueueTabMode::Audio);
        }
        let active = ctx.queue_tab.get();
        let chapters_visible = Self::chapters_available(ctx);
        // Audio and Video always show; Chapters is conditional on the
        // track having markers; Radio always shows (round 62 Q2).
        //
        // Round 74 (74-2): the painted order IS the toggle_areas index order
        // the click handler (see `handle_mouse_event`) and the `c` cycle
        // use, so Chapters has to sit BEFORE Radio. It used to be appended
        // after Radio, which put the "Chapters" label in the fourth click
        // area and the "Radio" label in the third: clicking Radio selected
        // Chapters and clicking Chapters opened Radio (the labels and the
        // hit areas were off by one whenever the track had markers).
        let mut segments = vec![
            crate ::ui::widgets::sub_tab_bar::Segment { label : "Audio", active : active
            == crate ::ctx::QueueTabMode::Audio, }, crate
            ::ui::widgets::sub_tab_bar::Segment { label : "Video", active : active ==
            crate ::ctx::QueueTabMode::Video, },
        ];
        if chapters_visible {
            segments
                .push(crate::ui::widgets::sub_tab_bar::Segment {
                    label: "Chapters",
                    active: active == crate::ctx::QueueTabMode::Chapters,
                });
        }
        segments.push(crate::ui::widgets::sub_tab_bar::Segment {
            label: "Radio",
            active: active == crate::ctx::QueueTabMode::Radio,
        });
        let right = tab_area.right().saturating_sub(1);
        let bar = crate::ui::widgets::sub_tab_bar::SubTabBar::new(
            &segments,
            tab_area.x.saturating_add(1),
            tab_area.y,
            right,
        );
        for (idx, area) in bar.render(frame, ctx).into_iter().enumerate() {
            if idx < self.toggle_areas.len() {
                self.toggle_areas[idx] = area;
            }
        }
    }

    /// Opt-in (`[theme] band_rect`): a band around the rows a mouse drag is
    /// selecting.
    ///
    /// **Top and bottom rules only.** A list has no gutter, so a full rectangle
    /// would paint its left and right edges over the first and last character
    /// of every row in the band (seen on the VM: "irst Sight"). The rules are
    /// drawn one row outside the band (`band::marquee_rect` grows it), so the
    /// selected rows keep every cell. Border only, never a fill: a fill over an
    /// out-of-band surface drops the image (`backend/image-overlays`).
    ///
    /// Off by default — the marked-row highlight already shows the band.
    fn render_band_marquee(&self, frame: &mut Frame, ctx: &Ctx) {
        if !ctx.config.theme.band_rect {
            return;
        }
        let band = self.queue.state.band;
        if !band.is_active() {
            return;
        }
        let (Some(anchor), Some(current)) = (band.anchor, band.current) else {
            return;
        };
        let Some(rect) = crate::ui::band::marquee_rect(
            self.areas[Areas::Table],
            self.queue.state.offset(),
            anchor,
            current,
            1,
        ) else {
            return;
        };
        frame.render_widget(
            ratatui::widgets::Block::default()
                // No side borders: there is no gutter to draw them in, and a
                // side would eat the first/last cell of every banded row.
                .borders(ratatui::widgets::Borders::TOP | ratatui::widgets::Borders::BOTTOM)
                .border_type(ratatui::widgets::BorderType::Rounded)
                .border_style(ctx.config.theme.highlight_border_style),
            rect,
        );
    }

    /// Round 95: ask the shared frame clock for the cadence that animates the
    /// Duration column's spinner, the same way the Jellyfin indicator does.
    /// The Video list's import loading row uses the same request (2026-10-24).
    ///
    /// There is nothing to cancel any more: the clock is armed from whatever a
    /// frame asked for, so a queue with no spinning row simply stops asking
    /// and [`crate::ctx::Ctx::finish_frame`] disarms the tick.
    pub(super) fn request_spinner_frames(&self, ctx: &Ctx) {
        ctx.animator.request_every(std::time::Duration::from_millis(SPINNER_FRAME_MS));
    }
}

impl QueuePane {
    pub(super) fn render(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        ctx: &Ctx,
    ) -> anyhow::Result<()> {
        let Ctx { config, .. } = ctx;
        self.calculate_areas(area, ctx)?;
        match ctx.queue_tab.get() {
            crate::ctx::QueueTabMode::Video => return self.render_video(frame, ctx),
            crate::ctx::QueueTabMode::Chapters if Self::chapters_available(ctx) => {
                return self.render_chapters(frame, ctx);
            }
            // Round 62 (Q2): in Radio mode the queue pane is hidden by the
            // mode-aware layout (the radio browser renders in its place);
            // this arm is defensive in case it is ever rendered anyway.
            crate::ctx::QueueTabMode::Radio => return Ok(()),
            _ => {}
        }
        let filter_text = self.queue.filter_text(self.areas[Areas::Table].width, ctx);
        let table_block = {
            let border_style = config.as_border_style();
            let mut b = Block::default().border_style(border_style);
            if self.areas[Areas::FilterArea].height == 0
                && let Some(ref title) = filter_text
            {
                b = b.title(title.clone());
            }
            b
        };
        // 2026-10-24: a pasted playlist import paints one extra line below the
        // last row (`Loading playlist…`) until its rows land, so the scrollable
        // length grows by that line and the first frame of the import scrolls
        // it into view — the user just switched here to watch the import.
        let import_loading = ctx.playlist_import.borrow().is_some_and(|import| !import.video);
        if import_loading && !self.import_loading_shown {
            self.import_loading_shown = true;
            let viewport = self.areas[Areas::Table].height as usize;
            let max_offset = (self.queue.len() + 1).saturating_sub(viewport);
            self.queue.state.set_offset(max_offset);
        } else if !import_loading {
            self.import_loading_shown = false;
        }
        self.queue
            .state
            .set_content_and_viewport_len(
                self.queue.len() + usize::from(import_loading),
                self.areas[Areas::Table].height as usize,
            );
        let hover_idx = crate::ui::panes::hovered_item(
            ctx.mouse_pos(),
            self.areas[Areas::Table],
            self.queue.state.offset(),
            self.queue.len(),
            1,
        );
        let row_highlight = if hover_idx == self.queue.state.get_selected() {
            config.theme.hovered_item_style
        } else {
            config.theme.current_item_style
        };
        let widths = Layout::horizontal(self.column_widths.as_slice())
            .flex(Flex::Start)
            .spacing(1)
            .split(self.areas[Areas::Table]);
        let formats = &config.theme.song_table_format;
        let new_album_indices: HashSet<usize> = self
            .queue
            .items
            .as_slice()
            .to_album_ranges()
            .map(|range| range.end.saturating_sub(1))
            .collect();
        let current_song_id = ctx.find_current_song_in_queue().map(|(_, song)| song.id);
        let marked = std::mem::take(self.queue.marked_mut());
        let filter = ctx.input.value(self.queue.filter_buffer_id);
        // Round 95: the spinner in a Duration cell needs fresh frames; the
        // shared clock is asked while any stream resolve is in flight and
        // asked for nothing as soon as none is. Round 107: the play-marker
        // column's spinner uses the same request, so a pending entry resolve
        // keeps it alive too.
        let spinning_any = import_loading
            || !ctx.pending_yt_links.borrow().is_empty()
            || !ctx.pending_stream_resolve.borrow().is_empty();
        if spinning_any {
            self.request_spinner_frames(ctx);
        }
        let table = VirtualizedTable::new(&self.queue.items)
            .column_widths(self.column_widths.clone())
            .row_highlight_style(row_highlight)
            .map_fn(|idx, song| {
                let is_current = current_song_id.is_some_and(|v| v == song.id);
                let is_marked = marked.contains(&idx);
                let is_hovered = hover_idx == Some(idx);
                // Round 95: a stream row is a link (`watch?v=ID#s2u-audio`)
                // until it is played, so the overlay matches the row by its
                // normalized link and reads the resolved info first, the
                // flat playlist listing second. A stream row with no info
                // yet still renders through the overlay: its Album cell
                // stays empty and its Duration cell can spin while the
                // stream is parsed.
                let stream_row = crate::ui::modals::paste::is_stream_row(ctx, &song.file);
                let row_meta = stream_row
                    .then(|| crate::ui::modals::paste::stream_row_meta(ctx, &song.file))
                    .flatten();
                let spinning = stream_row
                    && song.duration.is_none()
                    && row_meta.as_ref().and_then(|meta| meta.duration).is_none()
                    && crate::ui::modals::paste::stream_parse_pending(ctx, &song.file);
                // Round 107: the row the user just started (or the row the
                // look ahead is warming) shows a spinner in the play-marker
                // column until playback begins, when `❯` takes its place.
                // Gated to the current or selected row so a warmed next row
                // does not spin in the play column unasked.
                let resolving = (is_current
                    || ctx.queue_selected_id.get() == Some(song.id))
                    && crate::ui::modals::paste::stream_resolve_pending_for(
                        ctx,
                        &song.file,
                        song.id,
                    );
                let columns = (0..formats.len())
                    .map(|i| {
                        let mut max_len: usize = widths[i].width.into();
                        let marker = if i == 0 && resolving {
                            max_len = max_len.saturating_sub(2);
                            Some(Span::styled(
                                format!("{} ", spinner_frame()),
                                Style::default(),
                            ))
                        } else if i == 0 && is_current {
                            max_len = max_len.saturating_sub(2);
                            Some(Span::styled("❯ ", Style::default()))
                        } else {
                            None
                        };
                        let mut line = if stream_row {
                            stream_column_line(
                                    &formats[i].prop,
                                    row_meta.as_ref(),
                                    song,
                                    spinning,
                                    max_len,
                                    &config.theme.symbols,
                                )
                                .unwrap_or_else(|| {
                                    song.as_line_ellipsized(
                                            &formats[i].prop,
                                            max_len,
                                            &config.theme.symbols,
                                            &config.theme.format_tag_separator,
                                            config.theme.multiple_tag_resolution_strategy,
                                            ctx,
                                        )
                                        .unwrap_or_default()
                                })
                        } else {
                            song.as_line_ellipsized(
                                    &formats[i].prop,
                                    max_len,
                                    &config.theme.symbols,
                                    &config.theme.format_tag_separator,
                                    config.theme.multiple_tag_resolution_strategy,
                                    ctx,
                                )
                                .unwrap_or_default()
                        };
                        if let Some(marker) = marker {
                            let mut spans = Vec::with_capacity(line.spans.len() + 1);
                            spans.push(marker);
                            spans.extend(line.spans);
                            line = Line::from(spans);
                        }
                        line.alignment(formats[i].alignment.into())
                    });
                let is_matching_search = is_current
                    || if self.queue.filter_active {
                        song.matches(self.column_formats.as_slice(), &filter, ctx)
                    } else {
                        Default::default()
                    };
                let mut row = QueueRow::default();
                if is_marked {
                    row.cell_style = Some(config.theme.marked_item_style);
                } else if is_hovered {
                    row.cell_style = Some(config.theme.hovered_item_style);
                } else if is_matching_search {
                    row.cell_style = Some(config.theme.highlighted_item_style);
                }
                let sep = ctx.config.theme.song_table_album_separator;
                if new_album_indices.contains(&idx)
                    && matches!(sep, AlbumSeparator::Underline)
                    && idx != self.queue.items.len().saturating_sub(1)
                {
                    row.underlined = true;
                }
                row.into_row(columns)
            });
        frame.render_widget(table_block, self.areas[Areas::Table]);
        frame
            .render_stateful_widget(
                table,
                self.areas[Areas::Table],
                &mut self.queue.state,
            );
        self.render_band_marquee(frame, ctx);
        let _ = std::mem::replace(self.queue.marked_mut(), marked);
        if import_loading {
            self.render_import_loading_row(frame, ctx);
        }
        let selected_id = self.queue.selected().map(|s| s.id);
        // Round 111: the render pass is the one place every selection route
        // funnels through, so the selection-time metadata warm is driven from
        // here — it used to hang off `SongListCore::fetch_data_internal`,
        // which the Queue pane never reaches (`w`/`s` are
        // `DirectoriesActions::FolderUp/FolderDown`, claimed by this pane's own
        // handler, and the mouse paths call `select_idx` directly), so a merely
        // selected stream row never had its description or artwork resolved.
        // Only a selection that actually moved reschedules the debounce.
        if selection_moved(self.warmed_selection_id, selected_id) {
            self.warmed_selection_id = selected_id;
            super::schedule_selection_warm(ctx);
        }
        ctx.queue_selected_id.set(selected_id);
        if let Some(scrollbar) = config.as_styled_scrollbar()
            && self.areas[Areas::Scrollbar].width > 0
        {
            crate::ui::render_scrollbar_strip(
                frame,
                scrollbar,
                self.areas[Areas::Scrollbar],
                self.queue.state.as_scrollbar_state_ref(),
            );
        }
        if let Some(filter_text) = filter_text
            && self.areas[Areas::FilterArea].height > 0
        {
            frame
                .render_widget(
                    Line::from(filter_text)
                        .style(
                            config
                                .theme
                                .text_color
                                .map(|c| Style::default().fg(c))
                                .unwrap_or_default(),
                        ),
                    self.areas[Areas::FilterArea],
                );
        }
        Ok(())
    }

    /// The pasted-playlist import's loading row: a spinner and
    /// `Loading playlist…`, painted one line below the last queue row — where
    /// an `Add to queue` import appends its rows — and gone the moment they
    /// land (2026-10-24).
    ///
    /// A **painting, never a queue entry**: there is nothing to select, play,
    /// delete, mark or persist here. A synthetic entry in the list would have
    /// to be guarded at every action, and a real one in MPD's queue would be
    /// filtered out of this pane (so the user could never remove it) while MPD
    /// would eventually try to play it.
    pub(super) fn render_import_loading_row(&self, frame: &mut Frame, ctx: &Ctx) {
        let area = self.areas[Areas::Table];
        let row = self.queue.len().saturating_sub(self.queue.state.offset());
        if row >= area.height as usize {
            // The list is scrolled away from its end: the line is out of
            // view with it (it becomes visible as soon as the end is).
            return;
        }
        let line = Line::from(vec![
            Span::styled(format!("{} ", spinner_frame()), Style::default()),
            Span::styled("Loading playlist…", ctx.config.as_list_text_style()),
        ]);
        frame.render_widget(
            line,
            Rect { x: area.x, y: area.y.saturating_add(row as u16), width: area.width, height: 1 },
        );
    }

    pub(super) fn calculate_areas(&mut self, area: Rect, ctx: &Ctx) -> Result<()> {
        let Ctx { config, .. } = ctx;
        let (table_area, scrollbar_area) = if config.theme.scrollbar.is_some()
            && area.width > 4
        {
            crate::ui::scrollbar_strip(area)
        } else {
            (area, Rect::default())
        };
        let mut table_area = if self.queue.filter_active {
            self.areas[Areas::FilterArea] = Rect::new(
                table_area.x,
                table_area.y,
                table_area.width,
                1,
            );
            table_area.shrink_from_top(1)
        } else {
            self.areas[Areas::FilterArea] = Rect::default();
            table_area
        };
        table_area.width = table_area.width.saturating_sub(1);
        self.areas[Areas::Table] = table_area;
        self.areas[Areas::Scrollbar] = scrollbar_area;
        ctx.queue_table_width.set(Some(table_area.width));
        Ok(())
    }
}

/// Truncate `s` so its display width fits `max_cols`, keeping whole
/// graphemes (wide glyphs take two columns, so a grapheme count is not
/// enough to keep the following columns in place).
pub(super) fn truncate_to_width(s: &mut String, max_cols: usize) {
    if s.width() <= max_cols {
        return;
    }
    let mut out = String::new();
    let mut used = 0;
    for grapheme in s.graphemes(true) {
        let w = grapheme.width();
        if used + w > max_cols {
            break;
        }
        out.push_str(grapheme);
        used += w;
    }
    *s = out;
}

/// The queue-table cell of a YouTube-style stream row for the Title /
/// Artist / Album / Artist-Album / Duration columns: the resolved stream info
/// or the flat playlist listing (both via `stream_row_meta`) — title in
/// Title, channel in Artist, the duration in Duration. Ellipsized to the
/// column width. `None` for every other column, and for a column the row has
/// no value for (the caller then renders the row's own property, i.e. the
/// column default).
///
/// Round 95 (user): the Album cell of such a row is **empty** — the album
/// only ever repeated the title. The Duration cell shows the spinning frame
/// while the row's duration is still unknown and its parse is in flight.
///
/// 2026-10-20 (user): the default layout puts the artist and the album in
/// **one** column (`ARTIST - ALBUM`). A group reaches this function as a whole
/// so the cell is built from the stream's own values; handled per *part* it
/// would read as a column of unknown kind and the caller would fall back to
/// the row's property — the raw `#s2u-audio` link and no channel at all.
/// A stream has no album, so the group renders its **channel only**: no
/// dangling separator, and nothing where the blank album used to be.
fn stream_column_line(
    prop: &Property<SongProperty>,
    meta: Option<&crate::shared::ytdlp::YtListMeta>,
    song: &Song,
    spinning: bool,
    max_len: usize,
    symbols: &crate::config::theme::SymbolsConfig,
) -> Option<Line<'static>> {
    stream_column_spans(prop, meta, song, spinning)
        .map(|spans| ellipsize_spans(spans, max_len, symbols))
}

/// The un-ellipsized spans of a stream row's cell, or `None` when the column
/// is not one this overlay fills (or the row has no value for it).
fn stream_column_spans(
    prop: &Property<SongProperty>,
    meta: Option<&crate::shared::ytdlp::YtListMeta>,
    song: &Song,
    spinning: bool,
) -> Option<Vec<Span<'static>>> {
    use crate::config::theme::properties::{PropertyKindOrText, SongProperty};
    let hidden = || Some(Vec::new());
    let channel_or_none = || {
        meta.and_then(|meta| meta.channel.clone()).filter(|channel| !channel.is_empty())
    };
    match &prop.kind {
        PropertyKindOrText::Property(SongProperty::Title) => {
            let title = meta.map(|meta| meta.title.clone()).unwrap_or_default();
            if title.is_empty() {
                return None;
            }
            Some(vec![styled(&title, prop.style)])
        }
        // Round 95 (user): never repeat the title as the album of a
        // YouTube-style stream — the cell stays empty.
        PropertyKindOrText::Property(SongProperty::Album) => hidden(),
        PropertyKindOrText::Property(SongProperty::Artist) => {
            let channel = channel_or_none()?;
            Some(vec![styled(&channel, prop.style)])
        }
        PropertyKindOrText::Property(SongProperty::Duration) => {
            // MPD knows the length of a local file (and of a stream it has
            // opened) — that always wins.
            if song.duration.is_some() {
                return None;
            }
            match meta.and_then(|meta| meta.duration) {
                // The same text a local file's Duration cell shows
                // (`Song::duration`), so the column reads uniformly:
                // `m:ss`, and `h:mm:ss` past the hour.
                Some(seconds) => {
                    use crate::shared::ext::duration::DurationExt;
                    let text = std::time::Duration::from_secs(seconds.max(0.0).round() as u64)
                        .to_string();
                    Some(vec![styled(&text, prop.style)])
                }
                None if spinning => Some(vec![styled(spinner_frame(), prop.style)]),
                None => None,
            }
        }
        // The grouped `ARTIST - ALBUM` column: build it from the parts, but
        // drop the separator and the album (a stream has neither an album
        // nor anything worth showing in its place), so the cell is just the
        // channel. A group that does not hold the artist is not ours.
        //
        // **The colour comes from the Artist PART, not the group.** A group
        // carries no style of its own (`prop.style` is `None` for it — the
        // defaults and colours live on its parts, see
        // `config::theme::queue_table`), so taking `prop.style` here painted
        // the cell with the *terminal default* — plain white — while the
        // Title and Duration cells beside it kept their bright tone. Every
        // stream row looked equally bright, the reported symptom.
        PropertyKindOrText::Group(parts) => {
            let artist_part = parts.iter().find(|part| {
                matches!(
                    &part.kind,
                    PropertyKindOrText::Property(SongProperty::Artist)
                )
            })?;
            let channel = channel_or_none()?;
            Some(vec![styled(&channel, artist_part.style.or(prop.style))])
        }
        _ => None,
    }
}

/// A span with `style`, falling back to the column's own style.
fn styled(text: &str, style: Option<Style>) -> Span<'static> {
    Span::styled(text.to_owned(), style.unwrap_or_default())
}

/// Truncate a row of spans to `max_len` display cells, spending the last
/// cells on the ellipsis symbol. Whole spans are kept while they fit; the
/// span that overflows is cut on a grapheme boundary.
fn ellipsize_spans(
    spans: Vec<Span<'static>>,
    max_len: usize,
    symbols: &crate::config::theme::SymbolsConfig,
) -> Line<'static> {
    let mut line = Line::from(spans);
    let mut remaining = max_len;
    let mut idx = 0;
    let ellipsis_width = symbols.ellipsis.width();
    while remaining > 0 {
        let Some(span) = line.spans.get_mut(idx) else {
            break;
        };
        let width = span.width();
        if width < remaining {
            remaining -= width;
            idx += 1;
            continue;
        }
        if width == remaining {
            line.spans.truncate(idx + 1);
            break;
        }
        if remaining < ellipsis_width {
            span.content = Cow::Owned(symbols.ellipsis.clone());
            line.spans.truncate(idx + 1);
            break;
        }
        let target = remaining - ellipsis_width;
        let owned = std::mem::take(&mut span.content).into_owned();
        let mut acc = 0;
        let mut cut_at = 0;
        for (i, grapheme) in owned.grapheme_indices(true) {
            let w = grapheme.width();
            if acc + w > target {
                cut_at = i;
                break;
            }
            acc += w;
            cut_at = i + grapheme.len();
        }
        let mut text = owned;
        text.truncate(cut_at);
        text.push_str(&symbols.ellipsis);
        span.content = Cow::Owned(text);
        line.spans.truncate(idx + 1);
        break;
    }
    line
}

#[derive(Default)]
struct QueueRow {
    cell_style: Option<Style>,
    underlined: bool,
}
impl QueueRow {
    fn into_row<'a>(self, cells: impl Iterator<Item = Line<'a>>) -> Row<'a> {
        let mut row = if let Some(style) = self.cell_style {
            Row::new(cells.map(|column| column.patch_style(style))).style(style)
        } else {
            Row::new(cells)
        };
        if self.underlined {
            row = row.style(self.cell_style.unwrap_or_default().underlined());
        }
        row
    }
}

/// Round 111: whether the queue selection actually moved since the warm was
/// last scheduled. Only a real move restarts the debounce, so a render that
/// merely repaints (a spinner tick, a resize, a mouse hover) does not keep
/// pushing the warm back and no stream row can starve it.
///
/// A move **to** `None` (the queue was cleared) is not a move: there is
/// nothing to resolve, so it just records the new state.
fn selection_moved(previous: Option<u32>, current: Option<u32>) -> bool {
    current.is_some() && previous != current
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod hover_render_tests {
    use ratatui::backend::TestBackend;
    use ratatui::layout::Rect;

use super::{Areas, QueuePane};
    use crate::tests::fixtures::ctx as fixture_ctx;

    fn queue_ctx() -> (crate::ctx::Ctx, crossbeam::channel::Sender<crate::shared::events::AppEvent>)
    {
        let (app_tx, _app_rx) = crossbeam::channel::unbounded();
        let ctx = fixture_ctx(
            (app_tx.clone(), _app_rx),
            (crossbeam::channel::unbounded().0, crossbeam::channel::unbounded().1),
            (crossbeam::channel::unbounded().0, crossbeam::channel::unbounded().1),
        );
        (ctx, app_tx)
    }

    fn entries(n: usize) -> Vec<crate::core::mpv::MpvPlaylistEntry> {
        (0..n)
            .map(|i| {
                crate::core::mpv::MpvPlaylistEntry::new(format!("v{i}"), format!("url{i}"), None)
            })
            .collect()
    }

    fn video_pane(ctx: &mut crate::ctx::Ctx) -> QueuePane {
        ctx.queue_tab.set(crate::ctx::QueueTabMode::Video);
        let mut pane = QueuePane::new(ctx);
        pane.video_items_len = ctx.video_playlist.borrow().len();
        pane
    }

    fn audio_pane(ctx: &crate::ctx::Ctx) -> QueuePane {
        ctx.queue_tab.set(crate::ctx::QueueTabMode::Audio);
        let mut pane = QueuePane::new(ctx);
        pane.queue.items = QueuePane::local_queue_for_test(ctx);
        pane.queue.state.set_content_len(Some(pane.queue.items.len()));
        pane
    }

    /// Render the pane once and return the table area (so the row maths
    /// below line up with the drawn rows).
    fn render(pane: &mut QueuePane, ctx: &crate::ctx::Ctx) -> Rect {
        let backend = TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|frame| pane.render(frame, Rect::new(0, 0, 80, 24), ctx).unwrap()).unwrap();
        pane.areas[Areas::Table]
    }

    /// The text actually drawn on table row `row` — the cell contents, not the
    /// inputs that produced them. Used to assert on the rendered Duration cell
    /// rather than on the helper behind it: a test on the helper alone would
    /// still pass if the row stopped calling it.
    fn row_text(
        pane: &mut QueuePane,
        ctx: &crate::ctx::Ctx,
        table: Rect,
        row: u16,
    ) -> String {
        let backend = TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|frame| pane.render(frame, Rect::new(0, 0, 80, 24), ctx).unwrap()).unwrap();
        let buf = terminal.backend().buffer();
        (table.x..table.x + table.width)
            .map(|x| buf[(x, table.y + row)].symbol().to_owned())
            .collect::<String>()
            .trim_end()
            .to_owned()
    }

    /// The opt-in marquee (`[theme] band_rect`) draws a rounded border around
    /// the video rows a drag covers. Off by default: the marked-row highlight
    /// already shows the band, and the border covers the band's outer cells.
    #[test]
    fn the_band_marquee_is_opt_in_and_borders_the_band() {
        let (mut ctx, _tx) = queue_ctx();
        *ctx.video_playlist.borrow_mut() = entries(8);

        let mut pane = video_pane(&mut ctx);
        // An active drag from row 1 to row 3.
        pane.video_band.arm(1, false);
        pane.video_band.update(3);
        let render = |ctx: &crate::ctx::Ctx, pane: &mut QueuePane| {
            let backend = TestBackend::new(80, 24);
            let mut terminal = ratatui::Terminal::new(backend).unwrap();
            terminal
                .draw(|frame| pane.render(frame, Rect::new(0, 0, 80, 24), ctx).unwrap())
                .unwrap();
            terminal.backend().buffer().clone()
        };

        let off = render(&ctx, &mut pane);
        let mut config = ctx.config.as_ref().clone();
        config.theme.band_rect = true;
        ctx.config = std::sync::Arc::new(config);
        let on = render(&ctx, &mut pane);

        assert_ne!(off, on, "the knob changes the frame");
        let text = |buf: &ratatui::buffer::Buffer| {
            (0..24)
                .flat_map(|y| (0..80).map(move |x| (x, y)))
                .map(|(x, y)| buf[(x, y)].symbol().to_owned())
                .collect::<String>()
        };
        let rules = |buf: &ratatui::buffer::Buffer| text(buf).matches('─').count();
        // Top and bottom rules only, one row outside the band: no corner
        // glyphs, and the banded rows keep every cell of their text.
        assert_eq!(rules(&off), 0, "no marquee while the knob is off");
        assert!(rules(&on) > 0, "the marquee draws its rules");
        for title in ["v1", "v2", "v3"] {
            assert_eq!(
                text(&off).matches(title).count(),
                text(&on).matches(title).count(),
                "row {title} keeps its text under the marquee"
            );
        }
    }

    /// The reported bug at the surface the user saw: a queued YouTube video
    /// whose length is known only from the resolve cache rendered `-` in its
    /// Duration cell. The row must show the real length, formatted like every
    /// other duration in the app.
    #[test]
    fn a_resolved_stream_row_renders_its_real_duration() {
        let (mut ctx, _tx) = queue_ctx();
        ctx.yt_info.borrow_mut().insert(
            "https://www.youtube.com/watch?v=abc123".to_string(),
            crate::shared::ytdlp::YtStreamInfo {
                title: "A video".to_string(),
                duration: Some(185.0),
                ..Default::default()
            },
        );
        ctx.video_playlist
            .borrow_mut()
            .push(crate::core::mpv::MpvPlaylistEntry::new(
                "A video",
                "https://www.youtube.com/watch?v=abc123",
                None,
            ));
        let mut pane = video_pane(&mut ctx);
        let table = render(&mut pane, &ctx);

        let drawn = row_text(&mut pane, &ctx, table, 0);
        assert!(
            drawn.ends_with("3:05"),
            "the Duration cell shows the resolved length (185 s), not `-`: {drawn:?}"
        );
    }

    /// The converse, so the fix cannot be "print a duration for every row": a
    /// stream nothing has resolved yet still renders `-` rather than a
    /// fabricated number.
    #[test]
    fn an_unresolved_stream_row_still_renders_a_dash() {
        let (mut ctx, _tx) = queue_ctx();
        ctx.video_playlist
            .borrow_mut()
            .push(crate::core::mpv::MpvPlaylistEntry::new(
                "A video",
                "https://www.youtube.com/watch?v=abc123",
                None,
            ));
        let mut pane = video_pane(&mut ctx);
        let table = render(&mut pane, &ctx);

        let drawn = row_text(&mut pane, &ctx, table, 0);
        assert!(
            drawn.ends_with('-'),
            "an unresolved stream keeps the honest `-`: {drawn:?}"
        );
    }

    fn row_bg(
        pane: &mut QueuePane,
        ctx: &crate::ctx::Ctx,
        table: Rect,
        row: u16,
    ) -> Option<ratatui::style::Color> {
        let backend = TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|frame| pane.render(frame, Rect::new(0, 0, 80, 24), ctx).unwrap()).unwrap();
        let buf = terminal.backend().buffer();
        buf[(table.x + 1, table.y + row)].style().bg
    }

    #[test]
    fn video_row_under_mouse_gets_the_hover_highlight() {
        let (mut ctx, _tx) = queue_ctx();
        ctx.video_playlist.borrow_mut().extend(entries(6));
        let mut pane = video_pane(&mut ctx);
        let table = render(&mut pane, &ctx);

        // No mouse: the row background is the plain list text (a Reset bg).
        assert_eq!(row_bg(&mut pane, &ctx, table, 2), Some(ratatui::style::Color::Reset));

        // Point the mouse at row 2: the row gets the hover highlight.
        ctx.set_mouse_pos(Some(ratatui::layout::Position { x: table.x + 1, y: table.y + 2 }));
        let hovered = ctx.config.theme.hovered_item_style.bg;
        assert_eq!(row_bg(&mut pane, &ctx, table, 2), hovered);

        // The other rows stay plain.
        assert_eq!(row_bg(&mut pane, &ctx, table, 3), Some(ratatui::style::Color::Reset));
        ctx.set_mouse_pos(None);
    }

    #[test]
    fn hovering_the_selected_video_row_uses_the_hover_highlight() {
        let (mut ctx, _tx) = queue_ctx();
        ctx.video_playlist.borrow_mut().extend(entries(6));
        let mut pane = video_pane(&mut ctx);

        // Select row 2 (the keyboard cursor); hovering it must still show
        // the hover highlight (brighter than the plain selection).
        let table = render(&mut pane, &ctx);
        pane.video_state.select(Some(2));
        ctx.set_mouse_pos(Some(ratatui::layout::Position { x: table.x + 1, y: table.y + 2 }));
        let hovered = ctx.config.theme.hovered_item_style.bg;
        assert_eq!(
            row_bg(&mut pane, &ctx, table, 2),
            hovered,
            "hover wins over the selection highlight on the selected row"
        );
        ctx.set_mouse_pos(None);
    }

    #[test]
    fn selected_and_hovered_queue_rows_use_independent_foregrounds() {
        use ratatui::style::{Color, Modifier, Style};

        use crate::mpd::commands::Song;

        let (mut ctx, _tx) = queue_ctx();
        ctx.queue = (0..3)
            .map(|i| Song {
                id: i + 1,
                file: format!("/music/track{i}.flac"),
                ..Default::default()
            })
            .collect();
        let current_fg = Color::Rgb(0, 0, 0);
        let current_bg = Color::Rgb(0x34, 0x7e, 0x99);
        let hover_fg = Color::Rgb(255, 255, 255);
        let hover_bg = Color::Rgb(0x20, 0x53, 0x66);
        let mut config = ctx.config.as_ref().clone();
        config.theme.text_color = None;
        config.theme.current_item_style = Style::default()
            .fg(current_fg)
            .bg(current_bg)
            .add_modifier(Modifier::BOLD);
        config.theme.hovered_item_style = Style::default()
            .fg(hover_fg)
            .bg(hover_bg)
            .add_modifier(Modifier::BOLD);
        ctx.config = std::sync::Arc::new(config);

        let mut pane = audio_pane(&ctx);
        let table = render(&mut pane, &ctx);
        pane.queue.select_idx(0, 0);
        ctx.set_mouse_pos(Some(ratatui::layout::Position {
            x: table.x + 1,
            y: table.y + 2,
        }));

        let backend = TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| pane.render(frame, Rect::new(0, 0, 80, 24), &ctx).unwrap())
            .unwrap();
        let buf = terminal.backend().buffer();
        let selected = buf[(table.x + 1, table.y)].style();
        assert_eq!(selected.fg, Some(current_fg), "selected row keeps current ink");
        assert_eq!(selected.bg, Some(current_bg), "selected row keeps current fill");
        let hovered = buf[(table.x + 1, table.y + 2)].style();
        assert_eq!(hovered.fg, Some(hover_fg), "hovered row paints its own ink");
        assert_eq!(hovered.bg, Some(hover_bg), "hovered row paints its own fill");
        ctx.set_mouse_pos(None);
    }

    #[test]
    fn a_selection_move_schedules_the_warm() {
        // The regression: `w`/`s` are `DirectoriesActions::FolderUp/FolderDown`
        // (claimed by the Queue pane), so `fetch_data_internal` never ran and
        // the selection-time metadata warm never fired on this tab. The render
        // pass now drives it, on a real selection move only.
        use super::selection_moved;
        // First render of a selected row: nothing warmed yet.
        assert!(selection_moved(None, Some(7)));
        // A different row: warm the new one.
        assert!(selection_moved(Some(7), Some(8)));
        // The same row repainting (spinner tick, resize, hover): no reschedule,
        // so the 400 ms debounce is never pushed back and cannot starve.
        assert!(!selection_moved(Some(7), Some(7)));
        // A cleared queue has nothing to resolve.
        assert!(!selection_moved(Some(7), None));
        assert!(!selection_moved(None, None));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod stream_column_tests {
    use super::*;
    use crate::{
        config::theme::{
            SymbolsConfig,
            properties::{
                PropertyFile, PropertyKindFileOrText as Kind, PropertyKindOrText,
                SongPropertyFile,
            },
            style::StyleFile,
        },
        shared::ytdlp::YtListMeta,
    };

    fn song(file: &str) -> Song {
        Song { id: 1, file: file.to_owned(), ..Default::default() }
    }

    fn meta(channel: Option<&str>) -> YtListMeta {
        YtListMeta {
            title: "A stream title".to_owned(),
            channel: channel.map(str::to_owned),
            duration: Some(95.0),
        }
    }

    /// The default `ARTIST - ALBUM` column, converted exactly as the config
    /// turns it into a property.
    fn artist_album_column() -> Property<SongProperty> {
        let text = |value: &str, style: Option<StyleFile>| PropertyFile {
            kind: Kind::Text(value.to_owned()),
            style,
            default: None,
        };
        PropertyFile {
            kind: Kind::Group(vec![
                PropertyFile {
                    kind: Kind::Property(SongPropertyFile::Artist),
                    style: Some(StyleFile {
                        fg: Some("#8f8f8f".to_owned()),
                        bg: None,
                        modifiers: None,
                    }),
                    default: Some(Box::new(text("Unknown", None))),
                },
                text(" - ", None),
                PropertyFile {
                    kind: Kind::Property(SongPropertyFile::Album),
                    style: Some(StyleFile {
                        fg: Some("white".to_owned()),
                        bg: None,
                        modifiers: None,
                    }),
                    default: Some(Box::new(text(
                        "Unknown Album",
                        Some(StyleFile { fg: Some("white".to_owned()), ..Default::default() }),
                    ))),
                },
            ]),
            style: None,
            default: None,
        }
        .convert()
        .expect("the grouped column must convert")
    }

    fn text_of(line: &Line<'_>) -> String {
        line.spans.iter().map(|span| span.content.as_ref()).collect()
    }

    /// A web stream has a channel and no album: the combined cell is the
    /// channel ALONE — no ` - ` left dangling and no blank album beside it.
    /// That is the reported complaint ("eliminate the blank album on things
    /// like web streams") in one assertion.
    #[test]
    fn a_stream_row_shows_its_channel_in_the_combined_column() {
        let prop = artist_album_column();
        let line = stream_column_line(
            &prop,
            Some(&meta(Some("Some Channel"))),
            &song("https://www.youtube.com/watch?v=abcdefghijk#s2u-audio"),
            false,
            40,
            &SymbolsConfig::default(),
        )
        .expect("the combined column must be filled by the overlay");
        assert_eq!(text_of(&line), "Some Channel");
    }

    /// **The reported bug.** The combined cell must carry the artist part's
    /// colour. It used to take the *group's* style, which is `None` because a
    /// group keeps its colours on its parts — the cell then painted with the
    /// terminal default (white) and every stream row looked as bright as its
    /// title.
    #[test]
    fn the_combined_cell_keeps_the_artist_parts_colour() {
        let prop = artist_album_column();
        let line = stream_column_line(
            &prop,
            Some(&meta(Some("Some Channel"))),
            &song("https://www.youtube.com/watch?v=abcdefghijk#s2u-audio"),
            false,
            40,
            &SymbolsConfig::default(),
        )
        .expect("the combined column is filled by the overlay");
        let colour = line.spans.first().and_then(|span| span.style.fg);
        assert_eq!(
            colour,
            Some(ratatui::style::Color::Rgb(0x8f, 0x8f, 0x8f)),
            "the cell must paint in the Artist part's grey, not the terminal default"
        );
        assert_ne!(
            colour, None,
            "an unstyled span would inherit the terminal's default colour (white)"
        );
    }

    /// A stream whose channel is not known yet still gets a cell from the
    /// overlay (empty here) rather than the raw `#s2u-audio` link, which is
    /// what the un-overlaid property would print.
    #[test]
    fn a_stream_row_without_a_channel_is_never_the_raw_link() {
        let prop = artist_album_column();
        let line = stream_column_line(
            &prop,
            Some(&meta(None)),
            &song("https://www.youtube.com/watch?v=abcdefghijk#s2u-audio"),
            false,
            40,
            &SymbolsConfig::default(),
        );
        if let Some(line) = line {
            let text = text_of(&line);
            assert!(
                !text.contains("youtube.com"),
                "the combined cell must never fall back to the link: {text}"
            );
            assert!(!text.contains(" - "), "no dangling separator: {text}");
        }
    }

    /// The single-property columns keep working: title and the channel in
    /// their own Artist column.
    #[test]
    fn single_property_columns_are_unchanged() {
        let symbols = SymbolsConfig::default();
        let title = Property::<SongProperty> {
            kind: PropertyKindOrText::Property(SongProperty::Title),
            style: None,
            default: None,
        };
        let artist = Property::<SongProperty> {
            kind: PropertyKindOrText::Property(SongProperty::Artist),
            style: None,
            default: None,
        };
        let meta = meta(Some("Some Channel"));
        let title_line =
            stream_column_line(&title, Some(&meta), &song("x"), false, 40, &symbols)
                .expect("title is ours");
        assert_eq!(text_of(&title_line), "A stream title");
        let artist_line =
            stream_column_line(&artist, Some(&meta), &song("x"), false, 40, &symbols)
                .expect("artist is ours");
        assert_eq!(text_of(&artist_line), "Some Channel");
    }

    /// A long channel is ellipsized to the column, like every other cell.
    #[test]
    fn a_long_channel_is_ellipsized() {
        let prop = artist_album_column();
        let long = "A very long channel name that will not fit";
        let line = stream_column_line(
            &prop,
            Some(&meta(Some(long))),
            &song("x"),
            false,
            12,
            &SymbolsConfig::default(),
        )
        .expect("the combined column is filled");
        let symbols = SymbolsConfig::default();
        let text = text_of(&line);
        assert!(text.width() <= 12, "the cell must fit the column: {text:?}");
        assert!(
            text.ends_with(&symbols.ellipsis),
            "long text ends in the themed ellipsis {:?}: {text:?}",
            symbols.ellipsis
        );
        assert!(long.starts_with(text.trim_end_matches(&symbols.ellipsis)), "it is a prefix: {text:?}");
    }
}

/// 2026-10-24: the pasted-playlist import's `Loading playlist…` row.
///
/// A 1000+ track playlist takes seconds to list (`yt-dlp --flat-playlist`),
/// and the import used to show nothing at all until its rows appeared. The
/// paste flow now switches to the queue and this list paints the loading row,
/// which must sit exactly one line below the last row (where an `Add to queue`
/// import appends) and vanish the moment the rows land.
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod playlist_import_render_tests {
    use ratatui::backend::TestBackend;
    use ratatui::layout::Rect;

    use super::{Areas, QueuePane, SPINNER_FRAMES};
    use crate::ctx::{Ctx, PlaylistImport, QueueTabMode};
    use crate::mpd::commands::Song;
    use crate::tests::fixtures::ctx as fixture_ctx;

    fn ctx_with_rows(n: usize) -> (Ctx, crossbeam::channel::Receiver<crate::shared::events::AppEvent>)
    {
        let app = crossbeam::channel::unbounded();
        let app_rx = app.1.clone();
        let mut ctx = fixture_ctx(
            (app.0, app.1),
            (crossbeam::channel::unbounded().0, crossbeam::channel::unbounded().1),
            (crossbeam::channel::unbounded().0, crossbeam::channel::unbounded().1),
        );
        ctx.queue = (0..n)
            .map(|i| Song {
                id: i as u32 + 1,
                file: format!("/music/track{i}.flac"),
                ..Default::default()
            })
            .collect();
        (ctx, app_rx)
    }

    fn audio_pane(ctx: &Ctx) -> QueuePane {
        ctx.queue_tab.set(QueueTabMode::Audio);
        let mut pane = QueuePane::new(ctx);
        pane.queue.items = QueuePane::local_queue_for_test(ctx);
        pane.queue.state.set_content_len(Some(pane.queue.items.len()));
        pane
    }

    fn draw(pane: &mut QueuePane, ctx: &Ctx) -> Rect {
        let backend = TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| pane.render(frame, Rect::new(0, 0, 80, 24), ctx).unwrap())
            .unwrap();
        pane.areas[Areas::Table]
    }

    fn text_at(pane: &mut QueuePane, ctx: &Ctx, table: Rect, row: u16) -> String {
        let backend = TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| pane.render(frame, Rect::new(0, 0, 80, 24), ctx).unwrap())
            .unwrap();
        let buf = terminal.backend().buffer();
        (table.x..table.x + table.width)
            .map(|x| buf[(x, table.y + row)].symbol().to_owned())
            .collect::<String>()
            .trim_end()
            .to_owned()
    }

    /// The row is drawn immediately below the queue's last row, with a spinner
    /// frame in front of the label.
    #[test]
    fn the_import_paints_a_loading_row_after_the_last_entry() {
        let (ctx, _rx) = ctx_with_rows(3);
        ctx.playlist_import.replace(Some(PlaylistImport { video: false }));
        let mut pane = audio_pane(&ctx);
        let table = draw(&mut pane, &ctx);

        let drawn = text_at(&mut pane, &ctx, table, 3);
        assert!(
            drawn.contains("Loading playlist…"),
            "the loading row follows the last queue row, got {drawn:?}"
        );
        let spinner = drawn.chars().next().expect("a spinner frame leads the line");
        assert!(
            SPINNER_FRAMES.contains(&spinner.to_string().as_str()),
            "the row starts with a queue spinner frame, got {spinner:?}"
        );
    }

    /// Nothing is painted when no import is in flight — the line is a painting,
    /// not a permanent row.
    #[test]
    fn no_import_paints_no_line() {
        let (ctx, _rx) = ctx_with_rows(3);
        let mut pane = audio_pane(&ctx);
        let table = draw(&mut pane, &ctx);
        assert_eq!(text_at(&mut pane, &ctx, table, 3), "");
    }

    /// An empty queue paints it on the first line, so the import is visible
    /// even when there is nothing to append to yet.
    #[test]
    fn an_empty_queue_shows_the_loading_row_at_the_top() {
        let (ctx, _rx) = ctx_with_rows(0);
        ctx.playlist_import.replace(Some(PlaylistImport { video: false }));
        let mut pane = audio_pane(&ctx);
        let table = draw(&mut pane, &ctx);
        assert!(
            text_at(&mut pane, &ctx, table, 0).contains("Loading playlist…"),
            "an empty queue's loading row is the first line"
        );
    }

    /// Finishing the import (its rows landed, or it failed) removes the line.
    #[test]
    fn finishing_the_import_removes_the_line() {
        let (ctx, _rx) = ctx_with_rows(2);
        ctx.playlist_import.replace(Some(PlaylistImport { video: false }));
        let mut pane = audio_pane(&ctx);
        let table = draw(&mut pane, &ctx);
        assert!(text_at(&mut pane, &ctx, table, 2).contains("Loading playlist…"));

        crate::ui::modals::paste::finish_playlist_import(&ctx);
        assert_eq!(ctx.playlist_import.borrow().clone(), None);
        assert_eq!(text_at(&mut pane, &ctx, table, 2), "", "the line is gone");
    }

    /// A video import paints the line in the Video list, after its entries.
    #[test]
    fn a_video_import_paints_the_line_in_the_video_list() {
        let (ctx, _rx) = ctx_with_rows(0);
        ctx.video_playlist.borrow_mut().push(crate::core::mpv::MpvPlaylistEntry::new(
            "one".to_owned(),
            "https://example.invalid/one".to_owned(),
            None,
        ));
        ctx.playlist_import.replace(Some(PlaylistImport { video: true }));
        ctx.queue_tab.set(QueueTabMode::Video);
        let mut pane = QueuePane::new(&ctx);
        pane.video_items_len = ctx.video_playlist.borrow().len() + 1;
        let table = draw(&mut pane, &ctx);

        assert!(
            text_at(&mut pane, &ctx, table, 1).contains("Loading playlist…"),
            "the video list's loading row follows its last entry"
        );

        // And an audio import must not paint in the video list.
        ctx.playlist_import.replace(Some(PlaylistImport { video: false }));
        assert_eq!(text_at(&mut pane, &ctx, table, 1), "");
    }
}
