//! Two-line captions in the fixed slot between the cover and the equalizer.
use super::{CompactRenderState, RectF, draw_text};
use std::cell::RefCell;
use windows::Win32::Graphics::{
    Direct2D::{
        Common::{D2D_RECT_F, D2D1_COLOR_F},
        ID2D1DeviceContext,
    },
    DirectWrite::{
        DWRITE_LINE_METRICS, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_METRICS,
        DWRITE_WORD_WRAPPING_EMERGENCY_BREAK, IDWriteFactory, IDWriteTextFormat,
    },
};

#[derive(Clone)]
pub(super) struct SideCaption {
    factory: IDWriteFactory,
    fonts: [IDWriteTextFormat; 2],
    cache: RefCell<Option<Layout>>,
}

#[derive(Clone)]
struct Layout {
    text: String,
    width: f32,
    font: usize,
    rows: Vec<String>,
}

impl SideCaption {
    pub(super) fn new(
        factory: &IDWriteFactory,
        normal: IDWriteTextFormat,
        dense: IDWriteTextFormat,
    ) -> Self {
        Self {
            factory: factory.clone(),
            fonts: [normal, dense],
            cache: RefCell::new(None),
        }
    }

    // DirectWrite resolves fallback fonts, CJK punctuation, word breaks and UTF-16 clusters.
    // Only rebuild this on text/width changes, never on a normal animation frame.
    fn wrap(&self, text: &[u16], width: f32, font: usize) -> windows::core::Result<Vec<String>> {
        let mut metrics = DWRITE_TEXT_METRICS::default();
        let mut count = 0;
        let mut lines;
        unsafe {
            let layout = self
                .factory
                .CreateTextLayout(text, &self.fonts[font], width, 65536.)?;
            layout.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK)?;
            layout.GetMetrics(&mut metrics)?;
            lines = vec![DWRITE_LINE_METRICS::default(); metrics.lineCount as usize];
            layout.GetLineMetrics(Some(&mut lines), &mut count)?;
        }
        let mut offset = 0;
        let mut rows = Vec::new();
        for metric in lines.iter().take(count as usize) {
            let end = offset + metric.length as usize;
            let line = String::from_utf16_lossy(&text[offset..end]);
            if !line.trim().is_empty() {
                rows.push(line.trim().to_owned());
            }
            offset = end;
        }
        Ok(rows)
    }

    fn layout(&self, text: &str, width: f32) -> windows::core::Result<Layout> {
        let wide: Vec<_> = text.encode_utf16().collect();
        let mut rows = self.wrap(&wide, width, 0)?;
        let mut font = 0;
        if rows.len() > 2 {
            let small = self.wrap(&wide, width, 1)?;
            if small.len() < rows.len() {
                rows = small;
                font = 1;
            }
        }
        // Balance short CJK couplets without introducing new breaks inside Latin words.
        if rows.len() == 2
            && !text.contains(|c: char| c.is_ascii_alphanumeric())
            && rows[0].chars().count() >= rows[1].chars().count() + 2
        {
            let balanced = self.wrap(&wide, width * 0.78, font)?;
            if balanced.len() == 2 && balanced[1].chars().count() > 1 {
                rows = balanced;
            }
        }
        Ok(Layout {
            text: text.to_owned(),
            width,
            font,
            rows,
        })
    }

    pub(super) fn paint(
        &self,
        ctx: &ID2D1DeviceContext,
        state: &CompactRenderState,
        body: RectF,
        color: D2D1_COLOR_F,
    ) {
        let text = state
            .lyric_line
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(if state.media_title.is_empty() {
                "未在播放"
            } else {
                &state.media_title
            });
        let width = (body.w - 8.).round().min(50.);
        if width < 22. {
            return;
        }
        let mut cache = self.cache.borrow_mut();
        if cache
            .as_ref()
            .is_none_or(|c| c.text != text || c.width != width)
        {
            *cache = self.layout(text, width).ok();
        }
        let Some(layout) = cache.as_ref().filter(|l| !l.rows.is_empty()) else {
            return;
        };
        let pages = layout.rows.len().div_ceil(2);
        let elapsed = (state.anim_time_s - state.label_since).max(0.);
        let (page, age) = if state.lyric_line.is_some() {
            let (position, duration) = state.lyric_timing.unwrap_or((elapsed, 5.));
            lyric_page(position, duration, pages)
        } else if state.media_playing && !state.quiet && pages > 1 {
            ((elapsed / 2.8) as usize % pages, elapsed % 2.8)
        } else {
            (0, elapsed)
        };
        let rows = &layout.rows[page * 2..(page * 2 + 2).min(layout.rows.len())];
        let ease = if state.quiet || !state.media_playing {
            1.
        } else {
            1. - (1. - (age / 0.16).clamp(0., 1.)).powi(3)
        };
        let cx = body.center().x;
        let center = body.y + 56.0 + 2.0 * (1. - ease);
        for (i, row) in rows.iter().enumerate() {
            let y = center + 14. * (i as f32 - (rows.len() - 1) as f32 * 0.5);
            draw_text(
                ctx,
                &self.fonts[layout.font],
                row,
                D2D_RECT_F {
                    left: cx - width * 0.5 - 1.,
                    right: cx + width * 0.5 + 1.,
                    top: y - 9.,
                    bottom: y + 9.,
                },
                D2D1_COLOR_F {
                    a: color.a * (0.42 + 0.58 * ease),
                    ..color
                },
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }
    }
}

// Use the playback clock, so pause, seeking and opening the capsule mid-line stay in sync.
fn lyric_page(position: f32, duration: f32, pages: usize) -> (usize, f32) {
    let interval = duration.max(0.01) / pages as f32;
    let page = ((position / interval) as usize).min(pages - 1);
    (page, position - page as f32 * interval)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::DirectWrite::{DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory};
    #[test]
    fn real_directwrite_breaks_words_without_dropping_the_ends() {
        let factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.unwrap();
        let formats = super::super::TextFormats::new(&factory, "").unwrap();
        let caption = &formats.side_caption;
        for text in [
            "Look what they made me do",
            "Starboy",
            "等待花季烟雨稠",
            "如果有一天我们还会相遇",
            "A🪐梦中",
        ] {
            let l = caption.layout(text, 50.).unwrap();
            assert_eq!(l.rows.concat().replace(' ', ""), text.replace(' ', ""));
            for row in l.rows {
                let wide: Vec<_> = row.encode_utf16().collect();
                let mut m = DWRITE_TEXT_METRICS::default();
                unsafe {
                    factory
                        .CreateTextLayout(&wide, &caption.fonts[l.font], 500., 40.)
                        .unwrap()
                        .GetMetrics(&mut m)
                        .unwrap();
                }
                assert!(m.width <= 52., "{row} {}", m.width);
            }
        }
        let rows = caption
            .layout("Look what they made me do", 50.)
            .unwrap()
            .rows;
        assert_eq!(rows.join(" "), "Look what they made me do");
        assert_eq!(
            caption.layout("再化降水驻守", 50.).unwrap().rows,
            ["再化降", "水驻守"]
        );
        assert_eq!(caption.layout("你好", 50.).unwrap().rows.len(), 1);
    }
    #[test]
    fn paging_follows_the_lyric_even_after_seek() {
        for (pos, page) in [(0., 0), (1.9, 0), (2., 1), (4.1, 2), (9., 2), (0.5, 0)] {
            assert_eq!(lyric_page(pos, 6., 3).0, page);
        }
    }
}
