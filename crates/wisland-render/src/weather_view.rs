use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    IDWriteTextFormat,
};
use wisland_core::{
    shape::{PointF, RectF},
    theme::{Glyphs, Palette, Rgba},
};

use crate::{
    compact::{TextFormats, d2d_color},
    expanded::ExpandedRenderState,
    pages_m4::{draw_txt, fill_circle, fill_rr, fill_rr_linear_grad},
};

pub fn temperature(value: f64) -> String {
    format!("{}°", value.round_ties_even() as i32)
}

#[test]
fn temperature_rounds_without_negative_zero() {
    for value in [-0.5, -0.3, 0., 0.3] {
        assert_eq!(temperature(value), "0°");
    }
    assert_eq!(temperature(-0.6), "-1°");
}

#[derive(Clone, Debug)]
pub struct WeatherHourView {
    pub hour: String,
    pub glyph: char,
    pub temp: String,
    pub precipitation: Option<u8>,
}

#[derive(Clone, Debug)]
pub struct WeatherDayView {
    pub label: String,
    pub glyph: char,
    pub min: f64,
    pub max: f64,
}

#[derive(Clone, Debug, Default)]
pub struct WeatherCityView {
    pub name: String,
    pub temperature: String,
    pub glyph: char,
}

#[derive(Clone, Debug, Default)]
pub struct WeatherPageView {
    pub temp_text: String,
    pub condition: String,
    pub glyph: char,
    pub location_summary: String,
    pub facts: Vec<(&'static str, String)>,
    pub hourly: Vec<WeatherHourView>,
    pub daily: Vec<WeatherDayView>,
    pub error: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WeatherAction {
    City(usize),
    Add,
    More,
    Refresh,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct WeatherHeader {
    pub chips: Vec<(usize, RectF)>,
    pub add: RectF,
    pub more: Option<RectF>,
    pub refresh: RectF,
}

impl WeatherHeader {
    pub fn hit(&self, pt: PointF) -> Option<WeatherAction> {
        let hit = |r: RectF| (r.x..r.x + r.w).contains(&pt.x) && (r.y..r.y + r.h).contains(&pt.y);
        self.chips
            .iter()
            .find(|(_, r)| hit(*r))
            .map(|(i, _)| WeatherAction::City(*i))
            .or_else(|| hit(self.add).then_some(WeatherAction::Add))
            .or_else(|| self.more.is_some_and(hit).then_some(WeatherAction::More))
            .or_else(|| hit(self.refresh).then_some(WeatherAction::Refresh))
    }
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> RectF {
    RectF { x, y, w, h }
}

pub(crate) fn weather_header(
    content: RectF,
    cities: &[WeatherCityView],
    selected: usize,
) -> WeatherHeader {
    let right = content.x + content.w;
    let mut x = content.x;
    let y = content.y;
    let widths: Vec<f32> = cities
        .iter()
        .map(|city| {
            let name: f32 = city
                .name
                .chars()
                .map(|ch| if ch.is_ascii() { 7.0 } else { 12.5 })
                .sum();
            let temp = if city.temperature.is_empty() {
                3
            } else {
                city.temperature.chars().count()
            };
            (name + temp as f32 * 6.5 + 46.0).clamp(74.0, 205.0)
        })
        .collect();
    let total: f32 = widths.iter().map(|w| w + 4.0).sum();
    let overflow = total + 68.0 > content.w;
    let room = right - if overflow { 108.0 } else { 68.0 };
    let mut chips = Vec::new();
    for (i, &w) in widths.iter().enumerate() {
        let pinned_to_row =
            i < selected && selected < widths.len() && x + w + 4.0 + widths[selected] > room;
        if i != 0 && (x + w > room || pinned_to_row && i != selected) {
            continue;
        }
        let width = w.min((room - x).max(1.0));
        chips.push((i, rect(x, y, width, 30.0)));
        x += width + 4.0;
    }
    let more = (chips.len() < cities.len()).then_some(rect(x, y + 1.0, 36.0, 28.0));
    if more.is_some() {
        x += 40.0;
    }
    WeatherHeader {
        chips,
        more,
        add: rect(x + 2.0, y + 1.0, 28.0, 28.0),
        refresh: rect(right - 28.0, y + 1.0, 28.0, 28.0),
    }
}

fn symbol_font(formats: &TextFormats, glyph: char, size: usize) -> &IDWriteTextFormat {
    if glyph == '\u{e708}' {
        [
            &formats.icon_sm,
            &formats.icon_md,
            &formats.icon_lg,
            &formats.icon_hero,
        ][size]
    } else {
        [
            &formats.weather_sm,
            &formats.weather_md,
            &formats.weather_lg,
            &formats.weather_hero,
        ][size]
    }
}

pub(crate) fn paint_weather_page(
    ctx: &ID2D1DeviceContext,
    f: &TextFormats,
    content: RectF,
    palette: &Palette,
    state: &ExpandedRenderState,
    alpha: f32,
) {
    let text1 = d2d_color(palette.text, alpha);
    let text2 = d2d_color(palette.text, palette.t2 * alpha);
    let text3 = d2d_color(palette.text, palette.t3 * alpha);
    let weather = &state.m4.weather;
    let symbols = |glyph: char, r: RectF, size| {
        if glyph != '\0' {
            draw_txt(
                ctx,
                symbol_font(f, glyph, size),
                &glyph.to_string(),
                r,
                d2d_color(palette.text, 0.9 * alpha),
                DWRITE_TEXT_ALIGNMENT_CENTER,
            );
        }
    };
    let leading = |format: &IDWriteTextFormat, label: &str, r, fg| {
        draw_txt(ctx, format, label, r, fg, DWRITE_TEXT_ALIGNMENT_LEADING)
    };
    let centered = |format: &IDWriteTextFormat, label: &str, r, fg| {
        draw_txt(ctx, format, label, r, fg, DWRITE_TEXT_ALIGNMENT_CENTER)
    };
    let cities = &state.m4.weather_cities;
    let header = weather_header(content, cities, state.m4.weather_selected);
    for &(index, area) in &header.chips {
        let city = &cities[index];
        let chip = rect(area.x + 1.0, area.y + 1.0, area.w - 2.0, area.h - 2.0);
        let active = index == state.m4.weather_selected;
        if active {
            fill_rr(ctx, chip, chip.h * 0.5, d2d_color(palette.pill, alpha));
        } else if state.m4.weather_hover == Some(WeatherAction::City(index)) {
            fill_rr(ctx, chip, chip.h * 0.5, d2d_color(palette.hover, alpha));
        }
        symbols(city.glyph, rect(chip.x + 8.0, chip.y, 18.0, chip.h), 0);
        let temp = if city.temperature.is_empty() {
            "--°"
        } else {
            city.temperature.as_str()
        };
        let width = temp.chars().count() as f32 * 7.0 + 2.0;
        let fg = if active {
            d2d_color(palette.pill_fg.unwrap_or(palette.text), alpha)
        } else {
            text1
        };
        leading(
            &f.nav_bold,
            &city.name,
            rect(
                chip.x + 30.0,
                chip.y,
                (chip.w - width - 39.0).max(2.0),
                chip.h,
            ),
            fg,
        );
        leading(
            &f.weather_number,
            temp,
            rect(chip.x + chip.w - width - 6.0, chip.y, width, chip.h),
            text2,
        );
        if index == 0 {
            fill_circle(
                ctx,
                chip.x + chip.w - 6.0,
                chip.y + 6.0,
                2.5,
                d2d_color(palette.on, alpha),
            );
        }
    }
    for (action, area, glyph) in [
        (WeatherAction::Add, header.add, Glyphs::ADD),
        (WeatherAction::Refresh, header.refresh, Glyphs::REFRESH),
    ] {
        if state.m4.weather_hover == Some(action) {
            fill_rr(ctx, area, 14.0, d2d_color(palette.hover, alpha));
        }
        centered(&f.icon_sm, &glyph.to_string(), area, text1);
    }
    if let Some(area) = header.more {
        if state.m4.weather_hover == Some(WeatherAction::More) {
            fill_rr(ctx, area, 14.0, d2d_color(palette.hover, alpha));
        }
        centered(
            &f.body_sub,
            &format!("+{}", cities.len() - header.chips.len()),
            area,
            text2,
        );
    }
    if !state.m4.weather_status.is_empty() {
        let left = header.add.x + header.add.w + 8.0;
        draw_txt(
            ctx,
            &f.body_sub,
            &state.m4.weather_status,
            rect(
                left,
                header.refresh.y,
                (header.refresh.x - left - 6.0).max(1.0),
                28.0,
            ),
            text3,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
        );
    }
    if weather.temp_text.is_empty() {
        let message = if weather.error.is_empty() {
            "正在同步天气…"
        } else {
            &weather.error
        };
        centered(
            &f.body_medium,
            message,
            rect(
                content.x,
                content.y + 42.0,
                content.w,
                (content.h - 42.0).max(30.0),
            ),
            text2,
        );
        return;
    }

    let detail_y = content.y + 38.0;
    let hour_y = content.y + content.h - 78.0;
    let fact_y = hour_y - 50.0;
    let daily_w = 250.0_f32.min(content.w * 0.48);
    let left_w = (content.w - daily_w - 16.0).max(60.0);
    symbols(weather.glyph, rect(content.x, detail_y, 52.0, 56.0), 3);
    leading(
        &f.temp_hero,
        &weather.temp_text,
        rect(content.x + 59.0, detail_y, (left_w - 59.0).max(20.0), 56.0),
        text1,
    );
    leading(
        &f.weather_description,
        &weather.condition,
        rect(content.x, detail_y + 56.0, left_w, 24.0),
        text1,
    );
    leading(
        &f.weather_number,
        &weather.location_summary,
        rect(content.x, detail_y + 80.0, left_w, 20.0),
        text2,
    );

    let daily_x = content.x + content.w - daily_w;
    let day_area = (fact_y - 6.0 - detail_y).max(0.0);
    if weather.daily.is_empty() {
        centered(
            &f.body_sub,
            "暂无五日预报",
            rect(daily_x, detail_y, daily_w, day_area),
            text3,
        );
    } else if let Some((lo, hi)) = forecast_extent(&weather.daily) {
        let row_h = day_area / weather.daily.len() as f32;
        for (index, day) in weather.daily.iter().enumerate() {
            let y = detail_y + index as f32 * row_h;
            leading(
                &f.body_medium,
                &day.label,
                rect(daily_x, y, 44.0, row_h),
                text1,
            );
            symbols(day.glyph, rect(daily_x + 43.0, y, 26.0, row_h), 1);
            let number = |temp, area, fg| {
                draw_txt(
                    ctx,
                    &f.weather_number,
                    &temperature(temp),
                    area,
                    fg,
                    DWRITE_TEXT_ALIGNMENT_TRAILING,
                )
            };
            number(day.min, rect(daily_x + 74.0, y, 30.0, row_h), text2);
            number(
                day.max,
                rect(daily_x + daily_w - 32.0, y, 32.0, row_h),
                text1,
            );
            let x = daily_x + 112.0;
            let w = (daily_w - 152.0).max(1.0);
            let y = y + row_h / 2.0 - 2.5;
            fill_rr(
                ctx,
                rect(x, y, w, 5.0),
                2.5,
                d2d_color(palette.track, alpha),
            );
            let (offset, length) = range_bar(day.min, day.max, lo, hi, w);
            fill_rr_linear_grad(
                f,
                ctx,
                rect(x + offset, y, length, 5.0),
                2.5,
                x,
                x + w,
                d2d_color(Rgba::rgb(0x5ac8fa), alpha),
                d2d_color(Rgba::rgb(0xff9f0a), alpha),
            );
        }
    }

    let col = content.w / 4.0;
    for (index, (name, value)) in weather.facts.iter().take(8).enumerate() {
        let x = content.x + (index % 4) as f32 * col;
        let y = fact_y + (index / 4) as f32 * 22.0;
        let label_w = 44.0_f32.min(col * 0.43);
        leading(&f.weather_label, name, rect(x, y, label_w, 22.0), text3);
        leading(
            &f.weather_number,
            value,
            rect(x + label_w, y, col - label_w - 2.0, 22.0),
            text1,
        );
    }
    if weather.hourly.is_empty() {
        centered(
            &f.body_sub,
            "暂无逐时预报",
            rect(content.x, hour_y, content.w, 78.0),
            text3,
        );
    } else {
        let col = content.w / weather.hourly.len() as f32;
        for (index, hour) in weather.hourly.iter().enumerate() {
            let x = content.x + index as f32 * col;
            centered(
                &f.weather_label,
                &hour.hour,
                rect(x, hour_y, col, 16.0),
                text3,
            );
            symbols(hour.glyph, rect(x, hour_y + 18.0, col, 28.0), 2);
            centered(
                &f.nav_bold,
                &hour.temp,
                rect(x, hour_y + 46.0, col, 16.0),
                text1,
            );
            if let Some(percent) = hour.precipitation.filter(|&value| value >= 20) {
                centered(
                    &f.label_sm,
                    &format!("{percent}%"),
                    rect(x, hour_y + 62.0, col, 14.0),
                    d2d_color(Rgba::rgb(0x4f9cff), alpha),
                );
            }
        }
    }
}

fn forecast_extent(days: &[WeatherDayView]) -> Option<(f64, f64)> {
    let first = days.first()?;
    Some(days.iter().fold((first.min, first.max), |(min, max), day| {
        (min.min(day.min), max.max(day.max))
    }))
}

fn range_bar(min: f64, max: f64, low: f64, high: f64, width: f32) -> (f32, f32) {
    let span = (high - low).max(0.000_001);
    let offset = (((min - low) / span).clamp(0.0, 1.0) as f32 * width).min((width - 5.0).max(0.0));
    let end = ((max - low) / span).clamp(0.0, 1.0) as f32 * width;
    (
        offset,
        (end - offset).max(width.min(5.0)).min(width - offset),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn header_tracks_visible_cities_add_refresh_and_overflow() {
        let cities: Vec<_> = (0..12)
            .map(|_| WeatherCityView {
                name: "石家庄".into(),
                temperature: "-1°".into(),
                glyph: '☁',
            })
            .collect();
        let header = weather_header(rect(12.0, 54.0, 616.0, 318.0), &cities, 10);
        assert_eq!(header.hit(header.add.center()), Some(WeatherAction::Add));
        assert_eq!(
            header.hit(header.refresh.center()),
            Some(WeatherAction::Refresh)
        );
        assert!(header.chips.iter().any(|(i, _)| *i == 10));
        assert!(header.more.is_some());
        assert!(header.add.x + header.add.w <= header.refresh.x);
    }

    #[test]
    fn temperature_bars_use_the_same_provider_scale() {
        let (a, aw) = range_bar(-4.0, 1.0, -4.0, 2.0, 98.0);
        let (b, bw) = range_bar(-3.0, 2.0, -4.0, 2.0, 98.0);
        assert_eq!(a, 0.0);
        assert!((aw - 81.66667).abs() < 0.001);
        assert!(b > a && (b + bw - 98.0).abs() < 0.001);
        assert_eq!(range_bar(0.0, 0.0, 0.0, 0.0, 98.0), (0.0, 5.0));
    }
}
