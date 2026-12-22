use std::{path::PathBuf, time::Duration};

use anyhow::Result;
use crossterm::event::KeyEvent;
use serde::{Deserialize, Serialize};

use super::{
    ipc::ipc_stream::IpcStream,
    lrc::LrcIndex,
    mouse_event::MouseEvent,
    mpd_query::{MpdCommand, MpdQuery, MpdQueryResult, MpdQuerySync},
};
use crate::{
    config::{
        Config, Size,
        cli::{Command, RemoteCommandQuery},
        keys::Key,
        tabs::PaneType,
        theme::UiConfig,
    },
    mpd::{QueuePosition, commands::IdleEvent},
    shared::{
        keys::ActionEvent,
        lrc::LrcMetadata,
        ytdlp::{
            DownloadId, StreamDownloadSpec, YtDlpDownloadError, YtDlpDownloadResult, YtDlpHost,
            YtDlpItem, YtDlpPlaylist, YtDlpSearchItem,
        },
    },
    ui::{UiAppEvent, image::facade::EncodedImage},
};

#[derive(Debug)]
#[allow(unused)]
pub(crate) enum ClientRequest {
    Query(MpdQuery),
    QuerySync(MpdQuerySync),
    Command(MpdCommand),
}

/// Round 79 (79-1): what a playlist link should do once its items are
/// known — the paste popup's playlist rows and the CLI's playlist import.
#[derive(Debug, Clone)]
pub enum PlaylistAction {
    /// Download every track into the yt-dlp cache and append it to the
    /// queue in playlist order. `autoplay` starts the first track that
    /// lands (`Import and play`); `position` is where the first entry
    /// goes (None = end of the queue).
    ImportToQueue {
        position: Option<QueuePosition>,
        autoplay: bool,
    },
    /// Round 83: queue the playlist's items **without downloading them**.
    /// Each item's stream URL is resolved in the background and the entry
    /// is added as it lands (`audio` → the MPD queue, else the persistent
    /// video playlist). `autoplay` inserts the first entry after the one
    /// playing now and starts it; without it every item appends to the
    /// end.
    QueueStreams { audio: bool, autoplay: bool },
    /// Round 82: the playlist's items are known — open the picker the row
    /// asked for (which videos of the playlist to act on); the remaining
    /// steps (audio/video, target) are modals in the UI.
    Pick(PlaylistPick),
}

/// Round 82: the picker a `[Playlist]` row opens once the playlist's items
/// are resolved.
#[derive(Debug, Clone, Copy)]
pub enum PlaylistPick {
    /// Multi-select the videos, then Audio/Video, then the stored playlist
    /// to add them to.
    AddToPlaylist,
    /// Multi-select the videos, then Audio/Video, then a name for the new
    /// playlist.
    CreatePlaylist,
    /// Save every track of the playlist as its own file
    /// (`Download > <kind> > All files`).
    SaveAll { audio_only: bool },
    /// Multi-select the videos and save those as their own files
    /// (`Download > <kind> > Select files`).
    SaveSelected { audio_only: bool },
}

#[allow(unused)]
pub(crate) enum WorkRequest {
    IndexLyrics {
        lyrics_dir: String,
    },
    IndexSingleLrc {
        /// Absolute path to the lrc file
        path: PathBuf,
    },
    SearchYt {
        query: String,
        kind: YtDlpHost,
        limit: usize,
        interactive: bool,
        position: Option<QueuePosition>,
    },
    /// Round 96: a query typed into the Queue tab's YouTube search modal
    /// (`Shift+S`). Unlike `SearchYt`, nothing is downloaded or queued — the
    /// items go straight back to the open modal as
    /// `WorkDone::SearchYtModalResults`, tagged with `request_id` so a slow
    /// reply to an older query cannot overwrite a newer one.
    SearchYtModal {
        request_id: u64,
        query: String,
        kind: YtDlpHost,
        limit: usize,
    },
    YtDlpDownload {
        id: DownloadId,
        url: YtDlpItem,
        /// The stream-download spec (None = the classic cache-dir
        /// download from a search).
        spec: Option<StreamDownloadSpec>,
    },
    YtDlpResolvePlaylist {
        playlist: YtDlpPlaylist,
        /// What to do with the resolved items (round 79).
        action: PlaylistAction,
    },
    /// Fetch the radio-browser.info station directory on the work thread;
    /// the result is delivered to the Radio pane like an MPD query result.
    FetchRadioDirectory {
        location: Option<crate::config::radio::GeoLocation>,
        cache_dir: Option<PathBuf>,
    },

    /// Resolve one or more YouTube/Soundcloud/NicoVideo URLs to direct
    /// stream URLs via `yt-dlp -g`, so MPD can play them without a
    /// download/cache step.
    ResolveYtStreams {
        urls: Vec<String>,
        /// What to do with the resolved streams once they are known.
        action: crate::ui::modals::paste::YtAction,
        /// The play-request generation for a **user "play this now"**
        /// resolve (2026-10-25, `shared::ytdlp::play_request`); `None` for
        /// every other resolve (queue appends, the look-ahead swap, metadata
        /// warms, the automatic decode-error recovery). A stale generation
        /// means a newer play request has superseded this one: the pool skips
        /// the job and the result is dropped, so a slow resolve can never
        /// play the entry the user has moved on from.
        play_stamp: Option<u64>,
        /// Round 111: fetch only the display metadata (title, channel,
        /// duration, thumbnail, chapters) with `yt-dlp --print`, skipping the
        /// stream URL — ~1.6 s instead of the full resolve's ~2.6 s, and
        /// kilobytes instead of megabytes. The selection-time warm uses this:
        /// a merely-selected row needs its description/artwork, not a
        /// playable URL. 2026-11-04: the **video** actions use it too — their
        /// entry plays the watch link through mpv, so the stream URL is
        /// discarded anyway, and the `-J` shape pays the s2u-yt wrapper's
        /// media-URL probe for it (measured 12.0 s against 2.6 s).
        /// Everything that plays through MPD passes `false` and gets the full
        /// resolve.
        meta_only: bool,
    },

    /// 2026-11-04: the **early name** of freshly pasted video links — one
    /// cheap oEmbed request per link (measured 0.12 s), so the Video list's
    /// resolving rows show the real title while `yt-dlp` still works. Best
    /// effort: a link with no oEmbed endpoint, or a failed request, is simply
    /// absent from the answer.
    ProbeYtTitles { links: Vec<String> },

    /// Fetch the Jellyfin library tree (views of the server).
    FetchJellyfinViews,
    /// The Home page's three shelves (Continue Watching / Next Up /
    /// Recently Added) in one work-thread round trip.
    FetchJellyfinHome,
    /// An item's ancestor chain (library → series → season), so a search
    /// jump can open the library tree on the item.
    FetchJellyfinAncestors {
        item_id: String,
    },
    /// Children of a Jellyfin folder/view (non-music views).
    FetchJellyfinFolder {
        parent_id: String,
    },
    /// Artists of a music library view.
    FetchJellyfinArtists {
        view_id: String,
    },
    /// Albums of an artist.
    FetchJellyfinAlbums {
        artist_id: String,
    },
    /// Songs of an album.
    FetchJellyfinSongs {
        album_id: String,
    },
    /// Metadata of a single item (for the mpv now-playing info).
    FetchJellyfinItem {
        item_id: String,
    },
    /// The saved resume position of an item.
    FetchJellyfinResume {
        item_id: String,
    },
    /// The primary image (poster / episode preview) of an item, with an
    /// optional fallback — e.g. the series poster when a season has no
    /// image of its own. The result reports `item_id`, so the caller can
    /// match it to the selection regardless of which fetch succeeded.
    FetchJellyfinImage {
        item_id: String,
        fallback_item_id: Option<String>,
    },
    /// One typed image of an item for the Home poster wall, tagged so the
    /// pane can key it by carousel slot kind (the same item can be shown as
    /// a 16:9 preview and as a poster). `image_type` is tried first, then
    /// the item's `Primary`, then `fallback_item_id`'s `Primary`.
    FetchJellyfinImageTagged {
        tag: String,
        item_id: String,
        fallback_item_id: Option<String>,
        image_type: crate::jellyfin::JfImageType,
    },
    /// The primary image of the video currently playing in mpv, shown as
    /// the album art while the video plays.
    FetchJellyfinVideoArt {
        item_id: String,
    },
    /// Download a YouTube video's thumbnail so it can be shown as album art
    /// while its audio stream plays.
    FetchYtThumbnail {
        url: String,
    },
    /// Download a thumbnail to `<cache_dir>/mpris-art` for the MPRIS bridge
    /// (mpDris2 serves it as the album art of the current stream).
    SaveMprisArt {
        url: String,
        /// Trim the letterbox bars off the downloaded stream thumbnail, so
        /// the desktop media controls match the (cropped) album-art pane.
        /// Follows `album_art.crop_letterbox`.
        crop_letterbox: bool,
    },
    /// Download a YouTube video's thumbnail to the mpv-mpris poster file so
    /// the MPRIS bridge shows it while the video plays in mpv.
    SaveMpvMprisArt {
        url: String,
        cache_dir: Option<PathBuf>,
        /// See [`Self::SaveMprisArt`]'s field of the same name.
        crop_letterbox: bool,
    },
    /// Fetch a Jellyfin item's metadata + primary image so the MPRIS bridge
    /// can show the episode/movie title and thumbnail for a playing stream.
    FetchJellyfinMpris {
        item_id: String,
    },
    /// Chapter markers of a Jellyfin item (`Fields=Chapters`).
    FetchJellyfinChapters {
        item_id: String,
    },
    /// An episode's whole season, fetched so mpv can play it as a playlist
    /// starting at the clicked episode.
    FetchJellyfinSeason {
        season_id: String,
        episode_id: String,
    },
    /// Server-side search across the user's libraries (round 60 B2,
    /// Jellyfin `SearchHints`).
    FetchJellyfinSearch {
        query: String,
    },
    /// Chapter markers of a local file (via ffprobe).
    FetchFileChapters {
        file: String,
    },

    /// States/provinces of a country, for the Radio pane's country groups.
    FetchRadioStates {
        /// Country name (for routing the result back).
        country: String,
        /// ISO country code (for the state-list query).
        country_code: Option<String>,
    },
    /// The top-100 most-voted stations of a country, to complete or refresh
    /// a region's cached station list.
    FetchRadioCountryStations {
        country: String,
        country_code: String,
    },
    /// All stations of a state/province, for the Radio pane's state groups.
    FetchRadioStateStations {
        country: String,
        state: String,
    },
    Command(Command),
    ResizeImage(Box<dyn FnOnce() -> Result<EncodedImage> + Send + Sync>),
    /// Prepare a torrent stream (M2): start the rqbit engine, add the
    /// torrent, pick the largest playable file and build the mpv stream
    /// URL. Runs on the work thread; the engine is moved back to the UI
    /// (`WorkDone::TorrentStreamPrepared`) so it stays alive. Round 54:
    /// this is the PLAIN-stream path only — committed downloads run on
    /// the `s2udio dl` daemon (see `WorkRequest::StartDlDaemon`).
    PlayTorrent {
        item: crate::core::torrent::TorrentItem,
    },
    /// Start the round-54 downloader daemon (`s2udio dl serve`, detached,
    /// survives the TUI) if it is not running. The work thread spawns it
    /// and waits for its READY line (≤ 15 s); the outcome arrives as
    /// `WorkDone::DlDaemonStarted`. Only the first committed action per
    /// daemon lifetime needs to send this.
    StartDlDaemon,
    /// Watch a pending "Preparing downloader…" wait (round 54, the
    /// "Stream and download" / "Download & Play" wait window): polls the
    /// daemon's response file for `request_id` until it appears, the
    /// request is cancelled (Esc — `cancel` fires), or the daemon proves
    /// dead. One `AppEvent::DlWaitReady` is sent, then the thread exits.
    WatchDlResponse {
        /// The request id whose response file the thread polls.
        request_id: String,
        /// The wait window's cancel signal (Esc on the wait modal).
        cancel: crossbeam::channel::Receiver<()>,
    },
    /// Scan a pasted torrent/magnet (round 17): start the engine, add the
    /// torrent, wait (round 18: **open-ended**, no deadline) for its
    /// metainfo. The scan reports **two phases**:
    ///
    /// 1. `WorkDone::TorrentScanFiles` — the metainfo arrived: the file
    ///    list is known and the torrent picker renders its rows (Download
    ///    is already usable).
    /// 2. `WorkDone::TorrentScanned` — the engine reports the torrent
    ///    `live` and can serve streams, which un-gates the picker's
    ///    Stream button.
    ///
    /// `WorkDone::TorrentScanProgress` ticks once a second throughout, for
    /// the picker's wait line. The scan runs on its own thread.
    ScanTorrent {
        item: crate::core::torrent::TorrentItem,
        /// Per-scan cancel signal (round 18): the paste popup's close hook
        /// fires it when the user dismisses the popup, so the scan thread
        /// stops waiting and drops the engine promptly (no orphan rqbit).
        cancel: crossbeam::channel::Receiver<()>,
    },
}

#[derive(Debug)]
#[allow(clippy::large_enum_variant)] // the instances are short lived events, its fine.
pub(crate) enum WorkDone {
    LyricsIndexed {
        index: LrcIndex,
    },
    SingleLrcIndexed {
        path: PathBuf,
        metadata: Option<LrcMetadata>,
    },
    MpdCommandFinished {
        id: &'static str,
        target: Option<PaneType>,
        data: MpdQueryResult,
    },
    ImageResized {
        data: Result<EncodedImage>,
    },
    /// The resolved direct stream info (URL, title, thumbnail,
    /// description) for a pasted YouTube-style link.
    YtStreamsResolved {
        info: Vec<crate::shared::ytdlp::YtStreamInfo>,
        action: crate::ui::modals::paste::YtAction,
        /// URLs that could not be resolved.
        failures: Vec<String>,
        /// The play-request generation the resolve was stamped with, echoed
        /// back so the event loop can drop a superseded result and clear the
        /// pending play it belonged to (2026-10-25).
        play_stamp: Option<u64>,
    },
    /// 2026-11-04: the early titles the oEmbed probe found for freshly pasted
    /// video links — the Video list's resolving rows take their name from
    /// here while `yt-dlp` still works (see [`WorkRequest::ProbeYtTitles`]).
    YtTitlesProbed {
        titles: Vec<crate::shared::ytdlp::EarlyTitle>,
    },
    /// Result of a Jellyfin API fetch, routed to the Jellyfin pane.
    JellyfinFetched {
        id: &'static str,
        data: crate::jellyfin::JellyfinResult,
    },
    SearchYtResults {
        items: Vec<YtDlpSearchItem>,
        position: Option<QueuePosition>,
        interactive: bool,
    },
    /// Round 96: the reply to `WorkRequest::SearchYtModal`, handed to the
    /// open search modal (never queued, never downloaded). An error is
    /// carried here rather than returned as `Err`, so the modal can show it
    /// in place instead of leaving a stuck "Searching…" row and a status-bar
    /// message.
    SearchYtModalResults {
        request_id: u64,
        items: Vec<YtDlpSearchItem>,
        error: Option<String>,
    },
    YtDlpPlaylistResolved {
        urls: Vec<YtDlpItem>,
        /// What the request asked to do with the resolved items.
        action: PlaylistAction,
    },
    /// Listing a playlist failed (2026-10-24). Carried as a result rather than
    /// returned as an `error` — the round-96 pattern — so the failure clears
    /// the import's `Loading playlist…` row and says what happened, instead of
    /// leaving a stuck row behind for a generic status message.
    YtDlpPlaylistFailed {
        /// What the request asked to do; the same request's action.
        action: PlaylistAction,
        error: String,
    },
    YtDlpDownloaded {
        id: DownloadId,
        result: Result<YtDlpDownloadResult, YtDlpDownloadError>,
        /// The stream-download spec the request was queued with (None for
        /// classic cache-dir downloads).
        spec: Option<StreamDownloadSpec>,
    },
    /// A torrent stream is prepared (M2): the rqbit engine is running and
    /// `stream_url` is ready for mpv. The engine handle is moved to the UI
    /// (kept in `Ctx.torrent_engine` — its `Drop` kills rqbit when the app
    /// exits; M4 replaces this with the full session lifecycle). Round 54:
    /// this is the PLAIN-stream path only (committed downloads run on the
    /// `s2udio dl` daemon).
    TorrentStreamPrepared {
        /// The item's canonical scan key (round 20): the UI registers the
        /// prepared single-file scan under it so a repeat paste reuses the
        /// engine instead of spawning a second rqbit on the same cache.
        key: String,
        /// The running engine, kept alive for the whole mpv session.
        engine: crate::core::torrent::TorrentEngine,
        /// The mpv stream URL
        /// (`http://127.0.0.1:<port>/torrents/<id>/stream/<file_idx>`).
        stream_url: String,
        /// The torrent's display name (rqbit details, or the item label).
        torrent_name: String,
        /// The picked file's name (used as the mpv playlist title).
        file_name: String,
        /// The engine's torrent id.
        torrent_id: String,
        /// The picked file's positional index in the torrent's file list.
        file_idx: usize,
        /// The picked file's length in bytes.
        file_length: u64,
        /// The torrent's infohash (canonical lowercase hex) when rqbit
        /// reported it — registered scan reuse + the round-54 daemon
        /// routing decision need it.
        info_hash: Option<String>,
    },
    /// The round-54 downloader daemon finished starting (or failed to):
    /// the "Preparing downloader…" wait window shows the failure; a
    /// successful start is also detected by the response watcher, so this
    /// is mostly an early-error channel.
    DlDaemonStarted {
        result: Result<(), String>,
    },
    /// A torrent/magnet scan finished (round 17). The UI stores the scan
    /// (engine + torrent id + file list) in `Ctx.torrent_scans` keyed by
    /// the item and refreshes the paste popup: the `[Torrent]` section
    /// swaps its "Loading…" row for the play actions the scan enables.
    TorrentScanned {
        /// The item's raw source string (the magnet URI or the `.torrent`
        /// path/URL) — the key `Ctx.torrent_scans` is indexed by (the
        /// popup renders the item's own label).
        key: String,
        /// The scan outcome: the running engine + torrent id + file list,
        /// or the error (dead magnet, missing engine binary, …).
        result: Result<crate::core::torrent::TorrentScan, String>,
    },
    /// A torrent scan's **file list landed** (phase 3 of the scan): the
    /// metainfo arrived and the file list is known, but the engine may not
    /// serve streams yet (`live`, phase 4). The torrent picker renders its
    /// rows from this event and gates ONLY its Stream button on phase 4 —
    /// Download is already usable. Sent **once** per scan, before
    /// `TorrentScanned`.
    TorrentScanFiles {
        /// The item's raw source string — the same key as `TorrentScanned`.
        key: String,
        /// The torrent's name from its metainfo.
        name: String,
        /// The full file list, in scan order with positional indices (the
        /// picker filters it with `torrent::media_files`).
        files: Vec<crate::core::torrent::ScannedFile>,
    },
    /// A torrent scan's live progress (round 18): one event per second
    /// while the scan waits for a magnet's metainfo. The paste popup's
    /// wait window renders the elapsed counter and the DL-speed /
    /// needed-speed check (✓/✗) from it, refreshing with each event.
    TorrentScanProgress {
        /// The item's raw source string — the same key as `TorrentScanned`.
        key: String,
        /// Elapsed seconds since the scan started + the engine's live
        /// download speed (KB/s).
        progress: crate::core::torrent::TorrentScanProgress,
    },
    None,
}

// The instances are short lived events, boxing would most likely only hurt
// here.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub(crate) enum AppEvent {
    UserKeyInput(KeyEvent),
    UserMouseInput(MouseEvent),
    /// A bracketed-paste arrived (middle click, drag&drop, or Ctrl+V). The
    /// UI parses it for audio files/URLs and offers the play/enqueue popup.
    UserPaste(String),
    /// mpv was launched from s2udio; the now-playing UI switches to the
    /// video session.
    MpvSessionStarted {
        url: String,
    },
    /// mpv exited; the video session is over (MPD resumes if it was paused).
    MpvSessionEnded,
    /// Periodic tick while an mpv video plays: read its state from the IPC
    /// socket and refresh the UI.
    MpvPoll,
    /// The paste popup's play action on an already-scanned torrent (round
    /// 17): the engine is running and the file list is known, so playback
    /// starts directly in the event loop. Round 54: the PLAIN-stream path
    /// only (committed "Stream and download" / "Download & Play" go
    /// through the `s2udio dl` daemon).
    TorrentScannedPlay {
        /// The scanned torrent (the engine moves here from the scan map;
        /// `Ctx.torrent_engine` keeps it alive once playing).
        scan: crate::core::torrent::TorrentScan,
        /// The files to play, as indices into `scan.files`, in play order
        /// ("Play (stream)" = the single picked file, "Play all" = every
        /// video, "Select files…" = the user's choice).
        file_indices: Vec<usize>,
    },
    /// Periodic tick while the round-54 downloader daemon has jobs (or
    /// the Downloads modal is open): re-read `downloads.json` into
    /// `Ctx.dl_state` so the modal's progress / the status line stay
    /// fresh.
    DlStatePoll,
    /// Round 56.6 (56.6-3): a yt-dlp queue entry was removed in place
    /// (the Downloads modal's "Remove from list"); refresh the list and
    /// re-render (the same refresh the yt-dlp download-finished path
    /// sends).
    YtDlpDownloadsUpdated,
    /// A round-54 download wait finished: the daemon response (stream
    /// URLs to play through the daemon engine) is ready, an error
    /// occurred, or the wait was cancelled.
    DlWaitReady {
        /// The request id the wait window tracked.
        request_id: String,
        result: Result<crate::core::dlctl::DlJobResponse, String>,
    },
    /// The round-54 wait window's 1 s tick: refresh the "Preparing
    /// downloader…" modal's elapsed counter (like the scan wait window).
    DlWaitProgress {
        /// The request id the wait window tracks.
        request_id: String,
        elapsed_secs: u64,
    },
    /// Round 107: the queue selection settled and nothing is playing — warm
    /// the highlighted row's stream metadata (description/artwork) into the
    /// cache, so selecting a track resolves it without playing it. The queue
    /// pane debounces the request so scrolling does not resolve per row.
    WarmQueueSelection,
    KeyTimeout,
    ActionResolved(ActionEvent),
    InsertModeFlush((Option<ActionEvent>, Vec<Key>)),
    Status(String, Level, Duration),
    InfoModal {
        message: Vec<String>,
        title: Option<String>,
        size: Option<Size>,
        replacement_id: Option<String>,
    },
    Log(Vec<u8>),
    IdleEvent(IdleEvent),
    RequestRender,
    Resized {
        columns: u16,
        rows: u16,
    },
    ResizedDebounced {
        columns: u16,
        rows: u16,
    },
    WorkDone(Result<WorkDone>),
    UiEvent(UiAppEvent),
    /// Fired every second by the accent watcher; starts a background resolve
    /// of the configured accent source (Klass theme mode, matugen or Plasma).
    AccentCheck,
    /// A resolve finished (on its own thread: the KDE source reads D-Bus, so
    /// it must never run on the event loop). `None` = no source has an
    /// accent, which makes the watcher restore the configured theme.
    AccentResolved(Option<crate::config::auto_theme::AppliedAccent>),
    Reconnected,
    LostConnection,
    TmuxHook {
        hook: String,
    },
    ConfigChanged {
        config: Box<Config>,
        keep_old_theme: bool,
    },
    ThemeChanged {
        theme: Box<UiConfig>,
    },
    RemoteSwitchTab {
        tab_name: String,
    },
    RemoteRaise {
        tab: Option<String>,
        stream: IpcStream,
    },
    IpcQuery {
        stream: IpcStream,
        targets: Vec<RemoteCommandQuery>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, Copy, Eq, Hash, PartialEq)]
#[allow(dead_code)]
pub enum Level {
    Trace,
    Debug,
    Warn,
    Error,
    Info,
}
