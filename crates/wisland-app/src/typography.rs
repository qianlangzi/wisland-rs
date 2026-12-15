use wisland_core::theme::Rgba;
use wisland_render::compact::SystemFonts;
use wisland_win32::{IslandWindow, TrayMenuItem, prompt_text};

// Family names are passed to DirectWrite verbatim. Only list installed faces.
const FONTS: &[(&str, &str)] = &[
    ("华文行楷", "行草"),
    ("方正舒体", "手书"),
    ("幼圆", "圆润"),
    ("华文彩云", "空心"),
    ("华文琥珀", "立体"),
    ("Arial Black", "立体数字"),
    ("华文新魏", "碑刻"),
    ("方正姚体", "修长"),
    ("华文隶书", "古典"),
    ("楷体", "楷书"),
    ("华文中宋", "宋体"),
    ("Smiley Sans", "得意黑"),
    ("站酷快乐体", "活泼"),
    ("站酷酷黑", "海报"),
    ("汉仪中黑 197", "现代"),
    ("HONOR Sans CN", "简洁"),
    ("HarmonyOS Sans", "简洁"),
    ("MiSans", "简洁"),
    ("Microsoft YaHei UI", "系统"),
    ("Segoe UI", "系统"),
    ("Ink Free", "手写"),
    ("Segoe Print", "手写"),
    ("Segoe Script", "花体"),
    ("Gabriola", "花体"),
    ("Impact", "厚重"),
    ("Bahnschrift", "工业"),
    ("Cascadia Mono", "等宽"),
];

const COLORS: &[(&str, u32)] = &[
    ("黑色（默认）", 0x000000),
    ("白色", 0xFFFFFF),
    ("石墨灰", 0x424B59),
    ("湖蓝", 0x0078D4),
    ("靛蓝", 0x424DA6),
    ("青绿", 0x008577),
    ("琥珀", 0xDB8700),
    ("珊瑚红", 0xE34D55),
    ("玫红", 0xC52B76),
    ("紫罗兰", 0x8A55D8),
];

pub(super) fn font_label(name: &str) -> String {
    if name.trim().is_empty() {
        return "默认字体".into();
    }
    if SystemFonts::current().is_ok_and(|fonts| !fonts.contains(name.trim())) {
        return format!("{name}（未安装）");
    }
    name.into()
}

fn checked_family(fonts: &SystemFonts, value: &str) -> Result<String, String> {
    let name = value.trim();
    if name.is_empty() || fonts.contains(name) {
        Ok(name.into())
    } else {
        Err("字体未安装，请填写本机字体名称".into())
    }
}

pub(super) fn choose_font(owner: &IslandWindow, current: &str) -> Result<Option<String>, String> {
    let fonts = SystemFonts::current().map_err(|_| "读取系统字体失败")?;
    let mut items = vec![
        TrayMenuItem::Command {
            id: 1,
            label: "默认字体".into(),
        },
        TrayMenuItem::Command {
            id: 2,
            label: "手动填写…".into(),
        },
        TrayMenuItem::Separator,
    ];
    for (index, &(family, style)) in FONTS.iter().enumerate() {
        if fonts.contains(family) {
            items.push(TrayMenuItem::Font {
                id: index as u16 + 3,
                label: format!("{family} · {style}"),
                family: family.into(),
            });
        }
    }
    match owner.choose_menu(&items) {
        Some(1) => Ok(Some(String::new())),
        Some(2) => prompt_text(owner.hwnd(), "本机字体名称，留空恢复默认", current, false)
            .map(|input| checked_family(&fonts, &input))
            .transpose(),
        Some(id) => Ok(Some(FONTS[usize::from(id) - 3].0.into())),
        None => Ok(None),
    }
}

pub(super) fn choose_color(owner: &IslandWindow, current: Rgba) -> Result<Option<Rgba>, String> {
    let mut items = vec![
        TrayMenuItem::Command {
            id: 1,
            label: "自定义颜色…".into(),
        },
        TrayMenuItem::Command {
            id: 2,
            label: "输入色值…".into(),
        },
        TrayMenuItem::Separator,
    ];
    items.extend(COLORS.iter().enumerate().map(|(index, &(name, rgb))| {
        let color = Rgba::rgb(rgb);
        TrayMenuItem::Color {
            id: index as u16 + 3,
            label: format!("{name}  {}", color.to_hex()),
            color,
        }
    }));
    match owner.choose_menu(&items) {
        Some(1) => Ok(owner.choose_color(current)),
        Some(2) => prompt_text(
            owner.hwnd(),
            "字体颜色（#RRGGBB）",
            &current.to_hex(),
            false,
        )
        .map(|value| {
            Rgba::from_hex(&value).ok_or_else(|| "色值无效，请输入六位色值，如 #0078D4".into())
        })
        .transpose(),
        Some(id) => Ok(Some(Rgba::rgb(COLORS[usize::from(id) - 3].1))),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wisland_core::{
        config::Config,
        theme::{DARK, LIGHT},
    };

    #[test]
    fn manual_entry_checks_directwrite_and_allows_reset() {
        let fonts = SystemFonts::current().unwrap();
        assert_eq!(checked_family(&fonts, "  ").unwrap(), "");
        assert_eq!(checked_family(&fonts, " Segoe UI ").unwrap(), "Segoe UI");
        assert!(checked_family(&fonts, "Wisland Missing Font 47821").is_err());
        assert!(checked_family(&fonts, "Segoe UI\0abc").is_err());
        assert!(FONTS.iter().any(|(family, _)| fonts.contains(family)));
    }

    #[test]
    fn font_color_defaults_and_custom_values_reach_the_island() {
        let mut cfg = Config::default();
        assert_eq!(cfg.island().island_palette(&LIGHT).text.to_hex(), "#000000");
        assert_eq!(cfg.island().island_palette(&DARK).text, DARK.text);
        let mut draft = cfg.clone();
        draft.set("island.font_color", serde_json::json!(" #2a81Cf "));
        let edited = cfg.with_edits(&cfg, &draft);
        for theme in [LIGHT, DARK] {
            let p = edited.island().island_palette(&theme);
            assert_eq!(p.text.to_hex(), "#2A81CF");
            assert_eq!(p.up, theme.up);
            assert_eq!(p.down, theme.down);
        }
        for invalid in ["#GG8811", "#123", "00000000", "+23456", "蓝色"] {
            assert!(Rgba::from_hex(invalid).is_none());
            cfg.set("island.font_color", serde_json::json!(invalid));
            assert_eq!(cfg.island().font_color, Rgba::rgb(0));
        }
    }
}
