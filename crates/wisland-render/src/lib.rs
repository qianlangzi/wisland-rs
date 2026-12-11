pub mod pipeline;
pub mod tessellate;

#[cfg(test)]
mod tests {
    use wisland_core::shape::{Edge, RectF, anchored_path, drip_path, neck_path};

    use crate::pipeline::{GpuPreference, probe_adapter_name};
    use crate::tessellate::{tessellate_fill, tessellate_shadow, tessellate_stroke};

    #[test]
    fn tessellates_anchored_liquid_contours_on_all_four_edges() {
        let rect = RectF {
            x: 370.0,
            y: 0.0,
            w: 160.0,
            h: 36.0,
        };
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            let path = anchored_path(rect, edge, 13.0, 18.0);
            let fill = tessellate_fill(&[&path], [1.0, 1.0, 1.0, 1.0]);
            let stroke = tessellate_stroke(&[&path], 1.6, [0.0, 0.0, 0.0, 0.3], (0.0, 0.0));
            let shadow = tessellate_shadow(&[&path]);
            assert!(!fill.is_empty(), "fill should produce triangles for {edge:?}");
            assert!(!stroke.is_empty(), "stroke should produce triangles for {edge:?}");
            assert!(!shadow.is_empty(), "shadow should produce triangles for {edge:?}");
        }
    }

    #[test]
    fn tessellates_neck_and_drip_paths() {
        let neck = neck_path(Edge::Top, 0.0, 450.0, 160.0, 24.0, 0.4, 1.0, 13.0, 8.0);
        let drip = drip_path(Edge::Top, 0.0, 450.0, 6.0);
        let fill = tessellate_fill(&[&neck, &drip], [1.0, 1.0, 1.0, 1.0]);
        assert!(!fill.is_empty());
    }

    #[test]
    fn low_power_adapter_selects_integrated_gpu() {
        let name = probe_adapter_name(GpuPreference::LowPower).expect("DX12 adapter should exist");
        println!("LowPower DX12 adapter: {name}");
        assert!(
            !name.to_ascii_lowercase().contains("nvidia"),
            "LowPower should prefer integrated GPU, got: {name}"
        );
    }
}
