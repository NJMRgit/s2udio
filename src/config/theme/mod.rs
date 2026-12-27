use std::collections::HashMap;

use ::serde::{Deserialize, Serialize};
use anyhow::{Result, bail};
use cava::{CavaTheme, CavaThemeFile};
use itertools::Itertools;
use level_styles::{LevelStyles, LevelStylesFile};
use properties::{SongFormat, SongFormatFile};
use ratatui::style::{Color, Style};

use self::{
    header::{HeaderConfig, HeaderConfigFile},
    lyrics::{LyricsConfig, LyricsConfigFile},
    progress_bar::{ProgressBarConfig, ProgressBarConfigFile},
    queue_table::{QueueTableColumns, QueueTableColumnsFile},
    scrollbar::ScrollbarConfig,
    style::{StringColor, ToConfigOr},
};
use crate::{
    config::theme::borders::{BorderSetLib, BorderSetLibFile},
    mpd::commands::metadata_tag::MetadataTag,
};

pub mod borders;
pub mod cava;
mod header;
pub mod level_styles;
mod lyrics;
mod progress_bar;
pub mod properties;
pub mod queue_table;
mod scrollbar;
pub mod style;
pub mod volume_slider;

pub use style::{ConfigColor, Modifiers, StyleFile};

pub use self::{
    queue_table::{PercentOrLength, SongTableColumn},
    scrollbar::ScrollbarConfigFile,
};
use super::{
    defaults,
    tabs::{PaneConversionError, PaneOrSplitFile, SizedPaneOrSplit},
};


#[derive(derive_more::Debug, Clone)]
pub struct UiConfig {
    pub draw_borders: bool,
    pub background_color: Option<Color>,
    pub header_background_color: Option<Color>,
    pub modal_background_color: Option<Color>,
    pub modal_backdrop: bool,
    /// Draw a border-only marquee around the rows a mouse drag is selecting.
    /// Off by default: the marked-row highlight already shows the band, and a
    /// marquee necessarily covers the band's outer cells (a list has no gutter
    /// to draw into).
    pub band_rect: bool,
    pub text_color: Option<Color>,
    /// The text color as configured in the theme file. The blur accent
    /// derivation never touches it, so the queue and the tab lists'
    /// secondary text keep the same static look while borders / cava /
    /// controls follow the accent.
    pub list_text_color: Option<Color>,
    pub preview_label_style: Style,
    pub preview_metadata_group_style: Style,
    pub borders_style: Style,
    pub highlighted_item_style: Style,
    pub current_item_style: Style,
    /// Highlight for multi-selected (marked) rows: the selection highlight
    /// effect with a lighter background (derived by `derive_theme_accents`).
    pub marked_item_style: Style,
    /// Highlight for the row under the mouse: the selection highlight effect
    /// slightly brighter (bg 0.58 vs the selection's 0.50) but dimmer than
    /// multi-selected rows (0.65). `derive_theme_accents` owns its background
    /// only; the theme's own foreground and modifiers are kept, so hovered
    /// rows do not have to share `current_item_style`'s ink. When the theme
    /// omits `hovered_item_style`, it is seeded from `current_item_style`.
    pub hovered_item_style: Style,
    pub highlight_border_style: Style,
    pub column_widths: [u16; 3],
    pub browser_song_format: SongFormat,
    pub symbols: SymbolsConfig,
    pub progress_bar: ProgressBarConfig,
    pub tab_bar: TabBar,
    pub scrollbar: Option<ScrollbarConfig>,
    pub song_table_format: Vec<SongTableColumn>,
    pub song_table_album_separator: AlbumSeparator,
    pub header_column_widths: [u16; 3],
    pub header: HeaderConfig,
    pub layout: SizedPaneOrSplit,
    pub components: HashMap<String, SizedPaneOrSplit>,
    pub format_tag_separator: String,
    pub multiple_tag_resolution_strategy: TagResolutionStrategy,
    pub level_styles: LevelStyles,
    pub lyrics: LyricsConfig,
    pub cava: CavaTheme,
    pub border_symbol_sets: BorderSetLib,
}

impl Default for UiConfig {
    fn default() -> Self {
        UiConfigFile::default()
            .try_into()
            .expect("Default UiConfigFile should convert successfully")
    }
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct UiConfigFile {
    pub(super) draw_borders: bool,
    pub(super) symbols: SymbolsFile,
    pub(super) tab_bar: TabBarFile,
    pub(super) progress_bar: ProgressBarConfigFile,
    pub(super) scrollbar: Option<ScrollbarConfigFile>,
    pub(super) browser_column_widths: Vec<u16>,
    pub(super) browser_song_format: SongFormatFile,
    pub(super) background_color: Option<String>,
    pub(super) text_color: Option<String>,
    pub(super) preview_label_style: StyleFile,
    pub(super) preview_metadata_group_style: StyleFile,
    #[deprecated]
    pub(super) header_background_color: Option<String>,
    pub(super) modal_background_color: Option<String>,
    pub(super) modal_backdrop: bool,
    pub(super) band_rect: bool,
    pub(super) borders_style: Option<StyleFile>,
    pub(super) highlighted_item_style: Option<StyleFile>,
    pub(super) current_item_style: Option<StyleFile>,
    /// Optional independent style for the row under the mouse. Omitted =
    /// inherit `current_item_style` (and the accent-derived hover background
    /// when `text_color` is set).
    pub(super) hovered_item_style: Option<StyleFile>,
    pub(super) highlight_border_style: Option<StyleFile>,
    #[deprecated]
    pub(super) show_song_table_header: bool,
    pub(super) song_table_format: QueueTableColumnsFile,
    pub(super) song_table_album_separator: AlbumSeparator,
    pub(super) header_column_widths: Vec<u16>,
    pub(super) header: HeaderConfigFile,
    pub(super) default_album_art_path: Option<String>,
    pub(super) layout: PaneOrSplitFile,
    pub(super) components: HashMap<String, PaneOrSplitFile>,
    pub(super) format_tag_separator: String,
    pub(super) multiple_tag_resolution_strategy: TagResolutionStrategy,
    pub(super) level_styles: LevelStylesFile,
    pub(super) lyrics: LyricsConfigFile,
    pub(super) cava: CavaThemeFile,
    pub border_symbol_sets: BorderSetLibFile,
}

impl UiConfigFile {
    fn stock_default() -> Self {
        Self {
            layout: PaneOrSplitFile::default(),
            default_album_art_path: None,
            draw_borders: true,
            background_color: None,
            text_color: None,
            header_background_color: None,
            show_song_table_header: false,
            header_column_widths: vec![30, 40, 30],
            header: HeaderConfigFile::default(),
            modal_background_color: None,
            // On by default: the backdrop is the thing that makes a modal
            // read as "in front of" the app (Settings -> appearance turns it
            // off).
            modal_backdrop: true,
            band_rect: false,
            borders_style: Some(StyleFile {
                fg: Some("blue".to_string()),
                bg: None,
                modifiers: None,
            }),
            highlighted_item_style: Some(StyleFile {
                fg: Some("blue".to_string()),
                bg: None,
                modifiers: Some(Modifiers::Bold),
            }),
            current_item_style: Some(StyleFile {
                fg: Some("black".to_string()),
                bg: Some("blue".to_string()),
                modifiers: Some(Modifiers::Bold),
            }),
            hovered_item_style: None,
            highlight_border_style: Some(StyleFile {
                fg: Some("blue".to_string()),
                bg: None,
                modifiers: None,
            }),
            tab_bar: TabBarFile {
                enabled: false,
                active_style: Some(StyleFile {
                    fg: Some("black".to_string()),
                    bg: Some("blue".to_string()),
                    modifiers: Some(Modifiers::Bold),
                }),
                inactive_style: Some(StyleFile { fg: None, bg: None, modifiers: None }),
            },
            browser_column_widths: vec![20, 38, 42],
            progress_bar: ProgressBarConfigFile::default(),
            scrollbar: Some(ScrollbarConfigFile::default()),
            symbols: SymbolsFile {
                song: "S".to_owned(),
                dir: "D".to_owned(),
                playlist: defaults::playlist_symbol(),
                marker: "M".to_owned(),
                ellipsis: Some("...".to_owned()),
                song_style: None,
                dir_style: None,
                playlist_style: None,
            },
            song_table_format: QueueTableColumnsFile::default(),
            song_table_album_separator: AlbumSeparator::default(),
            browser_song_format: SongFormatFile::default(),
            format_tag_separator: " | ".to_owned(),
            multiple_tag_resolution_strategy: TagResolutionStrategy::default(),
            preview_label_style: StyleFile {
                fg: Some("yellow".to_string()),
                bg: None,
                modifiers: None,
            },
            preview_metadata_group_style: StyleFile {
                fg: Some("yellow".to_string()),
                bg: None,
                modifiers: Some(Modifiers::Bold),
            },
            level_styles: LevelStylesFile::default(),
            components: defaults::components(),
            lyrics: LyricsConfigFile::default(),
            cava: CavaThemeFile::default(),
            border_symbol_sets: BorderSetLibFile::default(),
        }
    }
}

impl Default for UiConfigFile {
    fn default() -> Self {
        thread_local! {
            static PARSING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        }
        PARSING.with(|parsing| {
            if parsing.get() {
                return Self::stock_default();
            }
            parsing.set(true);
            let result = ron::from_str(include_str!("../../../assets/example_theme.ron"))
                .expect("Failed to parse default theme");
            parsing.set(false);
            result
        })
    }
}

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum AlbumSeparator {
    #[default]
    None,
    Underline,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TabBarFile {
    // deprecated
    #[serde(default = "defaults::bool::<false>")]
    pub(super) enabled: bool,
    pub(super) active_style: Option<StyleFile>,
    pub(super) inactive_style: Option<StyleFile>,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct TabBar {
    pub active_style: Style,
    pub inactive_style: Style,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SymbolsFile {
    pub(super) song: String,
    pub(super) dir: String,
    #[serde(default = "defaults::playlist_symbol")]
    pub(super) playlist: String,
    pub(super) marker: String,
    pub(super) ellipsis: Option<String>,
    pub(super) song_style: Option<StyleFile>,
    pub(super) dir_style: Option<StyleFile>,
    pub(super) playlist_style: Option<StyleFile>,
}

#[derive(Debug, Default, Clone)]
pub struct SymbolsConfig {
    pub song: String,
    pub dir: String,
    pub playlist: String,
    pub marker: String,
    pub ellipsis: String,
    pub song_style: Option<Style>,
    pub dir_style: Option<Style>,
    pub playlist_style: Option<Style>,
}

impl From<SymbolsFile> for SymbolsConfig {
    fn from(value: SymbolsFile) -> Self {
        Self {
            song: value.song,
            dir: value.dir,
            playlist: value.playlist,
            marker: value.marker,
            ellipsis: value.ellipsis.unwrap_or_else(|| "...".to_string()),
            song_style: value
                .song_style
                .map(|s| s.to_config_or(None, None))
                .transpose()
                .unwrap_or_default(),
            dir_style: value
                .dir_style
                .map(|s| s.to_config_or(None, None))
                .transpose()
                .unwrap_or_default(),
            playlist_style: value
                .playlist_style
                .map(|s| s.to_config_or(None, None))
                .transpose()
                .unwrap_or_default(),
        }
    }
}
#[derive(Default, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum TagResolutionStrategy {
    First,
    Last,
    #[default]
    All,
    Nth(usize),
}

impl TagResolutionStrategy {
    pub fn resolve<'a>(self, tag: &'a MetadataTag, separator: &str) -> std::borrow::Cow<'a, str> {
        match self {
            TagResolutionStrategy::First => tag.first().into(),
            TagResolutionStrategy::Last => tag.last().into(),
            TagResolutionStrategy::All => tag.join(separator),
            TagResolutionStrategy::Nth(idx) => tag.nth(idx).into(),
        }
    }
}

// Converts all components while also resolving dependencies between them. If a
// component is missing but is present in the source map it will be skipped and
// the resolution will be retried in the next loop over. Only when component is
// truly missing or a different kind of error occurs will the conversion fail.
fn convert_components(
    value: HashMap<String, PaneOrSplitFile>,
    border_set_lib: &BorderSetLib,
) -> Result<HashMap<String, SizedPaneOrSplit>> {
    let mut result = HashMap::new();
    let mut components = value.into_iter().collect_vec();

    let mut i = 0usize;
    let mut last_size = components.len();
    let mut same_size_count = 0;
    loop {
        let current = components.get(i.checked_rem(components.len()).unwrap_or(0));
        match current {
            Some((name, pane)) => match pane.convert(&result, border_set_lib) {
                Ok(v) => {
                    result.insert(name.to_owned(), v);
                    components.remove(i % components.len());
                }
                Err(PaneConversionError::MissingComponent(missing_name))
                    if components.iter().any(|(n, _)| n == &missing_name) =>
                {
                    i += 1;
                }
                err @ Err(_) => {
                    err?;
                }
            },
            None => break,
        }

        let remaining = components.len();
        if last_size == remaining {
            same_size_count += 1;
        } else {
            same_size_count = 0;
        }

        if same_size_count > remaining {
            bail!(
                "Failed to resolve components. Circular dependency detected. Components: {:?}",
                components.iter().map(|(name, _)| name).collect::<Vec<_>>()
            );
        }

        last_size = remaining;
    }

    log::debug!(result:?; "Converted components");

    Ok(result)
}

impl TryFrom<UiConfigFile> for UiConfig {
    type Error = anyhow::Error;

    #[allow(clippy::similar_names)]
    fn try_from(value: UiConfigFile) -> Result<Self, Self::Error> {
        let bg_color = StringColor(value.background_color).to_color()?;
        let header_bg_color = StringColor(value.header_background_color).to_color()?.or(bg_color);
        let fallback_border_fg = Color::White;
        let border_set_lib: BorderSetLib = value.border_symbol_sets.try_into()?;
        let components = convert_components(value.components, &border_set_lib)?;
        let current_item_style = value.current_item_style.to_config_or(None, None)?;
        let hovered_item_style = match value.hovered_item_style {
            Some(style) => style.to_config_or(None, None)?,
            None => current_item_style,
        };

        Ok(Self {
            layout: value.layout.convert(&components, &border_set_lib)?,
            components,
            cava: value.cava.into_config(bg_color)?,
            background_color: bg_color,
            draw_borders: value.draw_borders,
            format_tag_separator: value.format_tag_separator,
            multiple_tag_resolution_strategy: value.multiple_tag_resolution_strategy,
            modal_background_color: StringColor(value.modal_background_color)
                .to_color()?
                .or(bg_color),
            modal_backdrop: value.modal_backdrop,
            band_rect: value.band_rect,
            text_color: StringColor(value.text_color.clone()).to_color()?,
            list_text_color: StringColor(value.text_color).to_color()?,
            header_background_color: header_bg_color,
            borders_style: value.borders_style.to_config_or(Some(fallback_border_fg), None)?,
            highlight_border_style: value
                .highlight_border_style
                .to_config_or(Some(Color::Blue), None)?,
            symbols: value.symbols.into(),
            scrollbar: value.scrollbar.map(|sc| sc.into_config(fallback_border_fg)).transpose()?,
            progress_bar: value.progress_bar.into_config()?,
            song_table_format: TryInto::<QueueTableColumns>::try_into(value.song_table_format)?.0,
            song_table_album_separator: value.song_table_album_separator,
            header_column_widths: [
                value.header_column_widths[0],
                value.header_column_widths[1],
                value.header_column_widths[2],
            ],
            header: value.header.try_into()?,
            column_widths: [
                value.browser_column_widths[0],
                value.browser_column_widths[1],
                value.browser_column_widths[2],
            ],
            tab_bar: TabBar {
                active_style: value
                    .tab_bar
                    .active_style
                    .to_config_or(Some(Color::Black), Some(Color::Blue))?,
                inactive_style: value.tab_bar.inactive_style.to_config_or(None, header_bg_color)?,
            },
            highlighted_item_style: value.highlighted_item_style.to_config_or(None, None)?,
            current_item_style,
            marked_item_style: Style::default(),
            hovered_item_style,
            browser_song_format: TryInto::<SongFormat>::try_into(value.browser_song_format)?,
            preview_label_style: value.preview_label_style.to_config_or(None, None)?,
            preview_metadata_group_style: value
                .preview_metadata_group_style
                .to_config_or(None, None)?,
            level_styles: value.level_styles.try_into()?,
            lyrics: value.lyrics.try_into()?,
            border_symbol_sets: border_set_lib,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod hovered_style_tests {
    use ratatui::style::{Color, Modifier};

    use super::{UiConfig, UiConfigFile};

    fn parse(theme: &str) -> UiConfig {
        ron::from_str::<UiConfigFile>(theme)
            .expect("the theme snippet parses")
            .try_into()
            .expect("the theme snippet converts")
    }

    const INDEPENDENT_HOVER_THEME: &str = r##"#![enable(implicit_some)]
#![enable(unwrap_newtypes)]
#![enable(unwrap_variant_newtypes)]
(
    highlighted_item_style: (fg: "white", modifiers: "Bold"),
    current_item_style: (fg: "#000000", bg: "#347e99", modifiers: "Bold"),
    hovered_item_style: (fg: "#ffffff", bg: "#205366", modifiers: "Bold"),
    text_color: None,
)"##;

    #[test]
    fn a_theme_sets_an_independent_hovered_foreground() {
        let theme = parse(INDEPENDENT_HOVER_THEME);
        assert_eq!(theme.current_item_style.fg, Some(Color::Rgb(0, 0, 0)));
        assert_eq!(theme.hovered_item_style.fg, Some(Color::Rgb(255, 255, 255)));
        assert_eq!(
            theme.hovered_item_style.bg,
            Some(Color::Rgb(0x20, 0x53, 0x66)),
            "the explicit hover background survives when text_color is off"
        );
        assert_eq!(theme.hovered_item_style.add_modifier, Modifier::BOLD);
    }

    #[test]
    fn an_omitted_hovered_style_inherits_the_current_one() {
        let mut file = UiConfigFile::stock_default();
        file.text_color = None;
        file.hovered_item_style = None;
        let theme: UiConfig = file.try_into().unwrap();
        assert_eq!(theme.hovered_item_style, theme.current_item_style);
    }

    #[test]
    fn accent_derivation_keeps_the_hovered_foreground_and_modifiers() {
        let mut theme = parse(INDEPENDENT_HOVER_THEME);
        let accent = Color::Rgb(0x8f, 0x8f, 0x8f);
        theme.text_color = Some(accent);
        crate::config::derive_theme_accents(&mut theme);

        assert_eq!(theme.current_item_style.fg, Some(Color::Rgb(0, 0, 0)));
        assert_eq!(
            theme.hovered_item_style.fg,
            Some(Color::Rgb(255, 255, 255)),
            "deriving the accent must not copy current_item_style.fg onto hover"
        );
        assert_eq!(theme.hovered_item_style.add_modifier, Modifier::BOLD);
        assert_eq!(
            theme.current_item_style.bg,
            Some(crate::config::scale_color(accent, 0.50))
        );
        assert_eq!(
            theme.hovered_item_style.bg,
            Some(crate::config::scale_color(accent, 0.58)),
            "the accent still owns the hover background"
        );
    }

    #[test]
    fn an_omitted_hovered_style_still_gets_the_accent_background() {
        let theme_without_hover = r##"#![enable(implicit_some)]
#![enable(unwrap_newtypes)]
#![enable(unwrap_variant_newtypes)]
(
    current_item_style: (fg: "#000000", bg: "#347e99", modifiers: "Bold"),
    hovered_item_style: None,
    text_color: Some("#8f8f8f"),
)"##;
        let mut theme = parse(theme_without_hover);
        let accent = Color::Rgb(0x8f, 0x8f, 0x8f);
        crate::config::derive_theme_accents(&mut theme);

        assert_eq!(theme.hovered_item_style.fg, Some(Color::Rgb(0, 0, 0)));
        assert_eq!(theme.hovered_item_style.add_modifier, Modifier::BOLD);
        assert_eq!(
            theme.hovered_item_style.bg,
            Some(crate::config::scale_color(accent, 0.58))
        );
        assert_ne!(
            theme.hovered_item_style.bg, theme.current_item_style.bg,
            "the derived hover background stays distinct from selection"
        );
    }
}
