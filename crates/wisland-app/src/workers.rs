use crate::backdrop;
use crate::config_sync::{
    clear_unread_kind, extract_flash_processes, extract_string_list, extract_toast_apps,
    sync_knowledge_views,
};
use crate::frame_loop::AppState;
use crate::input::page_content_height;
use crate::notifications;
use crate::research;
use crate::translation;
use crate::weather_ui;
use crate::{stock_alerts, stock_watchlist};
use chrono::Local;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, mpsc};
use tracing::warn;
use wisland_core::config::Config;
use wisland_core::state::IslandMode;
use wisland_core::theme::{Glyphs, kind_color, kind_light_color};
use wisland_render::pages::stocks::StockMarket;
use wisland_render::{
    ActivityBanner, ExpandedRenderState, FundWatchView, MessageHistoryRow, PageKey, StockRowView,
    WeatherPageView,
};
use wisland_services::fund_workflows::{PublishedNav, resolve_and_fetch_nav};
use wisland_services::{
    lyrics::{LyricsService, LyricsTrack, TrackKey},
    stocks::StockService,
    translate::{TranslationResult, shared_translate_service},
    updater::{UpdateInfo, UpdateStatus, apply_staged_update, check_release, download_with_source},
};
use wisland_win32::{
    ClashClient, ClashSnapshot, MediaController, NotificationItem, RadioState, WpnDbPoller,
    cursor_in_system_tray, query_brightness, query_radios, scan_notify_popups,
    set_bluetooth_enabled, set_brightness, set_wifi_enabled, write_sysproxy,
};

pub(crate) fn start_research(
    rt: &tokio::runtime::Runtime,
    tx: &mpsc::UnboundedSender<AsyncMsg>,
    config: &Config,
    data: &mut wisland_render::M4PagesData,
    code: String,
) {
    let offset = if code.trim().to_ascii_lowercase().starts_with("us") {
        0
    } else {
        8
    };
    let date = (chrono::Utc::now() + chrono::TimeDelta::hours(offset)).date_naive();
    data.research_running = true;
    data.research_stage = "提交研究任务".into();
    data.research_progress = 0;
    data.research_symbol = code.clone();
    data.research_date = date.to_string();
    data.research_rating.clear();
    data.research_rating_cn.clear();
    data.research_summary.clear();
    data.research_risk.clear();
    data.research_cached = false;
    data.research_error.clear();
    data.research_sections.clear();
    data.research_active_section = 0;
    let tx = tx.clone();
    let settings = config.clone();
    rt.spawn(async move {
        let report = research::run_with_progress(settings, &code, date, |stage, progress| {
            let _ = tx.send(AsyncMsg::ResearchProgress(stage, progress));
        })
        .await;
        let _ = tx.send(AsyncMsg::ResearchDone(report));
    });
}

pub(crate) enum AsyncMsg {
    InvestmentPrice(
        u64,
        String,
        Option<wisland_services::investment_prices::History>,
    ),
    Backdrop(backdrop::Viewport, Option<backdrop::Sample>),
    LauncherIcons(
        u64,
        Vec<((String, String), Option<wisland_render::DecodedIcon>)>,
    ),
    Stocks(
        Vec<StockRowView>,
        Vec<wisland_services::stocks::StockAlert>,
        [String; 3],
    ),
    StockMinute(u64, String, Vec<f32>),
    StockSearchAdded(Result<(String, String, String), String>),
    Weather(u64, usize, Result<WeatherPageView, String>),
    WeatherCityAdded(Result<serde_json::Value, String>),
    WeatherIpCity(serde_json::Value),
    Translated(Result<TranslationResult, String>),
    UpdateChecked((String, String), Result<UpdateStatus, String>),
    UpdateProgress {
        version: String,
        source: &'static str,
        downloaded: u64,
        total: Option<u64>,
    },
    UpdateApplied(Result<String, String>),
    Clash(ClashSnapshot),
    ClashDelay(String, Option<u32>),
    ClashTunFailed(bool),
    Brightness(Option<u32>),
    Radios(RadioState),
    Captured(String, bool),
    KnowledgeChanged,
    KnowledgeReady(u64, Option<Box<wisland_knowledge::KnowledgeStore>>),
    KnowledgeHealth(u64, String),
    Media(Instant, wisland_win32::MediaState),
    PlaybackFailed(Instant),
    BilibiliSubtitles(crate::bilibili_bridge::BilibiliPayload),
    Lyrics(u64, Option<Arc<LyricsTrack>>),
    TrackDetails(u64, wisland_services::lyrics::TrackDetails),
    Notifications(Vec<wisland_win32::NotificationItem>),
    ActivationDone(String, bool),
    FundQuote(u64, Result<PublishedNav, String>),
    FundSimulation(u64, String, Vec<String>),
    ResearchProgress(String, u8),
    ResearchDone(Result<research::ResearchReportView, String>),
}

pub(crate) fn query_fund(
    rt: &tokio::runtime::Runtime,
    request_id: u64,
    query: String,
    tx: &mpsc::UnboundedSender<AsyncMsg>,
) {
    let tx = tx.clone();
    rt.spawn(async move {
        let outcome = resolve_and_fetch_nav(&query).await;
        let _ = tx.send(AsyncMsg::FundQuote(request_id, outcome));
    });
}

pub(crate) enum ControlCommand {
    SetConfigDir(PathBuf),
    Visible(bool),
    SetBrightness(u32),
    SetWifi(bool),
    SetBluetooth(bool),
    SetSysProxy(bool, u16),
    SetMode(&'static str),
    SetTun(bool),
    SelectNode(String, String),
    TestDelay(String),
}

pub(crate) fn short_clash_node(name: &str) -> &str {
    if let Some((_, rest)) = name.split_once('@') {
        rest.char_indices()
            .nth(5)
            .map_or(rest, |(idx, _)| &rest[..idx])
    } else {
        name
    }
}

pub(crate) fn fmt_speed_bps(bps: f64) -> String {
    let mut v = bps.max(0.0);
    for unit in ["B/s", "K/s", "M/s", "G/s"] {
        if v < 1024.0 || unit == "G/s" {
            return if unit == "B/s" || v >= 100.0 {
                format!("{}{unit}", v.round() as u64)
            } else {
                format!("{v:.1}{unit}")
            };
        }
        v /= 1024.0;
    }
    "0B/s".into()
}

pub(crate) fn run_controls_worker(
    mut config_dir: PathBuf,
    commands: std::sync::mpsc::Receiver<ControlCommand>,
    changes: &mpsc::UnboundedSender<AsyncMsg>,
) {
    use std::sync::mpsc::RecvTimeoutError;
    let mut clash = ClashClient::new();
    let mut visible = false;
    let mut last_brightness_query: Option<Instant> = None;
    let mut pending_cmd: Option<ControlCommand> = None;
    loop {
        let event = if let Some(cmd) = pending_cmd.take() {
            Ok(cmd)
        } else if visible {
            commands.recv_timeout(Duration::from_millis(1200))
        } else {
            commands.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        match event {
            Ok(ControlCommand::SetConfigDir(dir)) => {
                config_dir = dir;
                clash = ClashClient::new();
            }
            Ok(ControlCommand::Visible(active)) => {
                visible = active;
                if !visible {
                    continue;
                }
                if last_brightness_query.is_none_or(|t| t.elapsed() >= Duration::from_secs(30)) {
                    last_brightness_query = Some(Instant::now());
                    let _ = changes.send(AsyncMsg::Brightness(query_brightness()));
                }
                let _ = changes.send(AsyncMsg::Radios(query_radios()));
            }
            Ok(ControlCommand::SetBrightness(mut pct)) => {
                // Coalesce burst slider drag updates so only the latest brightness is applied.
                while let Ok(next) = commands.try_recv() {
                    match next {
                        ControlCommand::SetBrightness(newer) => pct = newer,
                        other => {
                            pending_cmd = Some(other);
                            break;
                        }
                    }
                }
                let _ = set_brightness(pct);
                last_brightness_query = Some(Instant::now());
            }
            Ok(ControlCommand::SetWifi(on)) => {
                let _ = set_wifi_enabled(on);
                std::thread::sleep(Duration::from_millis(350));
                let _ = changes.send(AsyncMsg::Radios(query_radios()));
            }
            Ok(ControlCommand::SetBluetooth(on)) => {
                let _ = set_bluetooth_enabled(on);
                std::thread::sleep(Duration::from_millis(350));
                let _ = changes.send(AsyncMsg::Radios(query_radios()));
            }
            Ok(ControlCommand::SetSysProxy(on, port)) => {
                let _ = write_sysproxy(on, port);
            }
            Ok(ControlCommand::SetMode(mode)) => {
                let _ = clash.set_mode(&config_dir, mode);
            }
            Ok(ControlCommand::SetTun(on)) => {
                let req_ok = clash.set_tun(&config_dir, on);
                let snap = clash.poll(&config_dir);
                if !req_ok || snap.tun != on {
                    let _ = changes.send(AsyncMsg::ClashTunFailed(on));
                }
                if visible && changes.send(AsyncMsg::Clash(snap)).is_err() {
                    return;
                }
                continue;
            }
            Ok(ControlCommand::SelectNode(group, node)) => {
                let _ = clash.select_node(&config_dir, &group, &node);
            }
            Ok(ControlCommand::TestDelay(node)) => {
                let delay = clash.test_delay(&config_dir, &node);
                let _ = changes.send(AsyncMsg::ClashDelay(node, delay));
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if visible
            && changes
                .send(AsyncMsg::Clash(clash.poll(&config_dir)))
                .is_err()
        {
            return;
        }
    }
}

pub(crate) enum MediaCommand {
    Background(bool),
    Timeline(bool),
    Priority(Vec<String>),
    Seek {
        app: String,
        title: String,
        ratio: f64,
    },
    Previous {
        app: String,
        title: String,
    },
    PlayPause {
        app: String,
        title: String,
        request: crate::home_state::PlaybackRequest,
    },
    PlaybackChanged,
    Next {
        app: String,
        title: String,
    },
}

fn media_poll_interval(playing: bool, background: bool) -> Duration {
    Duration::from_millis(match (playing, background) {
        (_, true) => 1000,
        (true, false) => 250,
        (false, false) => 650,
    })
}

pub(crate) fn run_media_worker(
    mut priority: Vec<String>,
    commands: std::sync::mpsc::Receiver<MediaCommand>,
    changes: &mpsc::UnboundedSender<AsyncMsg>,
    wake: std::sync::Weak<std::sync::mpsc::Sender<MediaCommand>>,
    hwnd: isize,
) {
    use std::sync::mpsc::RecvTimeoutError;
    let media = MediaController::default();
    let mut next_poll = Instant::now() + Duration::from_millis(180);
    let mut timeline_visible = true;
    let mut playing = false;
    let mut background = false;
    let queued = Arc::new(AtomicBool::new(false));
    loop {
        let mut wait = next_poll.saturating_duration_since(Instant::now());
        if !background && media.monitoring_cloud_music() {
            // Sample the cached per-player meter only. No session enumeration,
            // metadata query, cover decode or redraw on these extra ticks.
            wait = wait.min(Duration::from_millis(90));
        }
        let mut notify_ui = false;
        match commands.recv_timeout(wait) {
            Ok(MediaCommand::Background(hidden)) => {
                background = hidden;
                // Sample immediately on resume, even with a paused track.
                notify_ui = !hidden;
            }
            Ok(MediaCommand::PlaybackChanged) => {
                queued.store(false, Ordering::Release);
                notify_ui = !background;
            }
            Ok(MediaCommand::Timeline(visible)) => timeline_visible = visible,
            Ok(MediaCommand::Priority(next)) => priority = next,
            Ok(MediaCommand::Seek { app, title, ratio }) => {
                let _ = media.seek(&priority, &app, &title, ratio);
            }
            Ok(MediaCommand::Previous { app, title }) => {
                let _ = media.skip_for(&priority, &app, &title, false);
            }
            Ok(MediaCommand::PlayPause {
                app,
                title,
                request,
            }) => {
                if !media.set_playing_for(&app, &title, request.playing) {
                    let _ = changes.send(AsyncMsg::PlaybackFailed(request.at));
                }
            }
            Ok(MediaCommand::Next { app, title }) => {
                let _ = media.skip_for(&priority, &app, &title, true);
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {
                if Instant::now() < next_poll && !media.cloud_music_changed(playing) {
                    continue;
                }
            }
        }
        let sampled = Instant::now();
        let state = media
            .poll_for_display(&priority, timeline_visible)
            .unwrap_or_default();
        let sender = wake.clone();
        let notified = queued.clone();
        media.watch_playback(move || {
            if let Some(tx) = sender.upgrade()
                && !notified.swap(true, Ordering::AcqRel)
            {
                let _ = tx.send(MediaCommand::PlaybackChanged);
            }
        });
        let redraw = playing != state.playing;
        playing = state.playing;
        next_poll = Instant::now() + media_poll_interval(playing, background);
        if changes.send(AsyncMsg::Media(sampled, state)).is_err() {
            return;
        }
        if redraw || notify_ui {
            wisland_win32::IslandWindow::wake_for_redraw(hwnd);
        }
    }
}

fn update_sources(config: &Config) -> (String, String) {
    let read = |key| config.get_str(key).unwrap_or_default().trim().to_owned();
    (read("updates.github_repo"), read("updates.mirror_url"))
}

pub(crate) fn spawn_update_check(
    rt: &tokio::runtime::Runtime,
    config: &Config,
    tx: &mpsc::UnboundedSender<AsyncMsg>,
    hwnd: isize,
) {
    let sources = update_sources(config);
    let tx = tx.clone();
    rt.spawn(async move {
        let res = check_release(&sources.0, &sources.1, env!("CARGO_PKG_VERSION")).await;
        if tx.send(AsyncMsg::UpdateChecked(sources, res)).is_ok() {
            wisland_win32::IslandWindow::wake_for_redraw(hwnd);
        }
    });
}

pub(crate) fn spawn_update_install(
    rt: &tokio::runtime::Runtime,
    info: UpdateInfo,
    tx: &mpsc::UnboundedSender<AsyncMsg>,
    hwnd: isize,
) {
    let tx = tx.clone();
    rt.spawn(async move {
        let version = info.version.clone();
        let tx_prog = tx.clone();
        let ver_prog = version.clone();
        let staged = download_with_source(&info, move |source, downloaded, total| {
            let _ = tx_prog.send(AsyncMsg::UpdateProgress {
                version: ver_prog.clone(),
                source,
                downloaded,
                total,
            });
            wisland_win32::IslandWindow::wake_for_redraw(hwnd);
        })
        .await;
        let res = match staged {
            Ok(path) => apply_staged_update(&path).map(|()| version),
            Err(err) => Err(err),
        };
        let _ = tx.send(AsyncMsg::UpdateApplied(res));
        wisland_win32::IslandWindow::wake_for_redraw(hwnd);
    });
}

pub(crate) fn spawn_translation(
    rt: &tokio::runtime::Runtime,
    config: &Config,
    text: String,
    expanded: &mut ExpandedRenderState,
    tx: &mpsc::UnboundedSender<AsyncMsg>,
) {
    if expanded.translate.busy || text.trim().is_empty() {
        return;
    }
    let req = translation::resolve(config);
    translation::sync_view(config, &mut expanded.translate);
    expanded.translate.source_text = text.clone();
    expanded.translate.detected_lang = None;
    expanded.translate.effective_target = None;
    expanded.translate.engine_used = None;
    expanded.translate.phonetic = None;
    expanded.translate.dict_lines.clear();
    expanded.translate.can_copy = false;
    expanded.translate.copied = false;
    expanded.translate.result_scroll = 0.0;
    expanded.translate.busy = true;
    expanded.translate.result_text = "正在翻译…".into();
    let tx = tx.clone();
    rt.spawn(async move {
        let res = shared_translate_service()
            .translate(&req, &text)
            .await
            .map_err(|e| e.to_string());
        let _ = tx.send(AsyncMsg::Translated(res));
    });
}

pub(crate) fn spawn_notifications(
    rt: &tokio::runtime::Runtime,
    config: &Config,
    tx: &mpsc::UnboundedSender<AsyncMsg>,
) -> tokio::task::JoinHandle<()> {
    let modules = extract_string_list(config, "notify.modules");
    let mut notify_apps = extract_toast_apps(config);
    notify_apps.retain(|_, app| modules.contains(&app.kind));
    let mut flash_apps = extract_flash_processes(config);
    flash_apps.retain(|_, app| modules.contains(&app.kind));
    let flash_apps = Arc::new(flash_apps);
    let dsh = (config.get_bool("dsh.enabled").unwrap_or(true)
        && modules.iter().any(|kind| kind == "dsh"))
    .then(|| {
        let path = notifications::dsh_sessions_dir(config)?;
        let length = config
            .get_u64("dsh.body_chars")
            .unwrap_or(120)
            .clamp(1, 2000);
        Some(wisland_services::dsh::DshWatcher::new(
            path,
            length as usize,
        ))
    })
    .flatten();
    {
        let tx = tx.clone();
        rt.spawn(async move {
            let mut poller = (!notify_apps.is_empty()).then(|| WpnDbPoller::new(notify_apps));
            if poller.is_none() && dsh.is_none() && flash_apps.is_empty() {
                return;
            }
            let mut dsh = dsh;
            let mut first_scan = true;
            let mut visible_popups: std::collections::HashSet<isize> =
                std::collections::HashSet::new();
            let mut popup_last: BTreeMap<String, Instant> = BTreeMap::new();
            loop {
                let flash_map = flash_apps.clone();
                let prev_popups = visible_popups;
                let Ok((returned, watcher, mut notes, cur_popups)) =
                    tokio::task::spawn_blocking(move || {
                        let mut notes = poller.as_mut().map(WpnDbPoller::poll).unwrap_or_default();
                        let cur_list = if flash_map.is_empty() {
                            Vec::new()
                        } else {
                            scan_notify_popups()
                        };
                        let cur_set: std::collections::HashSet<isize> =
                            cur_list.iter().map(|(h, _)| *h).collect();
                        if !first_scan && !cur_list.is_empty() && !cursor_in_system_tray() {
                            let ts = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_secs_f64();
                            for (hwnd, exe) in cur_list {
                                if !prev_popups.contains(&hwnd)
                                    && let Some(app) = flash_map.get(&exe)
                                {
                                    notes.push(NotificationItem {
                                        id: 0,
                                        kind: app.kind.clone(),
                                        name: app.name.clone(),
                                        sender: String::new(),
                                        body: String::new(),
                                        app_id: exe,
                                        timestamp: ts,
                                    });
                                }
                            }
                        }
                        if let Some(watcher) = &mut dsh {
                            if first_scan {
                                let _ = watcher.prime();
                            } else if let Ok(replies) = watcher.scan() {
                                notes.extend(replies.into_iter().map(|reply| NotificationItem {
                                    id: 0,
                                    kind: "dsh".into(),
                                    name: "DeepSeek".into(),
                                    sender: reply.title,
                                    body: reply.body,
                                    app_id: reply.session_id,
                                    timestamp: reply.timestamp,
                                }));
                            }
                        }
                        (poller, dsh, notes, cur_set)
                    })
                    .await
                else {
                    break;
                };
                poller = returned;
                dsh = watcher;
                visible_popups = cur_popups;
                first_scan = false;
                let now_p = Instant::now();
                for n in &notes {
                    if n.id != 0 && n.kind != "dsh" {
                        popup_last.insert(n.kind.clone(), now_p);
                    }
                }
                notes.retain(|n| {
                    if n.id != 0 || n.kind == "dsh" {
                        return true;
                    }
                    let deduped = popup_last.get(&n.kind).is_some_and(|prev| {
                        now_p.duration_since(*prev) < Duration::from_secs(8)
                    });
                    if !deduped {
                        popup_last.insert(n.kind.clone(), now_p);
                    }
                    !deduped
                });
                if !notes.is_empty() && tx.send(AsyncMsg::Notifications(notes)).is_err() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(1500)).await;
            }
        })
    }
}

fn configured_lyrics(config: &Config) -> Arc<LyricsService> {
    Arc::new(LyricsService::configured(
        config
            .get_str("media.lyrics_sources")
            .unwrap_or("kugou,qq,netease,lrclib")
            .split(','),
        config
            .get_str("media.lyrics_custom_url")
            .unwrap_or_default(),
    ))
}

#[derive(Default)]
pub(crate) struct PageWake {
    visible: AtomicBool,
    notify: Notify,
}

impl PageWake {
    pub(crate) fn set_visible(&self, active: bool) {
        // Only the UI thread writes this flag. Avoid an atomic exchange every frame.
        if self.is_visible() != active {
            self.visible.store(active, Ordering::Relaxed);
            if active {
                self.notify.notify_one();
            }
        }
    }

    pub(crate) async fn wait_visible(&self) {
        while !self.is_visible() {
            self.notify.notified().await;
        }
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.visible.load(Ordering::Relaxed)
    }
}

pub(crate) fn spawn_stocks(
    rt: &tokio::runtime::Runtime,
    config: &Config,
    enabled: bool,
    wake: &Arc<PageWake>,
    tx: &mpsc::UnboundedSender<AsyncMsg>,
) -> tokio::task::JoinHandle<()> {
    let watchlist = stock_watchlist::current(config);
    let interval_s = config.get_u64("stocks.interval").unwrap_or(5).max(2);
    let settings = config.clone();
    let wake = Arc::clone(wake);
    let tx = tx.clone();
    rt.spawn(async move {
        if !enabled || watchlist.is_empty() {
            return;
        }
        let alerts_enabled = stock_alerts::enabled(&settings, &watchlist);
        if !alerts_enabled {
            wake.wait_visible().await;
        }
        let alert_path = PathBuf::from("data/stock_alerts.json");
        let mut history = stock_alerts::AlertHistory::read(&alert_path)
            .inspect_err(|error| warn!(%error, "could not read stock alerts"))
            .ok();
        let mut svc: Option<StockService> = None;
        loop {
            let clock = chrono::Utc::now();
            let trading = StockMarket::EXCHANGES
                .into_iter()
                .any(|market| stock_alerts::active_day(market.key(), clock).is_some());
            if !wake.is_visible() {
                if !alerts_enabled {
                    svc = None;
                    wake.wait_visible().await;
                    continue;
                }
                if !trading {
                    svc = None;
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(60)) => {}
                        _ = wake.wait_visible() => {}
                    }
                    continue;
                }
            }
            let client = match svc.as_ref() {
                Some(client) => client,
                None => match StockService::new() {
                    Ok(client) => svc.insert(client),
                    Err(_) => return,
                },
            };
            if let Ok(quotes) = client.fetch_quotes(&watchlist).await {
                let alerts = if let Some(history) = &mut history {
                    let alerts = history.evaluate(&quotes, &settings, clock);
                    if let Err(error) = history.persist(&alert_path) {
                        warn!(%error, "could not save stock alerts");
                    }
                    alerts
                } else {
                    Vec::new()
                };
                let rows = quotes
                    .into_iter()
                    .map(|q| StockRowView {
                        code: q.code,
                        sym: q.sym,
                        name: q.name,
                        market: q.market,
                        price: if q.price < 10.0 {
                            format!("{:.3}", q.price)
                        } else {
                            format!("{:.2}", q.price)
                        },
                        prev_close: q.prev_close as f32,
                        pct_text: format!("{:+.2}%", q.pct),
                        is_up: q.pct >= 0.0,
                    })
                    .collect();
                let statuses = stock_watchlist::statuses(clock);
                let _ = tx.send(AsyncMsg::Stocks(rows, alerts, statuses));
            }
            if !trading || !wake.is_visible() {
                // Release HTTP pools during slow background intervals or off-hours,
                // while keeping connection reuse during active visible polling.
                svc = None;
            }
            let delay = Duration::from_secs(if !trading {
                interval_s.max(60)
            } else if wake.is_visible() {
                interval_s
            } else {
                interval_s.max(30)
            });
            tokio::select! {
                _ = tokio::time::sleep(delay) => {}
                _ = wake.notify.notified() => {}
            }
        }
    })
}

impl AppState<'_> {
    pub(crate) fn request_playback(&mut self, app: String, title: String, now: Instant) {
        let playing = !self.compact.media_playing;
        let request = crate::home_state::PlaybackRequest { at: now, playing };
        if self
            .media_tx
            .send(MediaCommand::PlayPause {
                app,
                title,
                request,
            })
            .is_err()
        {
            return;
        }
        self.playback_request = Some(request);
        self.compact.media_playing = playing;
        self.expanded.home.media_playing = playing;
        self.media_timeline.set_playing(playing, now);
        self.wheel_view = None;
        if playing {
            self.resume_until = None;
        } else {
            self.resume_until = Some(now + Duration::from_secs(6));
        }
        self.dirty = true;
    }

    fn fetch_lyrics(&mut self, key: TrackKey) {
        if let Some(job) = self.lyrics_job.take() {
            job.abort();
        }
        let service = self
            .lyrics_service
            .get_or_insert_with(|| configured_lyrics(&self.config))
            .clone();
        let generation = self.lyric_generation;
        let tx = self.tx.clone();
        self.lyrics_job = Some(self.rt.spawn(async move {
            let track = service.fetch_key(key).await;
            let _ = tx.send(AsyncMsg::Lyrics(generation, track));
        }));
    }

    pub(crate) fn start_pending_update(&mut self, now: Instant) {
        if self.update_installing {
            return;
        }
        let Some(info) = self.pending_update.clone() else {
            return;
        };
        let ver = info.version.clone();
        self.update_installing = true;
        if let Some(settings) = self.settings_panel.as_mut() {
            settings.set_update_label(Some("正在更新…".into()), &self.config);
            settings.status(format!("正在连接并下载 {ver}…"));
        }
        self.compact.activity = Some(ActivityBanner {
            glyph: Glyphs::REFRESH,
            title: format!("正在更新 {ver}"),
            sub: "正在选择下载源…".into(),
            accent: Some(wisland_core::theme::Rgba::rgb(0x38BDF8)),
            progress: Some(0.0),
        });
        self.activity_open_path = None;
        self.activity_until = Some(now + Duration::from_secs(60));
        self.dirty = true;
        spawn_update_install(&self.rt, info, &self.tx, self.window.hwnd());
    }

    pub(crate) fn drain_async_messages(
        &mut self,
        now: Instant,
    ) -> Option<wisland_win32::CapturedBackdrop> {
        let mut fresh_backdrop = None;
        // Drain async background messages (Stocks / Weather / Translate / Clash)
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                AsyncMsg::Backdrop(view, frame) => {
                    self.capturing = false;
                    if let Some(sample) = frame
                        && view.origin == self.window.screen_origin()
                        && view.size == self.window.physical_size()
                        && view.excluded == self.excluded
                        && view.edge == self.geom.edge
                    {
                        // Hysteresis needs repeated samples even when no pixels have changed.
                        if self.geom.mode == IslandMode::Anchored {
                            self.dirty |= self.theme.feed_luminance(
                                sample.luminance,
                                self.t_start.elapsed().as_secs_f64(),
                            );
                        }
                        let Some(bd) = sample.texture else { continue };
                        if bd.signature != self.last_sig || !self.has_initial_backdrop {
                            self.last_background_change = now;
                            self.last_sig = bd.signature;
                            self.renderer.upload_preblurred_backdrop(
                                bd.width,
                                bd.height,
                                &bd.rgba,
                                self.window.dpi_scale(),
                            );
                            self.has_initial_backdrop = true;
                            self.dirty = true;
                        }
                        fresh_backdrop = Some(bd);
                    }
                }
                AsyncMsg::LauncherIcons(generation, decoded) => {
                    if generation != self.resources.launcher_generation
                        || self.launcher_icons_pending
                    {
                        continue;
                    }
                    self.renderer.apply_launcher_icons(decoded);
                    self.dirty |= self.geom.expanded && self.expanded.active_tab == PageKey::Home;
                }
                AsyncMsg::Stocks(rows, alerts, statuses) => {
                    self.expanded.m4.stocks = rows;
                    self.sync_fund_rows();
                    self.expanded.m4.stock_market_status = statuses;
                    if let Some(alert) = alerts.last() {
                        self.compact.activity = Some(ActivityBanner {
                            glyph: Glyphs::STOCK,
                            title: if alert.name.is_empty() {
                                alert.code.clone()
                            } else {
                                alert.name.clone()
                            },
                            sub: alert.text.clone(),
                            accent: Some(if alert.pct >= 0.0 {
                                self.theme.palette().up
                            } else {
                                self.theme.palette().down
                            }),
                            progress: None,
                        });
                        self.activity_until = Some(now + Duration::from_secs(5));
                    }
                    self.dirty = true;
                }
                AsyncMsg::InvestmentPrice(id, code, result) => {
                    self.receive_investment_price(id, code, result);
                }
                AsyncMsg::StockMinute(req_id, code, points) if req_id == self.minute_request_id => {
                    if self
                        .expanded
                        .m4
                        .stock_selected
                        .as_deref()
                        .is_some_and(|sel| sel.eq_ignore_ascii_case(&code))
                    {
                        self.expanded.m4.stock_minute_points = points;
                        self.expanded.m4.stock_minute_loading = false;
                        self.dirty = true;
                    }
                }
                AsyncMsg::StockMinute(..) => {}
                AsyncMsg::StockSearchAdded(outcome) => {
                    match outcome {
                        Ok((code, name, market)) => {
                            let mut list = stock_watchlist::current(&self.config);
                            if stock_watchlist::extend(&mut list, [code.as_str()]) {
                                self.save_stock_watchlist(list);
                            }
                            let index = StockMarket::from_key(&market) as usize;
                            if self.expanded.m4.stock_market != index {
                                self.expanded.m4.select_market(index);
                            }
                            self.expanded.m4.stock_status = if name.is_empty() {
                                format!("已添加 {code}")
                            } else {
                                format!("已添加 {name} ({code})")
                            };
                        }
                        Err(msg) => {
                            self.expanded.m4.stock_status = msg;
                        }
                    }
                    self.dirty = true;
                }
                AsyncMsg::FundQuote(req_id, result) if req_id == self.fund_request_id => {
                    match result {
                        Ok(quote) => {
                            self.expanded.m4.fund_watch = FundWatchView {
                                code: quote.code.clone(),
                                name: quote.name.clone(),
                                date: quote.date.to_string(),
                                nav_text: format!("{:.4}", quote.nav),
                                change_text: quote
                                    .change
                                    .map(|pct| format!("{pct:+.2}%"))
                                    .unwrap_or_else(|| "--".into()),
                                is_up: quote.change.map(|pct| pct >= 0.0),
                                recent_navs: quote.recent_navs.clone(),
                                status: String::new(),
                            };
                            if req_id != 0 {
                                self.select_fund(&quote.code);
                                self.minute_request_id += 1;
                                let m = &mut self.expanded.m4;
                                m.select_market(StockMarket::Fund as usize);
                                m.stock_selected = Some(quote.code.clone());
                                m.stock_minute_points.clone_from(&quote.recent_navs);
                                m.stock_minute_loading = false;
                                if !self.portfolio.watched_funds.contains(&quote.code) {
                                    self.portfolio.watched_funds.push(quote.code.clone());
                                }
                                self.save_fund_watchlist();
                            }
                            self.fund_quote = Some(quote);
                            self.sync_fund_rows();
                        }
                        Err(error) => {
                            self.expanded.m4.fund_watch.status = error.clone();
                            if req_id != 0 {
                                self.expanded.m4.stock_status = error.clone();
                            }
                        }
                    }
                    self.dirty = true;
                }
                AsyncMsg::FundSimulation(request_id, code, lines)
                    if code == self.fund_code && request_id == self.simulation_request_id =>
                {
                    self.expanded.m4.simulation_lines = lines;
                    self.dirty = true;
                }
                AsyncMsg::FundQuote(..) | AsyncMsg::FundSimulation(..) => {}
                AsyncMsg::ResearchProgress(stage, progress) => {
                    let data = &mut self.expanded.m4;
                    data.research_stage = stage;
                    data.research_progress = progress;
                    self.dirty = true;
                }
                AsyncMsg::ResearchDone(result) => {
                    let data = &mut self.expanded.m4;
                    data.research_running = false;
                    match result {
                        Ok(report) => {
                            self.compact.activity = Some(ActivityBanner {
                                glyph: Glyphs::CHECK,
                                title: format!("{} 研报完成 · {}", report.symbol, report.rating_cn),
                                sub: String::new(),
                                accent: Some(self.theme.palette().on),
                                progress: None,
                            });
                            self.activity_until = Some(now + Duration::from_secs(6));
                            data.research_stage = if report.cached {
                                "已完成（缓存）"
                            } else {
                                "已完成"
                            }
                            .into();
                            data.research_progress = 100;
                            data.research_symbol = report.symbol;
                            data.research_date = report.date;
                            data.research_rating = report.rating;
                            data.research_rating_cn = report.rating_cn;
                            data.research_summary = report.summary_points;
                            data.research_risk = report.risk_note;
                            data.research_cached = report.cached;
                            data.research_sections = report.sections;
                            self.research_report = Some(report.full_text);
                        }
                        Err(error) => {
                            data.research_stage = "研究失败".into();
                            data.research_error = error;
                        }
                    }
                    self.dirty = true;
                }
                AsyncMsg::Weather(generation, index, report)
                    if generation == self.weather_generation =>
                {
                    if let Some(slot) = self.weather_data.get_mut(index) {
                        match report {
                            Ok(report) => *slot = Some(report),
                            Err(error) => {
                                if let Some(view) = slot {
                                    view.error = error;
                                } else {
                                    *slot = Some(WeatherPageView {
                                        error,
                                        ..Default::default()
                                    });
                                }
                            }
                        }
                    }
                    weather_ui::sync_views(
                        &self.weather_cities,
                        &self.weather_data,
                        self.weather_selected,
                        &mut self.expanded,
                        &mut self.compact,
                    );
                    if !self.weather_add_busy && self.weather_status_until.is_none() {
                        self.expanded.m4.weather_status =
                            if self.expanded.m4.weather.temp_text.is_empty() {
                                String::new()
                            } else {
                                self.expanded.m4.weather.error.clone()
                            };
                    }
                    self.dirty = true;
                }
                AsyncMsg::Weather(..) => {}
                AsyncMsg::WeatherCityAdded(result) => {
                    self.weather_add_busy = false;
                    let selected = result.and_then(|city| {
                        let mut candidate = self.config.clone();
                        weather_ui::add_city(&mut candidate, city.clone())?;
                        candidate
                            .save(&self.config_path)
                            .map_err(|error| error.to_string())?;
                        self.apply_previous = Some(std::mem::replace(&mut self.config, candidate));
                        Ok(city)
                    });
                    self.expanded.m4.weather_status = match selected {
                        Ok(city) => {
                            let label = format!(
                                "已添加{}",
                                weather_ui::city_name(&city).unwrap_or_default()
                            );
                            self.weather_pending_selection = Some(city);
                            label
                        }
                        Err(error) => error,
                    };
                    self.weather_status_until = Some(now + Duration::from_secs(4));
                    self.dirty = true;
                }
                AsyncMsg::WeatherIpCity(city) => {
                    let unchanged = self
                        .config
                        .get("weather.ip_city")
                        .is_some_and(|prev| weather_ui::same_city(prev, &city));
                    if !unchanged {
                        let follow_primary = self.weather_selected == 0
                            && self
                                .config
                                .get("weather.pinned_city")
                                .and_then(weather_ui::city_name)
                                .is_none();
                        self.config.set("weather.ip_city", city);
                        let _ = self.config.save(&self.config_path);
                        if follow_primary {
                            self.weather_pending_selection =
                                Some(weather_ui::primary(&self.config));
                        }
                        self.weather_refresh = true;
                        self.dirty = true;
                    }
                }
                AsyncMsg::UpdateChecked(sources, res) => {
                    if self.update_installing || sources != update_sources(&self.config) {
                        continue;
                    }
                    match res {
                        Ok(UpdateStatus::Available(info)) => {
                            let ver = info.version.clone();
                            self.pending_update = Some(info);
                            if let Some(settings) = self.settings_panel.as_mut() {
                                settings.set_update_label(
                                    Some(format!("立即更新到 {ver}")),
                                    &self.config,
                                );
                                settings
                                    .status(format!("发现新版本 {ver}，点击按钮或灵动岛直接更新"));
                            }
                            self.compact.activity = Some(ActivityBanner {
                                glyph: Glyphs::BOLT,
                                title: format!("发现新版本 {ver}"),
                                sub: "点击立即更新并重启".into(),
                                accent: Some(wisland_core::theme::Rgba::rgb(0x38BDF8)),
                                progress: None,
                            });
                            self.activity_open_path = None;
                            self.activity_until = Some(now + Duration::from_secs(15));
                        }
                        Ok(UpdateStatus::UpToDate(ver)) => {
                            self.pending_update = None;
                            if let Some(settings) = self.settings_panel.as_mut() {
                                settings.set_update_label(None, &self.config);
                                settings.status(format!("已是最新版本 v{ver}"));
                            }
                            self.compact.activity = Some(ActivityBanner {
                                glyph: Glyphs::CHECK,
                                title: format!("已是最新版本 v{ver}"),
                                sub: String::new(),
                                accent: Some(wisland_core::theme::Rgba::rgb(0x34D399)),
                                progress: None,
                            });
                            self.activity_open_path = None;
                            self.activity_until = Some(now + Duration::from_secs(3));
                        }
                        Err(err) => {
                            if let Some(settings) = self.settings_panel.as_mut() {
                                settings.status(err.clone());
                            }
                            self.compact.activity = Some(ActivityBanner {
                                glyph: Glyphs::INFO,
                                title: "检查更新".into(),
                                sub: err,
                                accent: Some(wisland_core::theme::Rgba::rgb(0xF59E0B)),
                                progress: None,
                            });
                            self.activity_open_path = None;
                            self.activity_until = Some(now + Duration::from_secs(4));
                        }
                    }
                    self.dirty = true;
                }
                AsyncMsg::UpdateProgress {
                    version,
                    source,
                    downloaded,
                    total,
                } => {
                    let pct = total
                        .filter(|&t| t > 0)
                        .map(|t| (downloaded as f32 / t as f32).clamp(0.0, 1.0));
                    let mb_done = downloaded as f64 / (1024.0 * 1024.0);
                    let sub = match (pct, total) {
                        (Some(p), Some(t)) => {
                            let mb_tot = t as f64 / (1024.0 * 1024.0);
                            format!("{source} {:.0}% · {mb_done:.1}/{mb_tot:.1} MB", p * 100.0)
                        }
                        _ => format!("{source} {mb_done:.1} MB…"),
                    };
                    if let Some(settings) = self.settings_panel.as_mut() {
                        settings.status(format!("正在更新 {version} · {sub}"));
                    }
                    self.compact.activity = Some(ActivityBanner {
                        glyph: Glyphs::REFRESH,
                        title: format!("正在更新 {version}"),
                        sub,
                        accent: Some(wisland_core::theme::Rgba::rgb(0x38BDF8)),
                        progress: pct,
                    });
                    self.activity_open_path = None;
                    self.activity_until = Some(now + Duration::from_secs(30));
                    self.dirty = true;
                }
                AsyncMsg::UpdateApplied(res) => {
                    match res {
                        Ok(version) => {
                            if let Some(settings) = self.settings_panel.as_mut() {
                                settings.status(format!("{version} 已就绪，正在重启…"));
                            }
                            self.compact.activity = Some(ActivityBanner {
                                glyph: Glyphs::CHECK,
                                title: format!("已更新到 {version}"),
                                sub: "正在重启 Wisland…".into(),
                                accent: Some(wisland_core::theme::Rgba::rgb(0x34D399)),
                                progress: Some(1.0),
                            });
                            self.running = false;
                        }
                        Err(err) => {
                            self.update_installing = false;
                            if let Some(settings) = self.settings_panel.as_mut() {
                                let label = self
                                    .pending_update
                                    .as_ref()
                                    .map(|u| format!("重试更新到 {}", u.version));
                                settings.set_update_label(label, &self.config);
                                settings.status(err.clone());
                            }
                            self.compact.activity = Some(ActivityBanner {
                                glyph: Glyphs::INFO,
                                title: "更新失败".into(),
                                sub: err,
                                accent: Some(wisland_core::theme::Rgba::rgb(0xF59E0B)),
                                progress: None,
                            });
                            self.activity_open_path = None;
                            self.activity_until = Some(now + Duration::from_secs(6));
                        }
                    }
                    self.dirty = true;
                }
                AsyncMsg::Translated(res) => {
                    self.expanded.translate.busy = false;
                    self.expanded.translate.copied = false;
                    self.expanded.translate.result_scroll = 0.0;
                    match res {
                        Ok(out) => {
                            self.expanded.translate.can_copy = true;
                            self.expanded.translate.result_text = out.translated_text;
                            self.expanded.translate.detected_lang = out.detected_lang;
                            self.expanded.translate.effective_target = Some(out.effective_target);
                            self.expanded.translate.engine_used =
                                Some(out.engine_used.label().to_owned());
                            self.expanded.translate.phonetic = out.phonetic;
                            self.expanded.translate.dict_lines = out
                                .dict
                                .into_iter()
                                .map(|entry| {
                                    if entry.pos.is_empty() {
                                        entry.terms.join("；")
                                    } else {
                                        format!("{} {}", entry.pos, entry.terms.join("；"))
                                    }
                                })
                                .collect();
                        }
                        Err(e) => {
                            self.expanded.translate.can_copy = false;
                            self.expanded.translate.result_text = format!("翻译失败：{e}");
                            self.expanded.translate.phonetic = None;
                            self.expanded.translate.dict_lines.clear();
                        }
                    }
                    self.dirty = true;
                }
                AsyncMsg::Captured(summary, saved) => {
                    if saved && let Some(store) = &self.knowledge_store {
                        sync_knowledge_views(store, &mut self.expanded);
                    }
                    self.compact.activity = Some(ActivityBanner {
                        glyph: if saved { Glyphs::CHECK } else { Glyphs::BOLT },
                        title: summary,
                        sub: String::new(),
                        accent: Some(self.theme.palette().on),
                        progress: None,
                    });
                    self.activity_until = Some(now + Duration::from_secs(4));
                    self.dirty = true;
                }
                AsyncMsg::KnowledgeHealth(generation, status) => {
                    if generation == self.health_generation
                        && let Some(settings) = self.settings_panel.as_mut()
                    {
                        settings.status(status);
                    }
                }
                AsyncMsg::KnowledgeReady(generation, store) => {
                    if generation == self.resources.knowledge_generation {
                        if let Some(store) = store {
                            sync_knowledge_views(&store, &mut self.expanded);
                            self.knowledge_store = Some(*store);
                            self.resources.knowledge_retry_at = None;
                            self.dirty |= self.geom.expanded
                                && self.expanded.active_tab == PageKey::Knowledge;
                            tracing::debug!("loaded knowledge cards");
                        } else {
                            self.resources.knowledge_retry_at = Some(now + Duration::from_secs(2));
                        }
                    }
                }
                AsyncMsg::KnowledgeChanged => {
                    if let Some(store) = &self.knowledge_store {
                        sync_knowledge_views(store, &mut self.expanded);
                        self.dirty |=
                            self.geom.expanded && self.expanded.active_tab == PageKey::Knowledge;
                    }
                }
                AsyncMsg::BilibiliSubtitles(payload) => {
                    let matches_current = crate::bilibili_bridge::is_bilibili_session(
                        &self.media_app_id,
                        &self.compact.media_title,
                    ) || crate::bilibili_bridge::titles_match(
                        &self.compact.media_title,
                        &payload.title,
                    );
                    if matches_current
                        && self
                            .config
                            .get_bool("media.bilibili_bridge")
                            .unwrap_or(true)
                    {
                        let mode = crate::bilibili_bridge::SubtitleMode::parse(
                            self.config.get_str("media.bilibili_subtitle_mode"),
                        );
                        if let Some(track) = payload.build_track(mode) {
                            if let Some(job) = self.lyrics_job.take() {
                                job.abort();
                            }
                            self.lyrics_track = Some(Arc::new(track));
                            self.line_index = None;
                            self.dirty = true;
                        } else if self.lyrics_track.is_none()
                            && self.lyrics_job.is_none()
                            && self.config.get_bool("media.lyrics").unwrap_or(true)
                        {
                            let (song, artist) = crate::bilibili_bridge::clean_bilibili_title(
                                &payload.title,
                                &payload.artist,
                            );
                            if !song.is_empty() {
                                let clean_key = TrackKey::new(
                                    &self.media_app_id,
                                    &song,
                                    &artist,
                                    "",
                                    payload.duration_s,
                                );
                                self.fetch_lyrics(clean_key);
                            }
                        }
                    }
                    self.bilibili_cache = Some(payload);
                }
                AsyncMsg::TrackDetails(generation, details) => {
                    if generation == self.lyric_generation {
                        if details.cover.is_some() && !self.renderer.has_media_cover() {
                            self.renderer.set_media_cover(details.cover.clone());
                            self.compact.accent = self.renderer.media_accent();
                        }
                        self.media_timeline.supplement_duration(details.duration_s);
                        self.expanded.home.duration = self.media_timeline.duration();
                        tracing::info!(
                            dur_s = format_args!("{:.1}", details.duration_s),
                            has_cover = details.cover.is_some(),
                            "media.details supplemented"
                        );
                        self.track_details = details;
                        self.details_job = None;
                        self.dirty = true;
                    }
                }
                AsyncMsg::Lyrics(generation, track) => {
                    if generation == self.lyric_generation {
                        self.lyrics_job = None;
                        self.retry_lyrics = now + Duration::from_secs(30);
                        if let Some(ref t) = track
                            && t.duration_s > 0.0
                        {
                            self.media_timeline.supplement_duration(t.duration_s);
                            self.expanded.home.duration = self.media_timeline.duration();
                            if self.track_details.duration_s <= 0.0 {
                                self.track_details.duration_s = t.duration_s;
                            }
                        }
                        self.lyrics_track = track;
                        self.dirty = true;
                    }
                }
                AsyncMsg::PlaybackFailed(at) => {
                    if self
                        .playback_request
                        .is_some_and(|pending| pending.at == at)
                    {
                        self.playback_request = None;
                    }
                }
                AsyncMsg::Media(sampled, mut m) => {
                    m.playing = crate::home_state::PlaybackRequest::reconcile(
                        &mut self.playback_request,
                        self.media_app_id == m.app_id && self.compact.media_title == m.title,
                        sampled,
                        m.playing,
                        m.app_id.eq_ignore_ascii_case("cloudmusic.exe"),
                    );
                    let was_playing = self.compact.media_playing;
                    if was_playing != m.playing
                        || (m.playing
                            && (self.compact.media_title != m.title
                                || self.media_app_id != m.app_id))
                    {
                        self.wheel_view = None;
                    }
                    if self.media_app_id != m.app_id || self.compact.media_title != m.title {
                        self.resume_until = None;
                    } else if was_playing && !m.playing && !m.title.is_empty() {
                        self.resume_until = Some(now + Duration::from_secs(6));
                    }
                    self.media_app_id.clone_from(&m.app_id);
                    if self.compact.can_play_pause != m.can_play_pause
                        || self.expanded.home.can_next != m.can_next
                        || self.expanded.home.can_prev != m.can_prev
                    {
                        self.compact.can_play_pause = m.can_play_pause;
                        self.expanded.home.can_play_pause = m.can_play_pause;
                        self.expanded.home.can_next = m.can_next;
                        self.expanded.home.can_prev = m.can_prev;
                        self.dirty = true;
                    }
                    let key = TrackKey::new(&m.app_id, &m.title, &m.artist, &m.album, m.duration_s);
                    let changed = self.lyric_key.as_ref() != Some(&key);
                    if changed {
                        self.lyric_generation += 1;
                        self.lyric_key = Some(key.clone());
                        self.track_details = Default::default();
                        if let Some(job) = self.details_job.take() {
                            job.abort();
                        }
                        if m.is_music_player()
                            && m.supports_lyrics()
                            && (m.cover.is_none() || m.duration_s <= 0.)
                            && self.config.get_bool("media.online_details").unwrap_or(true)
                        {
                            let service = self
                                .lyrics_service
                                .get_or_insert_with(|| configured_lyrics(&self.config))
                                .clone();
                            let tx = self.tx.clone();
                            let generation = self.lyric_generation;
                            let lookup = key.clone();
                            let need_cover = m.cover.is_none();
                            let hwnd = self.window.hwnd();
                            self.details_job = Some(self.rt.spawn(async move {
                                if let Some(details) =
                                    service.player_details(&lookup, need_cover).await
                                    && tx.send(AsyncMsg::TrackDetails(generation, details)).is_ok()
                                {
                                    wisland_win32::IslandWindow::wake_for_redraw(hwnd);
                                }
                            }));
                        }
                        self.retry_lyrics = now;
                        if let Some(job) = self.lyrics_job.take() {
                            job.abort();
                        }
                        self.lyrics_track = None;
                        self.compact.lyric_line = None;
                        self.line_index = None;
                        self.compact.previous_label.clear();
                        self.compact.media_label.clear();
                        self.dirty = true;
                    }
                    // Keep the original key stable. A catalog duration must never
                    // trigger a new lookup, replace native data or enable seeking.
                    if m.duration_s <= 0. {
                        m.duration_s = self.track_details.duration_s;
                    }
                    self.media_timeline.update(&m, now, changed);
                    if changed && (!m.app_id.is_empty() || !m.title.is_empty()) {
                        let source_kind = if m.app_id.starts_with("audio:") {
                            "audio"
                        } else if m.app_id.is_empty() {
                            "none"
                        } else {
                            "smtc"
                        };
                        tracing::info!(
                            source = source_kind,
                            app_id = %m.app_id,
                            title = %m.title,
                            artist = %m.artist,
                            playing = m.playing,
                            video = m.video,
                            music_player = m.is_music_player(),
                            supports_lyrics = m.supports_lyrics(),
                            pos_known = m.position_known,
                            pos_s = format_args!("{:.1}", m.position_s),
                            dur_s = format_args!("{:.1}", m.duration_s),
                            estimated = self.media_timeline.estimated(),
                            can_seek = self.media_timeline.can_seek(),
                            has_cover = m.cover.is_some(),
                            lyrics_cfg = self.config.get_bool("media.lyrics").unwrap_or(true),
                            details_cfg = self.config.get_bool("media.online_details").unwrap_or(true),
                            "media.track changed"
                        );
                    }
                    let cover = m.cover.clone().or_else(|| self.track_details.cover.clone());
                    self.dirty |= self.renderer.set_media_cover(cover);
                    self.compact.accent = self.renderer.media_accent();
                    let bili_enabled = self
                        .config
                        .get_bool("media.bilibili_bridge")
                        .unwrap_or(true);
                    let cache_matches = bili_enabled
                        && self.bilibili_cache.as_ref().is_some_and(|c| {
                            crate::bilibili_bridge::titles_match(&m.title, &c.title)
                        });
                    let is_bili = bili_enabled
                        && (cache_matches
                            || crate::bilibili_bridge::is_bilibili_session(&m.app_id, &m.title));
                    if self.lyrics_track.is_none()
                        && cache_matches
                        && let Some(cached) = &self.bilibili_cache
                        && let Some(track) =
                            cached.build_track(crate::bilibili_bridge::SubtitleMode::parse(
                                self.config.get_str("media.bilibili_subtitle_mode"),
                            ))
                    {
                        self.lyrics_track = Some(Arc::new(track));
                        self.line_index = None;
                        self.dirty = true;
                    }
                    if self.lyrics_track.is_none()
                        && self.lyrics_job.is_none()
                        && now >= self.retry_lyrics
                        && self.config.get_bool("media.lyrics").unwrap_or(true)
                    {
                        let fetch_key = if m.supports_lyrics() {
                            Some(key)
                        } else if is_bili {
                            let confirmed_no_sub = self.bilibili_cache.as_ref().is_some_and(|c| {
                                !c.has_any_subtitles()
                                    && crate::bilibili_bridge::titles_match(&m.title, &c.title)
                            });
                            let looks_like_song = m.title.contains('《') || m.title.contains(" - ");
                            if confirmed_no_sub || looks_like_song {
                                let (song, artist) = crate::bilibili_bridge::clean_bilibili_title(
                                    &m.title, &m.artist,
                                );
                                (!song.is_empty()).then(|| {
                                    TrackKey::new(&m.app_id, &song, &artist, &m.album, m.duration_s)
                                })
                            } else {
                                None
                            }
                        } else {
                            None
                        };
                        if let Some(fetch_key) = fetch_key {
                            self.fetch_lyrics(fetch_key);
                        }
                    }
                    let new_pos = self.media_timeline.current_position(now);
                    if self.expanded.home.duration != self.media_timeline.duration()
                        || self.expanded.home.position_estimated != self.media_timeline.estimated()
                        || self.expanded.home.can_seek != self.media_timeline.can_seek()
                        || self.expanded.home.position != new_pos
                    {
                        self.expanded.home.duration = self.media_timeline.duration();
                        self.expanded.home.position_estimated = self.media_timeline.estimated();
                        self.expanded.home.can_seek = self.media_timeline.can_seek();
                        self.expanded.home.position = new_pos;
                        self.dirty |=
                            self.geom.expanded && self.expanded.active_tab == PageKey::Home;
                    }
                    if m.title != self.compact.media_title
                        || m.artist != self.compact.media_artist
                        || m.playing != self.compact.media_playing
                    {
                        self.expanded.media_summary = if m.title.is_empty() {
                            "暂无正在播放的媒体".into()
                        } else if m.artist.is_empty() {
                            m.title.clone()
                        } else {
                            format!("{} · {}", m.title, m.artist)
                        };
                        self.expanded.home.media_title.clone_from(&m.title);
                        self.expanded.home.media_artist.clone_from(&m.artist);
                        self.expanded.home.media_playing = m.playing;
                        self.compact.media_title = m.title;
                        self.compact.media_artist = m.artist;
                        self.compact.media_playing = m.playing;
                        self.dirty = true;
                    }
                }
                AsyncMsg::ActivationDone(kind, opened) => {
                    let from_page = self.activations.finish(&kind, now);
                    if opened {
                        self.dirty |=
                            clear_unread_kind(&mut self.expanded, &mut self.compact, &kind);
                        if from_page
                            && self.geom.expanded
                            && !self.expanded.home.pinned
                            && self.expanded.active_tab == PageKey::Messages
                        {
                            self.geom.set_expanded(
                                false,
                                page_content_height(&self.expanded) * self.scale,
                            );
                            self.dirty = true;
                        }
                    } else {
                        warn!(%kind, "could not confirm notification app activation");
                    }
                }
                AsyncMsg::Notifications(notes) => {
                    let mut any_shown = false;
                    for mut note in notes {
                        if !self.message_kinds.contains(&note.kind) {
                            continue;
                        }
                        let is_fallback = note.id == 0 && note.kind != "dsh";
                        if !self.body_preview.contains(&note.kind) && note.kind != "dsh" {
                            note.body.clear();
                        }
                        let title = if !note.body.is_empty() && !note.sender.is_empty() {
                            note.sender
                        } else {
                            note.name
                        };
                        if note.body.is_empty() {
                            note.body = if note.kind == "mail" {
                                "新邮件"
                            } else {
                                "新消息"
                            }
                            .into();
                        }
                        let action = self.notify_deduper.classify(
                            &note.kind,
                            is_fallback,
                            &title,
                            &note.body,
                            now,
                        );
                        if action == crate::notifications::NotificationAction::Skip {
                            continue;
                        }
                        any_shown = true;
                        let upgraded =
                            action == crate::notifications::NotificationAction::UpgradeFallback;
                        if !upgraded
                            && let Some((_, _, count)) = self
                                .expanded
                                .m4
                                .msg_counts
                                .iter_mut()
                                .find(|(kind, _, _)| kind == &note.kind)
                        {
                            *count = count.saturating_add(1);
                        }
                        self.compact.activity = Some(ActivityBanner {
                            glyph: if note.kind == "mail" {
                                Glyphs::MAIL
                            } else {
                                Glyphs::MESSAGE
                            },
                            title: title.clone(),
                            sub: note.body.clone(),
                            accent: Some(kind_color(&note.kind)),
                            progress: None,
                        });
                        if let Some(popups) = &mut self.desktop_popups {
                            let updated = upgraded
                                && popups.upgrade_latest(
                                    &note.kind,
                                    title.clone(),
                                    note.body.clone(),
                                    now,
                                );
                            if !updated {
                                popups.show(
                                    &self.renderer,
                                    wisland_render::PopupItem::new(
                                        note.kind.clone(),
                                        title.clone(),
                                        note.body.clone(),
                                    ),
                                    now,
                                );
                            }
                        }
                        if upgraded
                            && let Some(row) = self
                                .expanded
                                .m4
                                .msg_history
                                .iter_mut()
                                .find(|row| row.kind == note.kind)
                        {
                            row.title = title;
                            row.body = note.body;
                            row.time_label = Local::now().format("%H:%M").to_string();
                        } else {
                            self.expanded.m4.msg_history.insert(
                                0,
                                MessageHistoryRow {
                                    kind: note.kind.clone(),
                                    title,
                                    body: note.body,
                                    time_label: Local::now().format("%H:%M").to_string(),
                                },
                            );
                            self.expanded.m4.msg_history.truncate(20);
                        }
                        if !self.compact.badges.contains(&note.kind) {
                            self.compact.badges.push(note.kind.clone());
                        }
                        self.expanded.msg_badge_count = self
                            .expanded
                            .m4
                            .msg_counts
                            .iter()
                            .map(|(_, _, count)| count)
                            .sum();
                        self.last_flash_by_kind.insert(note.kind.clone(), now);
                        self.trigger_breath(
                            kind_light_color(&note.kind),
                            Duration::from_millis(3600),
                            now,
                        );
                        self.activity_until = Some(now + Duration::from_secs(4));
                        self.dirty = true;
                    }
                    if any_shown {
                        self.pet.surprise(now);
                    }
                }
                AsyncMsg::Clash(snap) => {
                    let speed = if snap.ok {
                        format!(
                            "↑ {}   ↓ {}",
                            fmt_speed_bps(snap.up_bps),
                            fmt_speed_bps(snap.down_bps)
                        )
                    } else {
                        String::new()
                    };
                    let node_label = if snap.ok && !snap.node.is_empty() {
                        let short = short_clash_node(&snap.node);
                        match snap.delay_ms {
                            Some(ms) => format!("{short}  {ms}ms"),
                            None => short.to_owned(),
                        }
                    } else {
                        String::new()
                    };
                    let changed = self.expanded.m4.clash_ok != snap.ok
                        || self.expanded.m4.clash_mode != snap.mode
                        || self.expanded.m4.clash_tun != snap.tun
                        || self.expanded.m4.clash_sysproxy != snap.sysproxy
                        || self.expanded.m4.clash_speed != speed
                        || self.expanded.m4.clash_node != node_label
                        || self.expanded.m4.clash_sub_used != snap.sub_used
                        || self.expanded.m4.clash_sub_total != snap.sub_total;
                    self.expanded.m4.clash_ok = snap.ok;
                    self.expanded.m4.clash_mode.clone_from(&snap.mode);
                    self.expanded.m4.clash_tun = snap.tun;
                    self.expanded.m4.clash_sysproxy = snap.sysproxy;
                    self.expanded.m4.clash_speed = speed;
                    self.expanded.m4.clash_node = node_label;
                    self.expanded.m4.clash_sub_used = snap.sub_used;
                    self.expanded.m4.clash_sub_total = snap.sub_total;
                    self.clash_snapshot = snap;
                    if changed
                        && self.geom.expanded
                        && self.expanded.active_tab == PageKey::Controls
                    {
                        self.dirty = true;
                    }
                }
                AsyncMsg::ClashDelay(node, delay) => {
                    if node == self.clash_snapshot.node {
                        self.clash_snapshot.delay_ms = delay;
                        let short = short_clash_node(&node);
                        self.expanded.m4.clash_node = match delay {
                            Some(ms) => format!("{short}  {ms}ms"),
                            None => format!("{short}  超时"),
                        };
                        self.dirty |=
                            self.geom.expanded && self.expanded.active_tab == PageKey::Controls;
                    }
                }
                AsyncMsg::ClashTunFailed(desired) => {
                    let action = if desired { "开启" } else { "关闭" };
                    let title = format!("TUN 模式{action}失败");
                    let sub = "请在 Clash Verge 开启服务模式或以管理员权限运行".to_owned();
                    self.compact.activity = Some(ActivityBanner {
                        glyph: Glyphs::BOLT,
                        title: title.clone(),
                        sub: sub.clone(),
                        accent: Some(wisland_core::theme::Rgba::new(245, 158, 11, 255)),
                        progress: None,
                    });
                    if let Some(popups) = &mut self.desktop_popups {
                        popups.show(
                            &self.renderer,
                            wisland_render::PopupItem::new("clash".into(), title, sub),
                            now,
                        );
                    }
                    self.activity_until = Some(now + Duration::from_secs(4));
                    self.dirty = true;
                }
                AsyncMsg::Brightness(val) => {
                    let dragging_bri = matches!(
                        self.active_slider,
                        Some(crate::frame_loop::ActiveSlider::Brightness(_))
                    );
                    let recently_edited = self
                        .last_brightness_edit
                        .is_some_and(|t| now.duration_since(t) < Duration::from_millis(1500));
                    if !dragging_bri && !recently_edited && self.expanded.m4.brightness_pct != val {
                        self.expanded.m4.brightness_pct = val;
                        self.dirty |=
                            self.geom.expanded && self.expanded.active_tab == PageKey::Controls;
                    }
                }
                AsyncMsg::Radios(radios) => {
                    let wifi_avail = radios.wifi.is_some();
                    let bt_avail = radios.bluetooth.is_some();
                    let wifi_on = radios.wifi.unwrap_or(false);
                    let bt_on = radios.bluetooth.unwrap_or(false);
                    if self.expanded.m4.wifi_on != wifi_on
                        || self.expanded.m4.bt_on != bt_on
                        || self.expanded.m4.wifi_available != wifi_avail
                        || self.expanded.m4.bt_available != bt_avail
                    {
                        self.expanded.m4.wifi_on = wifi_on;
                        self.expanded.m4.bt_on = bt_on;
                        self.expanded.m4.wifi_available = wifi_avail;
                        self.expanded.m4.bt_available = bt_avail;
                        self.dirty |=
                            self.geom.expanded && self.expanded.active_tab == PageKey::Controls;
                    }
                }
            }
        }
        fresh_backdrop
    }
}

#[cfg(test)]
mod demand_tests {
    use super::*;

    #[test]
    fn background_polling_does_not_slow_visible_playback() {
        assert_eq!(media_poll_interval(true, false), Duration::from_millis(250));
        assert_eq!(
            media_poll_interval(false, false),
            Duration::from_millis(650)
        );
        for playing in [true, false] {
            assert_eq!(media_poll_interval(playing, true), Duration::from_secs(1));
        }
    }

    #[tokio::test]
    async fn hidden_page_waits_for_actual_visibility_even_after_a_quick_visit() {
        let wake = PageWake::default();
        wake.set_visible(true);
        wake.set_visible(false);
        let wait = wake.wait_visible();
        tokio::pin!(wait);
        tokio::select! {
            biased;
            _ = &mut wait => panic!("stale notification started a hidden worker"),
            _ = tokio::task::yield_now() => {}
        }
        wake.set_visible(true);
        tokio::time::timeout(Duration::from_secs(1), wait)
            .await
            .unwrap();
    }
}
