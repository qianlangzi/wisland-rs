//! Example Wisland feature plugin: Daily Hydration & Break Check-in (`habit`).
//!
//! Demonstrates how to build a complete, animated, interactive Wisland tab
//! depending **only** on `wisland-sdk` — zero Direct2D, zero Win32, zero
//! modifications to Wisland's core island body.

use wisland_sdk::prelude::*;

const MIN_GOAL: u32 = 4;
const MAX_GOAL: u32 = 16;
const REMIND_INTERVAL_SECS: f64 = 60.0 * 60.0;

/// Daily hydration & stretch check-in plugin.
pub struct HabitPlugin {
    water_cups: u32,
    stretch_count: u32,
    daily_goal: u32,
    hourly_remind: bool,
    last_remind_secs: f64,
    progress_anim: AnimatedValue,
}

impl Default for HabitPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl HabitPlugin {
    pub fn new() -> Self {
        Self {
            water_cups: 0,
            stretch_count: 0,
            daily_goal: 8,
            hourly_remind: false,
            last_remind_secs: 0.0,
            progress_anim: AnimatedValue::gentle(0.0),
        }
    }

    fn target_progress(&self) -> f32 {
        (self.water_cups as f32 / self.daily_goal.max(1) as f32).clamp(0.0, 1.0)
    }

    fn persist(&self, ctx: &mut PluginContext<'_>) {
        ctx.save_config(serde_json::json!({
            "water_cups": self.water_cups,
            "stretch_count": self.stretch_count,
            "daily_goal": self.daily_goal,
            "hourly_remind": self.hourly_remind,
        }));
    }
}

impl IslandPlugin for HabitPlugin {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: "habit",
            name: "打卡",
            glyph: '\u{E73A}', // Segoe Fluent Icons: CheckMark / Heart-style badge
            preferred_height: 248.0,
            description: "示例插件：饮水与站立打卡，复用 Wisland 弹簧动效、卡片组件与横幅通知",
            version: "0.1.0",
            author: "Wisland",
        }
    }

    fn init(&mut self, ctx: &mut PluginContext<'_>) {
        if let Some(obj) = ctx.config.as_object() {
            if let Some(v) = obj.get("water_cups").and_then(|v| v.as_u64()) {
                self.water_cups = v.min(99) as u32;
            }
            if let Some(v) = obj.get("stretch_count").and_then(|v| v.as_u64()) {
                self.stretch_count = v.min(99) as u32;
            }
            if let Some(v) = obj.get("daily_goal").and_then(|v| v.as_u64()) {
                self.daily_goal = (v as u32).clamp(MIN_GOAL, MAX_GOAL);
            }
            if let Some(v) = obj.get("hourly_remind").and_then(|v| v.as_bool()) {
                self.hourly_remind = v;
            }
        }
        self.last_remind_secs = ctx.now_secs;
        self.progress_anim.snap(self.target_progress());
    }

    fn tick(&mut self, ctx: &mut PluginContext<'_>) -> bool {
        let mut changed = false;

        if self.hourly_remind && ctx.now_secs - self.last_remind_secs >= REMIND_INTERVAL_SECS {
            self.last_remind_secs = ctx.now_secs;
            ctx.notify_banner("喝口水活动一下", "已经专注一小时了，起身拉伸一下吧", 5000);
            ctx.desktop_popup("Wisland 打卡提醒", "已经专注一小时了，记得喝水并活动肩颈。");
        }

        // Only step spring when moving; returns false at rest so idle cost is zero.
        if self.progress_anim.step(ctx.dt) {
            changed = true;
        }
        changed
    }

    fn on_event(&mut self, event: PluginEvent, ctx: &mut PluginContext<'_>) -> bool {
        match event {
            PluginEvent::Click { id } => match id.as_str() {
                "add_water" => {
                    self.water_cups = self.water_cups.saturating_add(1).min(99);
                    self.progress_anim.set_target(self.target_progress());
                    self.persist(ctx);
                    if self.water_cups == self.daily_goal {
                        ctx.notify_banner(
                            "今日饮水达标！",
                            format!("已完成 {}/{} 杯，继续保持", self.water_cups, self.daily_goal),
                            4000,
                        );
                    }
                    true
                }
                "add_stretch" => {
                    self.stretch_count = self.stretch_count.saturating_add(1).min(99);
                    self.persist(ctx);
                    true
                }
                "reset" => {
                    self.water_cups = 0;
                    self.stretch_count = 0;
                    self.progress_anim.set_target(0.0);
                    self.persist(ctx);
                    true
                }
                "copy_summary" => {
                    let summary = format!(
                        "今日打卡：喝水 {}/{} 杯，起身拉伸 {} 次",
                        self.water_cups, self.daily_goal, self.stretch_count
                    );
                    ctx.copy_to_clipboard(summary);
                    ctx.notify_banner("已复制今日打卡", "可直接粘贴到日报或聊天中", 2500);
                    false
                }
                "toggle_remind" => {
                    self.hourly_remind = !self.hourly_remind;
                    self.last_remind_secs = ctx.now_secs;
                    self.persist(ctx);
                    true
                }
                _ => false,
            },
            PluginEvent::SliderChange { id, value } if id == "goal_slider" => {
                let next = MIN_GOAL + ((MAX_GOAL - MIN_GOAL) as f32 * value).round() as u32;
                let next = next.clamp(MIN_GOAL, MAX_GOAL);
                if next != self.daily_goal {
                    self.daily_goal = next;
                    self.progress_anim.set_target(self.target_progress());
                    self.persist(ctx);
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    fn view(&self) -> PluginView {
        let pct = (self.target_progress() * 100.0).round() as u32;
        let done = self.water_cups >= self.daily_goal;
        let slider_ratio =
            (self.daily_goal - MIN_GOAL) as f32 / (MAX_GOAL - MIN_GOAL) as f32;

        let summary_card = UiNode::titled_card(
            "今日健康打卡",
            Some(format!(
                "喝水 {}/{} 杯 ({pct}%) · 起身拉伸 {} 次",
                self.water_cups, self.daily_goal, self.stretch_count
            )),
            UiNode::column(
                10.0,
                vec![
                    UiNode::progress(
                        self.progress_anim.value(),
                        if done { UiTone::Success } else { UiTone::Accent },
                    ),
                    UiNode::row(
                        8.0,
                        vec![
                            UiNode::accent_button("add_water", "+1 喝水"),
                            UiNode::button("add_stretch", "+1 拉伸"),
                            UiNode::button("copy_summary", "复制总结"),
                            UiNode::button("reset", "重置"),
                        ],
                    ),
                ],
            ),
        );

        let settings_card = UiNode::card(UiNode::column(
            6.0,
            vec![
                UiNode::slider(
                    "goal_slider",
                    "每日饮水目标",
                    slider_ratio,
                    format!("{} 杯", self.daily_goal),
                ),
                UiNode::toggle("toggle_remind", "每小时横幅提醒喝水与拉伸", self.hourly_remind),
            ],
        ));

        PluginView::new(UiNode::column(10.0, vec![summary_card, settings_card]))
            .with_height(248.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn habit_plugin_updates_progress_and_emits_banner_on_goal() {
        let mut plugin = HabitPlugin::new();
        let cfg = serde_json::json!({ "daily_goal": 4, "water_cups": 3 });
        let mut init_ctx = PluginContext::new(0.0, 0.0, false, &cfg);
        plugin.init(&mut init_ctx);
        assert_eq!(plugin.daily_goal, 4);
        assert_eq!(plugin.water_cups, 3);

        let mut click_ctx = PluginContext::new(1.0, 0.016, true, &cfg);
        assert!(plugin.on_event(
            PluginEvent::Click {
                id: "add_water".into()
            },
            &mut click_ctx
        ));
        let effects = click_ctx.take_effects();
        assert!(effects
            .iter()
            .any(|e| matches!(e, PluginEffect::SaveConfig(_))));
        assert!(effects
            .iter()
            .any(|e| matches!(e, PluginEffect::NotifyBanner { .. })));

        // Spring should step and settle smoothly to 1.0.
        let mut settled = false;
        for i in 0..240 {
            let mut tick_ctx = PluginContext::new(1.0 + i as f64 * 0.016, 0.016, true, &cfg);
            if !plugin.tick(&mut tick_ctx) {
                settled = true;
                break;
            }
        }
        assert!(settled);
        assert!((plugin.progress_anim.value() - 1.0).abs() < 0.01);
    }
}
