use bytemuck::{Pod, Zeroable};
use lyon_tessellation::math::point;
use lyon_tessellation::path::Path;
use lyon_tessellation::{
    BuffersBuilder, FillOptions, FillTessellator, FillVertex, StrokeOptions, StrokeTessellator,
    StrokeVertex, VertexBuffers,
};
use wisland_core::shape::PathCmd;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct GlassVertex {
    pub pos: [f32; 2],
    pub color: [f32; 4],
}

#[derive(Clone, Debug, Default)]
pub struct MeshBuffers {
    pub vertices: Vec<GlassVertex>,
    pub indices: Vec<u32>,
}

impl MeshBuffers {
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    pub fn extend(&mut self, other: MeshBuffers) {
        let base = self.vertices.len() as u32;
        self.vertices.extend(other.vertices);
        self.indices
            .extend(other.indices.into_iter().map(|idx| idx + base));
    }
}

pub fn build_lyon_path(cmds: &[PathCmd], offset: (f32, f32)) -> Path {
    let mut builder = Path::builder();
    let mut open = false;
    let (ox, oy) = offset;
    for &cmd in cmds {
        match cmd {
            PathCmd::MoveTo(p) => {
                if open {
                    builder.end(false);
                }
                builder.begin(point(p.x + ox, p.y + oy));
                open = true;
            }
            PathCmd::LineTo(p) => {
                if open {
                    builder.line_to(point(p.x + ox, p.y + oy));
                }
            }
            PathCmd::CubicTo(c1, c2, to) => {
                if open {
                    builder.cubic_bezier_to(
                        point(c1.x + ox, c1.y + oy),
                        point(c2.x + ox, c2.y + oy),
                        point(to.x + ox, to.y + oy),
                    );
                }
            }
            PathCmd::Close => {
                if open {
                    builder.close();
                    open = false;
                }
            }
        }
    }
    if open {
        builder.end(false);
    }
    builder.build()
}

pub fn tessellate_fill(paths: &[&[PathCmd]], color: [f32; 4]) -> MeshBuffers {
    let mut combined = MeshBuffers::default();
    let mut tessellator = FillTessellator::new();
    let options = FillOptions::tolerance(0.25);

    for cmds in paths {
        if cmds.is_empty() {
            continue;
        }
        let path = build_lyon_path(cmds, (0.0, 0.0));
        let mut geom: VertexBuffers<GlassVertex, u32> = VertexBuffers::new();
        let res = tessellator.tessellate_path(
            &path,
            &options,
            &mut BuffersBuilder::new(&mut geom, move |v: FillVertex| GlassVertex {
                pos: [v.position().x, v.position().y],
                color,
            }),
        );
        if res.is_ok() && !geom.indices.is_empty() {
            combined.extend(MeshBuffers {
                vertices: geom.vertices,
                indices: geom.indices,
            });
        }
    }
    combined
}

pub fn tessellate_stroke(
    paths: &[&[PathCmd]],
    line_width: f32,
    color: [f32; 4],
    offset: (f32, f32),
) -> MeshBuffers {
    let mut combined = MeshBuffers::default();
    let mut tessellator = StrokeTessellator::new();
    let options = StrokeOptions::tolerance(0.25).with_line_width(line_width);

    for cmds in paths {
        if cmds.is_empty() {
            continue;
        }
        let path = build_lyon_path(cmds, offset);
        let mut geom: VertexBuffers<GlassVertex, u32> = VertexBuffers::new();
        let res = tessellator.tessellate_path(
            &path,
            &options,
            &mut BuffersBuilder::new(&mut geom, move |v: StrokeVertex| GlassVertex {
                pos: [v.position().x, v.position().y],
                color,
            }),
        );
        if res.is_ok() && !geom.indices.is_empty() {
            combined.extend(MeshBuffers {
                vertices: geom.vertices,
                indices: geom.indices,
            });
        }
    }
    combined
}

/// Exact 3-layer soft drop shadow matching `wisland/ui/island.py::_stroke_shadow`.
pub fn tessellate_shadow(paths: &[&[PathCmd]]) -> MeshBuffers {
    let mut out = MeshBuffers::default();
    for (width, alpha_u8) in [(14.0_f32, 5_u8), (8.0, 9), (4.0, 14)] {
        let color = [0.0, 0.0, 0.0, alpha_u8 as f32 / 255.0];
        out.extend(tessellate_stroke(paths, width, color, (0.0, 1.5)));
    }
    out
}
