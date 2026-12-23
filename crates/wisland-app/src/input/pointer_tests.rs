use super::*;
use crate::config_sync::{glint_region, needs_region_update, viewport_size};
use wisland_core::shape::Edge;
use wisland_core::state::{MINI_DEPTH, MINI_LENGTH};

#[test]
fn captured_seek_ignores_vertical_exit_clamps_and_rejects_track_changes() {
    let track = RectF {
        x: 20.,
        y: 80.,
        w: 200.,
        h: 24.,
    };
    let mut view = ExpandedRenderState {
        active_tab: PageKey::Home,
        nav_progress: 1.,
        ..Default::default()
    };
    view.home.can_seek = true;
    let pos = |x, y, version| {
        seek_ratio(
            &view,
            RectF::default(),
            track,
            PointF::new(x, y),
            2,
            version,
        )
    };
    assert_eq!(pos(120., -100., 2), Some(0.5));
    assert_eq!(pos(-10., 300., 2), Some(0.));
    assert_eq!(pos(300., 20., 2), Some(1.));
    assert_eq!(pos(120., 90., 3), None);
    view.home.can_seek = false;
    assert_eq!(
        seek_ratio(&view, RectF::default(), track, track.center(), 2, 2),
        None
    );
}

#[test]
fn wheel_tracks_fractional_input_and_stops_at_stock_boundaries() {
    let count = wisland_render::pages::stocks::StockTab::ALL.len();
    let mut fraction = 0.;
    assert_eq!(wheel_steps(&mut fraction, -0.5), 0);
    assert_eq!(
        wheel_index(count, 0, wheel_steps(&mut fraction, -0.5)),
        Some(1)
    );
    assert_eq!(wheel_index(count, count - 1, -1), None);
    assert_eq!(wheel_index(count, 0, 1), None);
    assert_eq!(wheel_index(count, 3, 2), Some(1));
    assert_eq!(wheel_index(0, 0, -1), None);
    assert_eq!(wheel_steps(&mut fraction, 0.75), 0);
    assert_eq!(wheel_steps(&mut fraction, -1.), -1);
}

#[test]
fn compact_viewports_fit_media_with_badges_on_each_edge() {
    let state = CompactRenderState {
        mode: CompactViewMode::Media,
        media_playing: true,
        lyric_line: Some("lyrics".into()),
        label_width: 1000.,
        badges: vec!["mail".into(); 6],
        ..Default::default()
    };
    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        let (width, height) = viewport_size(edge, 1., false);
        let (w, h) = state.size_hint_for_edge(edge);
        assert!(width >= w + 36. && height >= h + 36.);
        for scale in [0.5, 1., 1.5, 2.5] {
            let (w, h) = viewport_size(edge, scale, true);
            let bounds = RectF {
                x: 0.,
                y: 0.,
                w: 3000.,
                h: 3000.,
            };
            let mut shape =
                IslandGeometry::new(bounds, edge, 0.5, MINI_LENGTH * scale, MINI_DEPTH * scale);
            shape.set_layout_scale(scale);
            shape.set_expanded(true, 400. * scale);
            for _ in 0..160 {
                shape.step(1. / 120.);
                let outer = shape.build_paths().bounds(body_bounds(&shape));
                assert!(
                    outer.w + 16. <= w && outer.h + 16. <= h,
                    "{edge:?} {scale} {outer:?} in {w}x{h}"
                );
            }
        }
    }
}

fn press(play: Option<PlayTarget>) -> PointerPress {
    PointerPress {
        at: Instant::now(),
        screen: PointF::new(100.0, 200.0),
        offset: PointF::default(),
        dpi: 2.0,
        foreground: 1,
        play: play.map(|target| (target, "app".into(), "song".into())),
        target: PressTarget::Island,
    }
}

#[test]
fn a_released_button_or_foreground_change_ends_the_gesture() {
    let press = press(None);
    assert!(press.is_held(true, 1));
    assert!(!press.is_held(false, 1));
    assert!(!press.is_held(true, 2));
    assert!(press.is_click(PointF::new(108.0, 200.0), 1));
    assert!(!press.is_click(PointF::new(116.0, 200.0), 1));
    assert!(!press.is_click(PointF::new(100.0, 200.0), 2));
}

#[test]
fn compact_pet_face_stays_interactive_while_margins_and_badges_expand() {
    let now = Instant::now();
    let mut compact = CompactRenderState {
        mode: CompactViewMode::Pet,
        badges: vec!["chat".into()],
        ..Default::default()
    };
    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        let (w, h) = compact.size_hint_for_edge(edge);
        let geom = IslandGeometry::new(
            RectF {
                x: 0.,
                y: 0.,
                w: 900.,
                h: 680.,
            },
            edge,
            0.5,
            w,
            h,
        );
        let body = body_bounds(&geom);
        let face = compact.pet_center(body, edge);
        let (margin, badge) = if edge.is_horizontal() {
            (
                PointF::new(body.x + 12.0, body.center().y),
                PointF::new(body.x + body.w - 16.0, body.center().y),
            )
        } else {
            (
                PointF::new(body.center().x, body.y + 10.0),
                PointF::new(body.center().x, body.y + body.h - 14.0),
            )
        };
        let mut since = None;
        update_compact_hover(&mut compact, &geom, margin, &mut since, now);
        assert_eq!(since, Some(now), "{edge:?} margin should expand");
        update_compact_hover(
            &mut compact,
            &geom,
            face,
            &mut since,
            now + Duration::from_millis(50),
        );
        assert_eq!(
            since, None,
            "{edge:?} pet face should suppress hover expand"
        );
        update_compact_hover(
            &mut compact,
            &geom,
            badge,
            &mut since,
            now + Duration::from_millis(80),
        );
        assert!(since.is_some(), "{edge:?} badge area should expand");
        compact.switch_from = Some(CompactViewMode::Clock);
        update_compact_hover(&mut compact, &geom, face, &mut since, now);
        assert_eq!(since, None, "{edge:?} incoming face must not expand");
        compact.switch_from = None;
    }
    let mini = IslandGeometry::new(
        RectF {
            x: 0.,
            y: 0.,
            w: 900.,
            h: 680.,
        },
        Edge::Top,
        0.5,
        MINI_LENGTH,
        MINI_DEPTH,
    );
    assert!(!compact.in_pet_zone(body_bounds(&mini), Edge::Top, body_bounds(&mini).center()));
}

#[test]
fn hovering_padded_control_cancels_pending_expansion_on_each_edge() {
    let now = Instant::now();
    let mut compact = CompactRenderState {
        mode: CompactViewMode::Media,
        media_playing: true,
        can_play_pause: true,
        media_title: "video".into(),
        badges: vec!["chat".into()],
        ..Default::default()
    };
    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        let (w, h) = compact.size_hint_for_edge(edge);
        let geom = IslandGeometry::new(
            RectF {
                x: 0.,
                y: 0.,
                w: 900.,
                h: 680.,
            },
            edge,
            0.5,
            w,
            h,
        );
        let body = body_bounds(&geom);
        let mut since = None;
        update_compact_hover(&mut compact, &geom, body.center(), &mut since, now);
        assert_eq!(since, Some(now));
        let mut padded = compact.media_play_rect(body, edge).center();
        if edge.is_horizontal() {
            padded.x -= 19.;
        } else {
            padded.y -= 19.;
        }
        assert!(geom.hit_test(padded));
        update_compact_hover(
            &mut compact,
            &geom,
            padded,
            &mut since,
            now + Duration::from_millis(150),
        );
        assert_eq!(since, None);
        assert_eq!(
            play_target(&geom, &ExpandedRenderState::default(), &compact, padded),
            Some(PlayTarget::Compact)
        );
        compact.can_play_pause = false;
        assert!(!compact.hit_play(body, edge, padded));
        // Hovering the play/pause button zone must never trigger expand even when paused or non-interactive.
        compact.media_playing = false;
        update_compact_hover(
            &mut compact,
            &geom,
            padded,
            &mut since,
            now + Duration::from_millis(200),
        );
        assert_eq!(since, None);
        // Hovering or clicking a notification badge next to the play button must not trigger playback.
        let badge_pt = if edge.is_horizontal() {
            PointF::new(body.x + body.w - 16.0, body.center().y)
        } else {
            PointF::new(body.center().x, body.y + body.h - 14.0)
        };
        assert!(!compact.in_play_zone(body, edge, badge_pt));
        assert!(!compact.hit_play(body, edge, badge_pt));
        assert_eq!(
            play_target(&geom, &ExpandedRenderState::default(), &compact, badge_pt),
            None
        );
        compact.media_playing = true;
        compact.can_play_pause = true;
    }
    // Mini 44x10 collapsed pill must never intercept clicks as playback toggle.
    let mini_geom = IslandGeometry::new(
        RectF {
            x: 0.,
            y: 0.,
            w: 900.,
            h: 680.,
        },
        Edge::Top,
        0.5,
        MINI_LENGTH,
        MINI_DEPTH,
    );
    let mini_body = body_bounds(&mini_geom);
    assert!(!compact.in_play_zone(mini_body, Edge::Top, mini_body.center()));
    assert_eq!(
        play_target(
            &mini_geom,
            &ExpandedRenderState::default(),
            &compact,
            mini_body.center()
        ),
        None
    );
}

#[test]
fn expanded_blank_home_pet_and_mini_strip_drag_on_the_first_crossing() {
    let blank = PressTarget::expanded(false, None);
    let home = PressTarget::expanded(false, Some(HomeTarget::Pet));
    let mini = PressTarget::compact(true, false);
    assert_eq!(blank, PressTarget::Island);
    assert_eq!(home, PressTarget::HomePet);
    assert_eq!(mini, PressTarget::Island);
    for target in [blank, home, mini] {
        for dpi in [1., 1.5, 2.] {
            let mut geom = IslandGeometry::default();
            let p = PointerPress {
                target,
                dpi,
                ..press(None)
            };
            let jitter = PointF::new(p.screen.x + 4. * dpi, p.screen.y);
            assert!(!p.begin_drag_if_moved(&mut geom, jitter, 1));
            assert!(p.is_click(jitter, 1));
            // This can be the only move, or the release with no intervening move.
            let end = PointF::new(p.screen.x + 3. * dpi, p.screen.y + 4. * dpi);
            assert!(p.begin_drag_if_moved(&mut geom, end, 1));
            assert!(!p.begin_drag_if_moved(&mut geom, p.screen, 1));
            assert_eq!(geom.mode, IslandMode::Dragging);
        }
    }
}

#[test]
fn compact_pill_controls_and_foreground_changes_do_not_drag_the_island() {
    let mut geom = IslandGeometry::default();
    let screen = PointF::new(200., 400.);
    for target in [
        PressTarget::compact(false, false),
        PressTarget::compact(false, true),
        PressTarget::expanded(true, None),
        PressTarget::expanded(true, Some(HomeTarget::Seek)),
    ] {
        let p = PointerPress {
            target,
            ..press(None)
        };
        assert!(!p.begin_drag_if_moved(&mut geom, screen, 1));
    }
    for play in [PlayTarget::Compact, PlayTarget::Expanded] {
        assert!(!press(Some(play)).begin_drag_if_moved(&mut geom, screen, 1));
    }
    assert!(!press(None).begin_drag_if_moved(&mut geom, screen, 2));
    assert_eq!(geom.mode, IslandMode::Anchored);
}

#[test]
fn releasing_captured_expanded_pointer_outside_schedules_hover_leave() {
    assert!(should_schedule_hover_leave(true, "hover", false, false));
    assert!(!should_schedule_hover_leave(true, "hover", false, true));
    assert!(!should_schedule_hover_leave(false, "hover", false, false));
    assert!(!should_schedule_hover_leave(true, "click", false, false));
    assert!(!should_schedule_hover_leave(true, "hover", true, false));
}

#[test]
fn expanded_blank_content_is_draggable_while_controls_stay_interactive() {
    let body = RectF {
        x: 20.,
        y: 20.,
        w: 640.,
        h: 260.,
    };
    let expanded = ExpandedRenderState::default();
    let zones = layout_expanded_hit_zones(body, &expanded);
    let pet = zones.home.expect("home layout").pet.center();
    let settings = zones.settings_btn.expect("settings button").center();
    let tab = zones.tabs[0].1.center();
    let blank_margin = PointF::new(body.x + 4., body.y + body.h - 4.);

    assert!(!zones.hit_interactive(pet, &expanded));
    assert!(!zones.hit_interactive(blank_margin, &expanded));
    assert!(zones.hit_interactive(settings, &expanded));
    assert!(zones.hit_interactive(tab, &expanded));
    assert_eq!(
        PressTarget::expanded(zones.hit_interactive(pet, &expanded), Some(HomeTarget::Pet)),
        PressTarget::HomePet
    );
    assert_eq!(
        PressTarget::expanded(zones.hit_interactive(blank_margin, &expanded), None),
        PressTarget::Island
    );
    assert_eq!(
        PressTarget::expanded(zones.hit_interactive(settings, &expanded), None),
        PressTarget::Control
    );
}

#[test]
fn interaction_frames_follow_refresh_rate() {
    assert_eq!(animation_period(0), animation_period(60));
    assert_eq!(animation_period(120), animation_period(240));
    assert_eq!(animation_period(165), Duration::from_secs_f64(2. / 165.));
    assert!(animation_period(165) < animation_period(60));
}

#[test]
fn glint_band_tracks_the_exposed_edge() {
    let body = RectF {
        x: 60.,
        y: 50.,
        w: 220.,
        h: 80.,
    };
    let top = glint_region(body, Edge::Top, false);
    assert!(top.y < 130. && top.y + top.h >= 139. && top.y > 100.);
    let bottom = glint_region(body, Edge::Bottom, false);
    assert!(bottom.y <= 41. && bottom.y + bottom.h > 50.);
    let left = glint_region(body, Edge::Left, false);
    assert!(left.x < 280. && left.x + left.w >= 289.);
    let right = glint_region(body, Edge::Right, false);
    assert!(right.x <= 51. && right.x + right.w > 60.);
}

#[test]
fn clipping_region_waits_for_collapse_but_allows_growth() {
    let old = RectF {
        x: 0.,
        y: 0.,
        w: 640.,
        h: 466.,
    };
    let small = RectF { h: 240., ..old };
    assert!(!needs_region_update(old, small, true));
    assert!(needs_region_update(small, old, true));
    assert!(needs_region_update(old, small, false));
}

#[test]
fn playback_requires_the_same_button_and_track_at_both_ends() {
    assert!(
        press(None)
            .play_command(Some(PlayTarget::Compact), "app", "song")
            .is_none()
    );
    assert!(
        press(Some(PlayTarget::Compact))
            .play_command(None, "app", "song")
            .is_none()
    );
    assert!(
        press(Some(PlayTarget::Expanded))
            .play_command(Some(PlayTarget::Compact), "app", "song")
            .is_none()
    );
    assert!(
        press(Some(PlayTarget::Compact))
            .play_command(Some(PlayTarget::Compact), "other", "song")
            .is_none()
    );
    assert!(
        press(Some(PlayTarget::Compact))
            .play_command(Some(PlayTarget::Compact), "app", "new song")
            .is_none()
    );
    assert!(
        matches!(press(Some(PlayTarget::Compact)).play_command(Some(PlayTarget::Compact), "app", "song"),
            Some((app, title)) if app == "app" && title == "song")
    );
}
