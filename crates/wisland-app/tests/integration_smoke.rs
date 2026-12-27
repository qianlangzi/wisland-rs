use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use wisland_core::config::Config;
use wisland_core::shape::{Edge, PointF, RectF};
use wisland_core::state::{IslandGeometry, WIN_H, WIN_W};
use wisland_core::theme::{ThemeMode, ThemeState};
use wisland_knowledge::obsidian::{NoteWriteResult, write_note};
use wisland_knowledge::{KnowledgeStore, TaskState};
use wisland_render::{
    ExpandedRenderState, GpuPreference, LiquidGlassRenderer, PageKey, PopupItem, SettingsViewState,
    layout_expanded_hit_zones, layout_settings_hit_zones, probe_adapter_name,
};
use wisland_win32::{ClipboardStore, DirectCompositionHost, IslandWindow};

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("wisland_rs_smoke_{tag}_{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn desktop_popup_uses_the_existing_gpu_device() {
    let window = IslandWindow::new_island(420.0, 150.0, "Wisland 集成测试", true).unwrap();
    let host = DirectCompositionHost::new(window.visual_hwnd()).unwrap();
    let (width, height) = window.physical_size();
    let renderer = unsafe {
        LiquidGlassRenderer::new_for_composition_visual(
            host.visual_ptr(),
            width,
            height,
            GpuPreference::LowPower,
            "",
        )
    }
    .unwrap();
    for kind in ["qq", "wechat", "mail", "feishu", "dingtalk", "dsh"] {
        assert!(renderer.has_brand_icon(kind), "missing bundled {kind} icon");
    }

    let popup = IslandWindow::new(360.0, 84.0, "Wisland 通知集成测试").unwrap();
    let popup_host = DirectCompositionHost::new(popup.hwnd()).unwrap();
    let (width, height) = popup.physical_size();
    let surface =
        unsafe { renderer.popup_surface(popup_host.visual_ptr(), width, height) }.unwrap();
    popup_host.commit().unwrap();
    assert_eq!(surface.adapter_name(), renderer.adapter_name());
    let theme = ThemeState::new(ThemeMode::Light);
    surface
        .render_popup(
            RectF {
                x: 0.0,
                y: 0.0,
                w: 360.0,
                h: 84.0,
            },
            popup.dpi_scale(),
            theme.palette(),
            &PopupItem {
                age_s: 0.5,
                enter: 1.0,
                ..PopupItem::new("mail".into(), "本地测试".into(), "测试通知".into())
            },
        )
        .unwrap();
}

#[test]
fn layered_window_resizes_and_draws_every_page_and_secondary_surface() {
    use wisland_core::shape::anchored_path;
    use wisland_core::state::IslandPaths;
    use wisland_render::{CompactRenderState, GlassFrame};

    let window = IslandWindow::new_island(460., 128., "Wisland layered", false).unwrap();
    let (w, h) = window.physical_size();
    let mut renderer = LiquidGlassRenderer::new_layered(window.visual_hwnd(), w, h, "").unwrap();
    let palette = *ThemeState::new(ThemeMode::Dark).palette();
    let compact = CompactRenderState {
        time_text: "08:30".into(),
        badges: vec!["wechat".into()],
        ..Default::default()
    };
    let mut expanded = ExpandedRenderState::default();
    for page in PageKey::ALL {
        expanded.active_tab = page;
        for open in [true, false] {
            let (width, height) = if open { (800., 560.) } else { (460., 128.) };
            assert!(window.resize_viewport(width, height));
            let (w, h) = window.physical_size();
            renderer.resize(w, h, window.dpi_scale());
            renderer.upload_backdrop(32, 16, &[210; 32 * 16 * 4]);
            let body = RectF {
                x: 40.,
                y: 0.,
                w: if open { 640. } else { 240. },
                h: if open { 430. } else { 36. },
            };
            let paths = IslandPaths {
                body: anchored_path(body, Edge::Top, 12., 18.),
                ..Default::default()
            };
            renderer
                .render_frame(&GlassFrame {
                    viewport_logical: (width, height),
                    dpi_scale: window.dpi_scale(),
                    body_rect: body,
                    paths: &paths,
                    palette,
                    edge: Edge::Top,
                    breath_color: palette.text,
                    breath_alpha: 0.,
                    breath_band_px: 0.,
                    use_backdrop: true,
                    compact: (!open).then_some(&compact),
                    compact_alpha: if open { 0. } else { 1. },
                    mini_blend: 0.,
                    expanded: open.then_some(&expanded),
                    expanded_alpha: if open { 1. } else { 0. },
                })
                .unwrap();
            window.set_input_region(paths).unwrap();
            assert_eq!(window.physical_size(), (w, h));
        }
    }
    for panel in [false, true] {
        let rect = RectF {
            w: if panel { 980. } else { 360. },
            h: if panel { 690. } else { 84. },
            ..Default::default()
        };
        let child = IslandWindow::new_layered(rect.w, rect.h, "Wisland secondary", panel).unwrap();
        let (w, h) = child.physical_size();
        let surface = renderer.layered_popup(child.hwnd(), w, h).unwrap();
        if panel {
            surface
                .render_settings(
                    rect,
                    child.dpi_scale(),
                    &palette,
                    &SettingsViewState::default(),
                )
                .unwrap();
        } else {
            let item = PopupItem {
                age_s: 0.5,
                enter: 1.,
                ..PopupItem::new("mail".into(), "本地测试".into(), "测试通知".into())
            };
            surface
                .render_popup(rect, child.dpi_scale(), &palette, &item)
                .unwrap();
        }
    }
}

#[test]
fn end_to_end_workspace_smoke_with_temp_storage() {
    let tmp = temp_dir("e2e");

    // 1. Config round-trip preserving deferred live/learn keys
    let cfg_path = tmp.join("config.json");
    let mut cfg = Config::default_config();
    cfg.set("island.theme", serde_json::json!("sky"));
    cfg.set("live.asr.final_engine", serde_json::json!("parakeet"));
    cfg.save(&cfg_path).unwrap();
    let reloaded = Config::load_or_default(&cfg_path);
    assert_eq!(reloaded.island().theme, ThemeMode::Sky);
    assert_eq!(reloaded.get_str("live.asr.final_engine"), Some("parakeet"));

    // 2. Knowledge SQLite + Obsidian conflict protection in temp vault
    let db_path = tmp.join("knowledge.db");
    let vault_dir = tmp.join("vault");
    std::fs::create_dir_all(vault_dir.join(".obsidian")).unwrap();
    let mut store = KnowledgeStore::open(&db_path).unwrap();
    let task = store
        .enqueue_text(
            "Rust Direct2D liquid glass note",
            Some("rust-note"),
            &["rust".into()],
            "",
        )
        .unwrap();
    assert_eq!(task.state, TaskState::Queued);
    let first = write_note(
        &vault_dir,
        &task,
        "Rust Note",
        "Summary",
        &["Point A".into()],
        "Inbox",
    )
    .unwrap();
    let (note_path, note_hash) = match first {
        NoteWriteResult::Written {
            note_path,
            note_hash,
        } => (note_path, note_hash),
        NoteWriteResult::Conflict => panic!("unexpected conflict on first write"),
    };

    // Simulate external user edit -> must detect Conflict
    std::fs::write(
        vault_dir.join(&note_path),
        "# User manually edited this note\n",
    )
    .unwrap();
    let mut task_with_note = task.clone();
    task_with_note.note_path = note_path;
    task_with_note.note_hash = note_hash;
    let second = write_note(
        &vault_dir,
        &task_with_note,
        "Rust Note",
        "New Summary",
        &["Point B".into()],
        "Inbox",
    )
    .unwrap();
    assert_eq!(second, NoteWriteResult::Conflict);

    // 3. Clipboard store round-trip
    let clip_path = tmp.join("clipboard.json");
    let mut clip = ClipboardStore::default();
    assert!(clip.push_text("hello wisland", 5));
    clip.save(&clip_path).unwrap();
    let clip2 = ClipboardStore::load(&clip_path).unwrap();
    assert_eq!(clip2.items().len(), 1);
    assert_eq!(clip2.items()[0].text, "hello wisland");

    // 4. All 8 expanded tabs + Settings layout & hit-testing
    let bounds = RectF {
        x: 0.0,
        y: 0.0,
        w: WIN_W,
        h: WIN_H,
    };
    let mut geom = IslandGeometry::new(bounds, Edge::Top, 0.5, 180.0, 36.0);
    geom.set_expanded(true, 340.0);
    for _ in 0..60 {
        geom.step(1.0 / 60.0);
    }
    let body = RectF {
        x: geom.cx.x - geom.w.x / 2.0,
        y: geom.cy.x - geom.h.x / 2.0,
        w: geom.w.x,
        h: geom.h.x,
    };
    let mut exp = ExpandedRenderState::default();
    for tab in PageKey::ALL {
        exp.active_tab = tab;
        let zones = layout_expanded_hit_zones(body, &exp);
        assert_eq!(zones.tabs.len(), 8);
        assert!(zones.settings_btn.is_some());
    }
    let settings = SettingsViewState::default();
    let sz = layout_settings_hit_zones(body, &settings);
    assert!(sz.hit_close(PointF::new(
        sz.close_btn.unwrap().x + 4.0,
        sz.close_btn.unwrap().y + 4.0
    )));

    // 5. Integrated GPU preference & theme hysteresis
    let gpu = probe_adapter_name(GpuPreference::LowPower).unwrap();
    assert!(!gpu.trim().is_empty());
    let mut theme = ThemeState::new(ThemeMode::Auto);
    assert!(!theme.feed_luminance(0.9, 0.0));

    // 6. Workspace invariants: CUSTOM_BUILD and the native knowledge service
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    assert!(root.join("CUSTOM_BUILD").exists());
    assert!(
        root.join("crates/wisland-knowledge-server/src/main.rs")
            .is_file()
    );

    let _ = std::fs::remove_dir_all(&tmp);
}
