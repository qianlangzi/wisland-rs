use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
};
use wisland_core::shape::RectF;
use wisland_core::theme::Palette;

use crate::compact::{TextFormats, d2d_color};
use crate::pages::fill_circle;
use crate::pages::primitives::stroke_rr;

use super::{ExpandedHitZones, ExpandedRenderState, contains, draw_text_aligned, fill_rounded};

pub const ONBOARDING_STEPS: usize = 3;

const SLIDES: [(&str, &str, &str); ONBOARDING_STEPS] = [
    (
        "欢迎使用 Wisland 灵动岛",
        "收起态在胶囊上轻滚鼠标滚轮，即可在「时间天气 · 小形象 · 音乐歌词 · 系统监控」间切换；悬停或单击展开完整面板。",
        "提示：拖动灵动岛可吸附到屏幕任意四条边。",
    ),
    (
        "全局快捷键与免费多引擎速译",
        "在任意应用里按 Ctrl+Alt+I 展开/收起，按 Ctrl+Alt+J 免 Key 极速翻译剪贴板（支持 130+ 语种与词典音标），按 Ctrl+Alt+V 呼出剪贴板历史。",
        "提示：翻译页与知识页均支持岛内直接打字，无弹窗打扰。",
    ),
    (
        "拖拽收集与系统托管",
        "将文字、截图或文档拖入灵动岛即可归档到知识库，点击知识卡片直达 Obsidian 笔记；右键系统托盘可一键开启「开机自启」「检查更新」与「导出诊断日志」。",
        "提示：随时可在「设置 → 配置文件与重置」重新查看本引导。",
    ),
];

fn card_rect(content: RectF) -> RectF {
    let w = (content.w - 16.0).min(580.0).max(240.0);
    let h = (content.h - 12.0).clamp(168.0, 210.0);
    RectF {
        x: content.x + (content.w - w) * 0.5,
        y: content.y + (content.h - h) * 0.5,
        w,
        h,
    }
}

pub(super) fn layout_onboarding(content: RectF, zones: &mut ExpandedHitZones) {
    let card = card_rect(content);
    let btn_y = card.y + card.h - 42.0;
    let next_r = RectF {
        x: card.x + card.w - 102.0,
        y: btn_y,
        w: 84.0,
        h: 28.0,
    };
    let skip_r = RectF {
        x: next_r.x - 74.0,
        y: btn_y,
        w: 64.0,
        h: 28.0,
    };
    zones.onboarding_next_btn = Some(next_r);
    zones.onboarding_skip_btn = Some(skip_r);
}

pub(super) fn paint_onboarding(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    content: RectF,
    zones: &ExpandedHitZones,
    palette: &Palette,
    state: &ExpandedRenderState,
    step: u8,
    alpha: f32,
) {
    let idx = (step as usize).min(ONBOARDING_STEPS - 1);
    let (title, body, tip) = SLIDES[idx];
    let card = card_rect(content);
    let text1 = d2d_color(palette.text, alpha);
    let text2 = d2d_color(palette.text, palette.t2 * alpha);
    let text3 = d2d_color(palette.text, palette.t3 * alpha);

    fill_rounded(ctx, card, 16.0, d2d_color(palette.card, 0.94 * alpha));
    stroke_rr(ctx, card, 16.0, d2d_color(palette.rim1, 0.45 * alpha), 1.0);

    // Top step tag
    draw_text_aligned(
        ctx,
        &formats.label_sm,
        &format!("新手引导 · {} / {}", idx + 1, ONBOARDING_STEPS),
        RectF {
            x: card.x + 20.0,
            y: card.y + 14.0,
            w: card.w - 40.0,
            h: 16.0,
        },
        text3,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );

    // Title
    draw_text_aligned(
        ctx,
        &formats.title_sm,
        title,
        RectF {
            x: card.x + 20.0,
            y: card.y + 34.0,
            w: card.w - 40.0,
            h: 26.0,
        },
        text1,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );

    // Body copy
    draw_text_aligned(
        ctx,
        &formats.body_medium,
        body,
        RectF {
            x: card.x + 20.0,
            y: card.y + 64.0,
            w: card.w - 40.0,
            h: 52.0,
        },
        text2,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );

    // Subtle tip
    draw_text_aligned(
        ctx,
        &formats.label_sm,
        tip,
        RectF {
            x: card.x + 20.0,
            y: card.y + 118.0,
            w: card.w - 40.0,
            h: 18.0,
        },
        text3,
        DWRITE_TEXT_ALIGNMENT_LEADING,
    );

    // Progress dots on bottom-left
    let dot_y = card.y + card.h - 28.0;
    for i in 0..ONBOARDING_STEPS {
        let dot_x = card.x + 26.0 + (i as f32) * 14.0;
        let active = i == idx;
        fill_circle(
            ctx,
            dot_x,
            dot_y,
            if active { 3.8 } else { 2.8 },
            d2d_color(palette.text, (if active { 0.90 } else { 0.28 }) * alpha),
        );
    }

    // Glass pill buttons: Skip & Next / Start
    if let Some(skip_r) = zones.onboarding_skip_btn {
        let hov = state.hover_pos.is_some_and(|p| contains(skip_r, p));
        if hov {
            fill_rounded(ctx, skip_r, 14.0, d2d_color(palette.hover, 0.85 * alpha));
        }
        draw_text_aligned(
            ctx,
            &formats.body_sub,
            "跳过",
            skip_r,
            if hov { text1 } else { text3 },
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }
    if let Some(next_r) = zones.onboarding_next_btn {
        let hov = state.hover_pos.is_some_and(|p| contains(next_r, p));
        fill_rounded(
            ctx,
            next_r,
            14.0,
            d2d_color(if hov { palette.hover } else { palette.track }, alpha),
        );
        stroke_rr(
            ctx,
            next_r,
            14.0,
            d2d_color(palette.text, (if hov { 0.30 } else { 0.18 }) * alpha),
            1.0,
        );
        draw_text_aligned(
            ctx,
            &formats.body_sub,
            if idx + 1 >= ONBOARDING_STEPS {
                "开始使用"
            } else {
                "下一步"
            },
            next_r,
            text1,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        );
    }
}
