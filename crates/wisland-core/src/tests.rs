use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::json;

use crate::config::Config;
use crate::shape::{
    Edge, PathCmd, PointF, RectF, anchored_path, body_path, body_points, deform, drip_path,
    flatten_path, neck_path, point_in_polygon, poly_path,
};
use crate::spring::{Spring, clamp, ease_out, lerp, smooth};
use crate::state::{BREAK, EXP_W, FILLET, IslandGeometry, IslandMode, JOIN};
use crate::theme::{Glyphs, MotionMode, Rgba, ThemeMode, ThemeState, kind_color, kind_light_color};

const EDGES: [Edge; 4] = [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right];

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
            ".config-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0.join("config.json"));
        let _ = fs::remove_dir(&self.0);
    }
}

#[test]
fn config_merges_settings_and_round_trips_unknown_json() {
    let dir = TestDir::new();
    let path = dir.0.join("config.json");
    fs::write(
        &path,
        r#"{
        "island": {"edge":"right", "scale":1.5, "motion":"quiet", "gpu_preference":"low_power"},
        "live": {"audio": {"source":"mic"}, "extension": [null, {"counter":18446744073709551616}]},
        "learn": {"extension": {"decimal":0.1234567890123456789012345}},
        "launcher": [], "unrecognized": null
    }"#,
    )
    .unwrap();
    let mut config = Config::load_or_default(&path);
    assert_eq!(config.get_str("live.audio.source"), Some("mic"));
    assert_eq!(config.get_u64("live.audio.block_ms"), Some(80));
    assert_eq!(config.get_bool("learn.auto_sync"), Some(false));
    assert_eq!(config.get("launcher"), Some(&json!([])));
    assert_eq!(config.get("unrecognized"), Some(&json!(null)));
    assert_eq!(
        config.get("live.extension").unwrap()[1]["counter"].to_string(),
        "18446744073709551616"
    );
    assert_eq!(
        config.get("learn.extension.decimal").unwrap().to_string(),
        "0.1234567890123456789012345"
    );
    config.set("learn.extension.enabled", json!(true));
    config.set("island.theme", json!("sky"));
    let view = config.island();
    assert_eq!(view.edge, Edge::Right);
    assert_eq!(view.theme, ThemeMode::Sky);
    assert_eq!(view.motion, MotionMode::Quiet);
    assert_eq!(view.gpu_preference, "low_power");
    assert_eq!(view.scale, 1.5);
    assert_eq!(view.blur_fps, 8);
    config.save(&path).unwrap();
    assert_eq!(Config::load_or_default(&path), config);
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}

#[test]
fn online_details_respects_legacy_opt_out_and_independent_choice() {
    let dir = TestDir::new();
    let path = dir.0.join("config.json");
    fs::write(&path, r#"{"media":{"lyrics":false}}"#).unwrap();
    let mut cfg = Config::read(&path).unwrap();
    assert_eq!(cfg.get_bool("media.online_details"), Some(false));
    cfg.set("media.online_details", json!(true));
    cfg.save(&path).unwrap();
    assert_eq!(
        Config::read(&path)
            .unwrap()
            .get_bool("media.online_details"),
        Some(true)
    );
}

#[test]
fn config_recovers_from_missing_corrupt_and_non_object_json() {
    let dir = TestDir::new();
    let path = dir.0.join("config.json");
    assert_eq!(Config::load_or_default(&path), Config::default());
    for invalid in ["{\"island\":", "[]", "null"] {
        fs::write(&path, invalid).unwrap();
        assert_eq!(Config::load_or_default(&path), Config::default());
        let mut recovered = Config::load_or_default(&path);
        recovered.set("island.theme", json!("sky"));
        assert!(recovered.save(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
        recovered.replace_file(&path).unwrap();
        assert_eq!(
            Config::read(&path).unwrap().get_str("island.theme"),
            Some("sky")
        );
    }
    let mut config = Config::default();
    config.set("island.blur_fps", json!("fast"));
    assert_eq!(config.get_u64("island.blur_fps"), None);
    assert_eq!(config.island().blur_fps, 8);
}

#[test]
fn spring_uses_fixed_maximum_substep_and_preserves_damping_ratio() {
    let mut spring = Spring::new(0.0, 300.0, 0.62, 0.0001);
    spring.to(100.0, Some(400.0), None);
    assert_eq!(spring.k, 400.0);
    assert!((spring.c - 24.8).abs() < 1e-5);
    let mut substeps = spring;
    for _ in 0..4 {
        substeps.step(1.0 / 240.0);
    }
    spring.step(1.0 / 60.0);
    assert_eq!(spring, substeps);
}

#[test]
fn underdamped_spring_overshoots_and_settles() {
    let mut spring = Spring::new(0.0, 300.0, 0.38, 0.05);
    assert!(spring.is_at_rest());
    spring.to(100.0, None, None);
    assert!(!spring.is_at_rest());
    let mut peak = 0.0_f32;
    for _ in 0..180 {
        spring.step(1.0 / 60.0);
        peak = peak.max(spring.x);
    }
    assert!(peak > 120.0);
    assert!(spring.is_at_rest());
    assert_eq!((spring.x, spring.v), (100.0, 0.0));
    spring.v = spring.eps * 8.0;
    assert!(!spring.is_at_rest());
    spring.snap(-5.0);
    assert!(spring.is_at_rest());
    assert_eq!((spring.x, spring.target, spring.v), (-5.0, -5.0, 0.0));
}

#[test]
fn interpolation_helpers_match_reference() {
    assert_eq!(clamp(-1.0, 0.0, 1.0), 0.0);
    assert_eq!(lerp(2.0, 6.0, 1.5), 8.0);
    assert_eq!(smooth(0.25), 0.15625);
    assert_eq!(ease_out(0.5), 0.875);
    assert_eq!(smooth(2.0), 1.0);
    assert_eq!(ease_out(-2.0), 0.0);
}

#[test]
fn deformation_handles_dot_product_rounded_above_one() {
    let point = (1..128)
        .find_map(|index| {
            let point = PointF::new(100.0, index as f32);
            let length = point.x.hypot(point.y);
            let dot = (point.x / length).powi(2) + (point.y / length).powi(2);
            (dot > 1.0).then_some(point)
        })
        .expect("an f32 unit vector rounded above one");
    let deformed = deform(&[point], 0.0, 0.0, point.x, point.y, 35.0, None);
    assert!(deformed[0].x.is_finite() && deformed[0].y.is_finite());
    assert!(deformed[0].x > point.x);
    let wave = |_x, _y, _nx, _ny| 3.0;
    assert_eq!(
        deform(
            &[PointF::new(4.0, 0.0)],
            0.0,
            0.0,
            0.0,
            0.0,
            35.0,
            Some(&wave)
        ),
        [PointF::new(7.0, 0.0)]
    );
}

#[test]
fn edge_paths_flatten_to_closed_hittable_contours() {
    for edge in EDGES {
        let rect = if edge.is_horizontal() {
            RectF {
                x: 20.0,
                y: 40.0,
                w: 80.0,
                h: 30.0,
            }
        } else {
            RectF {
                x: 40.0,
                y: 20.0,
                w: 30.0,
                h: 80.0,
            }
        };
        let line = edge.line(rect);
        let center = edge.along(rect.center());
        let map = |along, depth| edge.map(line, center + along, depth);
        let anchored = anchored_path(rect, edge, FILLET, 12.0);
        assert_eq!(anchored[0], PathCmd::MoveTo(map(-53.0, -1.5)));
        assert_eq!(anchored.last(), Some(&PathCmd::Close));
        let anchored = flatten_path(&anchored, 0.1);
        assert!(point_in_polygon(map(0.0, 15.0), &anchored), "{edge:?}");
        assert!(point_in_polygon(map(52.0, 0.0), &anchored), "{edge:?}");
        assert!(!point_in_polygon(map(52.0, 10.0), &anchored), "{edge:?}");
        assert!(!point_in_polygon(map(0.0, 31.0), &anchored), "{edge:?}");
        let neck = neck_path(edge, line, center, 80.0, 40.0, 0.625, 1.0, FILLET, 12.0);
        assert_eq!(
            neck.iter()
                .filter(|cmd| matches!(cmd, PathCmd::CubicTo(..)))
                .count(),
            4
        );
        let neck = flatten_path(&neck, 0.1);
        assert!(point_in_polygon(map(0.0, 42.0), &neck));
        assert!(!point_in_polygon(map(30.0, 20.0), &neck));
        assert!(neck_path(edge, line, center, 80.0, 40.0, 0.6, 0.01, FILLET, 12.0).is_empty());
        let drip = flatten_path(&drip_path(edge, line, center, 7.5), 0.1);
        assert!(point_in_polygon(map(0.0, 5.0), &drip));
        assert!(!point_in_polygon(map(0.0, 12.0), &drip));
        assert!(drip_path(edge, line, center, 0.4).is_empty());
        assert_eq!(Edge::from_str_lossy(edge.as_str()), edge);
    }
}

#[test]
fn flattening_respects_tolerance_and_curved_corners() {
    let rect = RectF {
        x: 0.0,
        y: 0.0,
        w: 100.0,
        h: 30.0,
    };
    let path = body_path(rect, [99.0; 4]);
    let fine = flatten_path(&path, 0.05);
    assert!(fine.len() > flatten_path(&path, 2.0).len());
    assert!(point_in_polygon(PointF::new(15.0, 0.0), &fine));
    assert!(!point_in_polygon(PointF::new(1.0, 1.0), &fine));
    assert!(!point_in_polygon(PointF::new(0.0, 0.0), &[]));
    let sampled = poly_path(&body_points(rect, [15.0; 4], 4.0));
    assert!(point_in_polygon(
        rect.center(),
        &flatten_path(&sampled, 0.25)
    ));
    assert!(poly_path(&fine[..2]).is_empty());
}

#[test]
fn auto_theme_uses_ema_hysteresis_and_responsive_dwell() {
    let mut theme = ThemeState::default();
    assert!(theme.palette().dark);
    assert!(!theme.feed_luminance(1.0, 0.0));
    assert!(!theme.feed_luminance(1.0, 0.44));
    assert!(theme.feed_luminance(1.0, 0.46));
    assert!(!theme.palette().dark);
    for step in 1..20 {
        assert!(!theme.feed_luminance(0.46, 1.0 + step as f64 * 0.1));
    }
    assert!(!theme.feed_luminance(0.0, 10.0));
    assert!(!theme.feed_luminance(0.0, 10.44));
    assert!(theme.feed_luminance(0.0, 10.46));
    assert!(theme.palette().dark);
}

#[test]
fn interrupted_theme_dwell_resets_and_fixed_mode_does_not_flip() {
    let mut theme = ThemeState::default();
    assert!(!theme.feed_luminance(1.0, 0.0));
    assert!(!theme.feed_luminance(1.0, 0.30));
    assert!(!theme.feed_luminance(0.0, 0.40));
    assert!(!theme.feed_luminance(1.0, 1.0));
    assert!(!theme.feed_luminance(1.0, 1.44));
    assert!(theme.feed_luminance(1.0, 1.46));
    assert!(theme.set_mode(ThemeMode::Rouge));
    for now in 8..16 {
        assert!(!theme.feed_luminance(1.0, f64::from(now)));
    }
    assert_eq!(theme.palette().on, Rgba::rgb(0xff7ca2));
}

#[test]
fn palette_preserves_colors_and_linear_conversion_leaves_alpha_unchanged() {
    let theme = ThemeState::new(ThemeMode::Sky);
    assert_eq!(theme.palette().tint, Rgba::new(50, 171, 253, 215));
    assert_eq!(theme.palette().tint2, Some(Rgba::new(247, 239, 225, 230)));
    assert_eq!(kind_color("wechat"), Rgba::rgb(0x07c160));
    assert_eq!(kind_light_color("wechat"), Rgba::rgb(0x8ff0dd));
    assert_eq!(kind_color("unknown"), kind_color("other"));
    assert_eq!(Glyphs::HOME, '\u{e80f}');
    let color = Rgba::new(10, 128, 255, 60);
    let linear = color.to_linear_array();
    assert!((linear[0] - 0.00303527).abs() < 1e-7);
    assert!((linear[1] - 0.2158605).abs() < 1e-7);
    assert_eq!(linear[2], 1.0);
    assert_eq!(linear[3], color.to_f32_array()[3]);
}

fn settle(island: &mut IslandGeometry) {
    for _ in 0..240 {
        if !island.step(1.0 / 60.0) {
            return;
        }
    }
    panic!("island did not settle");
}

#[test]
fn drag_tracks_each_sample_and_release_still_animates() {
    let bounds = RectF {
        x: -1920.,
        y: -100.,
        w: 1920.,
        h: 1080.,
    };
    for motion in [MotionMode::Full, MotionMode::Standard, MotionMode::Quiet] {
        for hz in [30., 60., 90., 120., 144., 165., 240., 360.] {
            let mut island = IslandGeometry::new(bounds, Edge::Top, 0.5, 160., 36.);
            island.motion_mode = motion;
            island.begin_drag();
            for i in 1..=20 {
                let p = PointF::new(-960. + i as f32 * 12.5, -82. + i as f32 * 8.);
                island.drag_to(p);
                island.step(1. / hz);
                assert_eq!(PointF::new(island.cx.x, island.cy.x), p);
            }
            let mut quiet = island.clone();
            quiet.motion_mode = MotionMode::Quiet;
            assert_eq!(
                island.build_paths().body != quiet.build_paths().body,
                motion != MotionMode::Quiet,
            );
            island.end_drag();
            assert_eq!(island.mode, IslandMode::Snapping);
            assert_ne!(island.cy.x, island.cy.target);
            settle(&mut island);
            assert_eq!(island.mode, IslandMode::Anchored);
            assert_eq!(island.cy.x, -82.);
        }
    }
}

#[test]
fn hovering_compact_island_squashes_it_toward_its_edge_and_springs_back() {
    let bounds = RectF {
        x: 0.0,
        y: 0.0,
        w: 1200.0,
        h: 800.0,
    };
    for edge in EDGES {
        let (w, h) = if edge.is_horizontal() {
            (160.0, 36.0)
        } else {
            (50.0, 100.0)
        };
        let mut island = IslandGeometry::new(bounds, edge, 0.5, w, h);
        let line = edge.line(bounds);
        let extent = |island: &IslandGeometry| {
            let points = flatten_path(&island.build_paths().body, 0.1);
            let depth = points
                .iter()
                .map(|p| (if edge.is_horizontal() { p.y } else { p.x } - line).abs())
                .fold(0.0_f32, f32::max);
            let along: Vec<f32> = points.iter().map(|&p| edge.along(p)).collect();
            let span = along.iter().copied().fold(f32::MIN, f32::max)
                - along.iter().copied().fold(f32::MAX, f32::min);
            (depth, span)
        };
        let (rest_depth, rest_span) = extent(&island);
        island.poke_to(1.0);
        settle(&mut island);
        let (pressed_depth, pressed_span) = extent(&island);
        assert!(
            pressed_depth < rest_depth * 0.9,
            "{edge:?} {pressed_depth} vs {rest_depth}"
        );
        assert!(pressed_span > rest_span, "{edge:?}");
        island.poke_to(0.0);
        let mut bulged = false;
        for _ in 0..60 {
            island.step(1.0 / 60.0);
            bulged |= extent(&island).0 > rest_depth + 0.2;
        }
        assert!(bulged, "{edge:?} release should overshoot outward");
        settle(&mut island);
        assert_eq!(extent(&island), (rest_depth, rest_span));

        island.poke_to(1.0);
        island.set_expanded(true, 200.0);
        assert_eq!(island.poke.x, 0.0);
        island.set_expanded(false, 0.0);
        settle(&mut island);
        island.motion_mode = MotionMode::Quiet;
        island.poke_to(1.0);
        assert_eq!(extent(&island), (rest_depth, rest_span));
    }
}

#[test]
fn moving_the_press_changes_the_local_contour_without_moving_the_anchor() {
    let bounds = RectF {
        x: -1200.,
        y: -600.,
        w: 1200.,
        h: 800.,
    };
    for edge in EDGES {
        let (w, h) = if edge.is_horizontal() {
            (180., 36.)
        } else {
            (36., 180.)
        };
        let mut island = IslandGeometry::new(bounds, edge, 0.5, w, h);
        let point = |offset, depth| {
            edge.map(
                edge.line(bounds),
                edge.along(bounds.center()) + offset,
                depth,
            )
        };
        for side in [-1., 1.] {
            island.poke_at(point(side * 60., 16.), 1.);
            settle(&mut island);
            let rect = island.body_rect();
            assert!((edge.line(rect) - edge.line(bounds)).abs() < 0.001);
            assert!(!island.hit_test(point(side * 42., 28.)), "{edge:?} near");
            assert!(island.hit_test(point(-side * 42., 28.)), "{edge:?} far");
            assert!(island.hit_test(point(0., 4.)));
        }
    }
}

#[test]
fn island_expands_breaks_its_neck_and_snaps_back_on_every_edge() {
    let bounds = RectF {
        x: 100.0,
        y: 50.0,
        w: 1300.0,
        h: 900.0,
    };
    for edge in EDGES {
        let mut island = IslandGeometry::new(bounds, edge, 0.5, 160.0, 36.0);
        let along = edge.along(bounds.center());
        let map = |depth| edge.map(edge.line(bounds), along, depth);
        assert_eq!(island.mode, IslandMode::Anchored);
        assert!(island.hit_test(map(5.0)));
        assert!(!island.hit_test(map(400.0)));
        island.set_expanded(true, 200.0);
        assert!(island.step(1.0 / 60.0));
        settle(&mut island);
        assert!(island.expanded);
        assert_eq!(island.w.x, EXP_W);
        assert!(island.hit_test(map(5.0)));
        island.set_expanded(false, 0.0);
        settle(&mut island);
        let half_depth = if edge.is_horizontal() {
            island.h.x
        } else {
            island.w.x
        } / 2.0;
        island.motion_mode = MotionMode::Quiet;
        island.begin_drag();
        island.drag_to(map(half_depth + BREAK - 1.0));
        island.step(1.0 / 60.0);
        assert!(island.build_paths().neck.is_some());
        assert!(island.hit_test(map(JOIN)));
        island.drag_to(map(half_depth + BREAK + 5.0));
        assert!(island.step(1.0 / 60.0));
        let paths = island.build_paths();
        assert_eq!(island.mode, IslandMode::Dragging);
        assert!(paths.neck.is_none());
        assert!(paths.drip.is_some());
        assert!(island.hit_test(map(3.0)));
        assert!(!island.hit_test(map(JOIN)));
        island.end_drag();
        assert_eq!(island.mode, IslandMode::Snapping);
        assert_eq!(island.edge, edge);
        settle(&mut island);
        assert_eq!(island.mode, IslandMode::Anchored);
        assert!(island.hit_test(map(5.0)));
        assert!(island.build_paths().drip.is_none());
    }
}
