pub mod controls;
pub mod messages;
pub mod primitives;
pub mod stocks;

use crate::weather_view::{WeatherAction, WeatherCityView, WeatherPageView};

pub use controls::{ControlAction, ControlsLayout, paint_controls_page};
pub(crate) use messages::message_actions;
pub use messages::{MessageHistoryRow, paint_messages_page};
pub(crate) use primitives::{draw_txt, fill_circle, fill_rr, fill_rr_linear_grad};
pub use stocks::{
    FundWatchView, StockRowView, StocksAction, StocksLayout, paint_stocks_page, stock_market_key,
};

#[derive(Clone, Debug, Default)]
pub struct M4PagesData {
    pub investments: stocks::Investments,
    pub msg_counts: Vec<(String, String, usize)>,
    pub msg_history: Vec<MessageHistoryRow>,
    pub stock_subtab: usize,
    pub stock_subtab_anim: f32,
    pub stock_subtab_velocity: f32,
    pub stock_subtab_slide: f32,
    pub stock_market: usize,
    /// First watchlist row, retaining fractional wheel input between events.
    pub watchlist_scroll: f32,
    pub stock_market_anim: f32,
    pub research_sec_anim: f32,
    pub clash_mode_anim: f32,
    pub stock_market_status: [String; 3],
    pub stock_selected: Option<String>,
    pub stock_minute_points: Vec<f32>,
    pub stock_minute_loading: bool,
    pub stock_status: String,
    pub stocks: Vec<StockRowView>,
    pub fund_watch: FundWatchView,
    pub simulation_lines: Vec<String>,
    pub research_running: bool,
    pub research_stage: String,
    pub research_progress: u8,
    pub research_symbol: String,
    pub research_date: String,
    pub research_rating: String,
    pub research_rating_cn: String,
    pub research_summary: Vec<String>,
    pub research_risk: String,
    pub research_cached: bool,
    pub research_error: String,
    pub research_sections: Vec<(String, String)>,
    pub research_active_section: usize,
    pub weather: WeatherPageView,
    pub weather_cities: Vec<WeatherCityView>,
    pub weather_selected: usize,
    pub weather_hover: Option<WeatherAction>,
    pub weather_status: String,
    pub volume_muted: bool,
    pub brightness_pct: Option<u32>,
    pub wifi_on: bool,
    pub wifi_available: bool,
    pub bt_on: bool,
    pub bt_available: bool,
    pub clash_ok: bool,
    pub clash_mode: String,
    pub clash_tun: bool,
    pub clash_sysproxy: bool,
    pub clash_speed: String,
    pub clash_node: String,
    pub clash_sub_used: u64,
    pub clash_sub_total: u64,
    pub sys_cpu_pct: u8,
    pub sys_ram_pct: u8,
    pub sys_ram_text: String,
    pub sys_down_text: String,
    pub sys_up_text: String,
    pub download_name: String,
    pub download_meta: String,
}
