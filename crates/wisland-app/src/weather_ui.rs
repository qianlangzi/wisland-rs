use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::mpsc;
use wisland_core::config::Config;
use wisland_render::{
    CompactRenderState, ExpandedRenderState, WeatherCityView, WeatherDayView, WeatherHourView,
    WeatherPageView, format_temperature as temperature,
};
use wisland_services::weather::{
    FORECAST_FIELDS, WeatherForecast, WeatherIcon, WeatherReport, local_time, parse_openweather,
};
use wisland_win32::{IslandWindow, prompt_text};

use crate::{AsyncMsg, settings_input::choose};

const WEATHER_USER_AGENT: &str = concat!("Wisland/", env!("CARGO_PKG_VERSION"));
const WEATHER_CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const WEATHER_REQUEST_TIMEOUT: Duration = Duration::from_secs(18);
const WEATHER_RETRY_DELAYS_MS: [u64; 1] = [500];
const WEATHER_FAIL_RETRY_SECS: u64 = 60;

fn geocode_cache() -> &'static Mutex<HashMap<String, (f64, f64)>> {
    static CACHE: OnceLock<Mutex<HashMap<String, (f64, f64)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cache_key(name: &str) -> String {
    name.trim().to_lowercase()
}

pub fn primary(config: &Config) -> Value {
    if let Some(city) = config
        .get("weather.pinned_city")
        .filter(|city| city_name(city).is_some())
    {
        return city.clone();
    }
    if let Some(city) = config
        .get("weather.ip_city")
        .filter(|city| city_name(city).is_some())
    {
        return city.clone();
    }
    json!({
        "name":config.get_str("weather.city").filter(|name| !name.trim().is_empty()).unwrap_or("上海"),
        "lat":config.get("weather.lat"), "lon":config.get("weather.lon"),
    })
}

pub fn city_name(city: &Value) -> Option<&str> {
    city["name"]
        .as_str()
        .map(str::trim)
        .filter(|name| !name.is_empty())
}

pub fn coordinates(city: &Value) -> Option<(f64, f64)> {
    fn number(value: &Value) -> Option<f64> {
        value.as_f64().or_else(|| value.as_str()?.parse().ok())
    }
    let lat = number(&city["lat"])?;
    let lon = number(&city["lon"])?;
    ((-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon)).then_some((lat, lon))
}

pub fn saved(config: &Config) -> Vec<Value> {
    config
        .get("weather.cities")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|city| city_name(city).is_some())
        .cloned()
        .collect()
}

pub fn same_city(left: &Value, right: &Value) -> bool {
    match (
        city_name(left),
        city_name(right),
        coordinates(left),
        coordinates(right),
    ) {
        (Some(a), Some(b), Some(p), Some(q)) => a.eq_ignore_ascii_case(b) && p == q,
        (Some(a), Some(b), _, _) => a.eq_ignore_ascii_case(b),
        _ => false,
    }
}

pub fn cities(config: &Config) -> Vec<Value> {
    let mut result = vec![primary(config)];
    for candidate in config
        .get("weather.ip_city")
        .cloned()
        .into_iter()
        .chain(saved(config))
    {
        if city_name(&candidate).is_some() && !result.iter().any(|city| same_city(&candidate, city))
        {
            result.push(candidate);
        }
    }
    result
}

pub fn choose_city(owner: &IslandWindow, config: &Config) -> Option<Value> {
    let cities = cities(config);
    let labels: Vec<_> = cities
        .iter()
        .enumerate()
        .map(|(index, city)| {
            let name = city_name(city).unwrap_or_default();
            if index == 0 {
                format!("{name}（收起态）")
            } else {
                name.into()
            }
        })
        .collect();
    choose(owner, &labels).map(|index| cities[index].clone())
}

pub fn choose_pin(owner: &IslandWindow, config: &mut Config) {
    let cities = cities(config);
    let mut labels = vec!["取消绑定，跟随默认城市".into()];
    labels.extend(cities.iter().filter_map(city_name).map(str::to_owned));
    if let Some(index) = choose(owner, &labels) {
        config.set(
            "weather.pinned_city",
            index
                .checked_sub(1)
                .map_or(Value::Null, |index| cities[index].clone()),
        );
    }
}

pub fn edit_cities(owner: &IslandWindow, config: &mut Config) -> Result<(), String> {
    while edit_city(owner, config)? {}
    Ok(())
}

fn edit_city(owner: &IslandWindow, config: &mut Config) -> Result<bool, String> {
    let items = saved(config);
    let mut labels = vec!["添加城市".into(), "完成".into()];
    labels.extend(items.iter().filter_map(city_name).map(str::to_owned));
    let Some(index) = choose(owner, &labels) else {
        return Ok(false);
    };
    if index == 1 {
        return Ok(false);
    }
    let selected = index.checked_sub(2);
    if let Some(index) = selected {
        match choose(owner, &["编辑城市".into(), "移除城市".into()]) {
            Some(1) => {
                save_city(config, Some(index), None)?;
                return Ok(true);
            }
            Some(0) => {}
            _ => return Ok(true),
        }
    }
    let mut city = selected.map_or_else(|| json!({}), |index| items[index].clone());
    let caption = if selected.is_some() {
        "编辑城市名"
    } else {
        "添加城市，例如 杭州"
    };
    let Some(name) = prompt_text(
        owner.hwnd(),
        caption,
        city_name(&city).unwrap_or_default(),
        false,
    ) else {
        return Ok(true);
    };
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err("城市名称应为 1–80 个字符".into());
    }
    let initial = coordinates(&city).map_or(String::new(), |(lat, lon)| format!("{lat}, {lon}"));
    let Some(value) = prompt_text(
        owner.hwnd(),
        "可选坐标，纬度,经度（留空按城市名查询）",
        &initial,
        false,
    ) else {
        return Ok(true);
    };
    let coords = parse_coordinates(&value)?;
    city["name"] = json!(name);
    city["lat"] = json!(coords.map(|pair| pair.0));
    city["lon"] = json!(coords.map(|pair| pair.1));
    save_city(config, selected, Some(city))?;
    Ok(true)
}

fn save_city(
    config: &mut Config,
    selected: Option<usize>,
    city: Option<Value>,
) -> Result<(), String> {
    let mut items = saved(config);
    if let Some(city) = &city
        && items
            .iter()
            .enumerate()
            .any(|(index, item)| Some(index) != selected && same_city(item, city))
    {
        return Err("城市列表中已有该城市".into());
    }
    if let Some(index) = selected {
        let previous = items.get(index).ok_or("城市已从列表移除")?;
        if config
            .get("weather.pinned_city")
            .is_some_and(|pin| same_city(pin, previous))
        {
            config.set("weather.pinned_city", city.clone().unwrap_or(Value::Null));
        }
        if let Some(city) = city {
            items[index] = city;
        } else {
            items.remove(index);
        }
    } else if let Some(city) = city {
        items.push(city);
    }
    config.set("weather.cities", json!(items));
    Ok(())
}

fn parse_coordinates(value: &str) -> Result<Option<(f64, f64)>, String> {
    let text = value.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let (lat, lon) = text
        .split_once([',', '，'])
        .ok_or("坐标格式应为纬度,经度")?;
    coordinates(&json!({"lat":lat.trim(),"lon":lon.trim()}))
        .map(Some)
        .ok_or_else(|| "纬度须在 ±90，经度须在 ±180".into())
}

pub fn pick_city(window: &IslandWindow, config: &Config, city: &Value) -> Result<Config, String> {
    let mut next = config.clone();
    let primary_city = primary(config);
    let pinned = config
        .get("weather.pinned_city")
        .filter(|value| city_name(value).is_some());
    let is_primary = same_city(city, &primary_city);
    let is_network = config
        .get("weather.ip_city")
        .is_some_and(|value| same_city(value, city));
    let saved_index = saved(config)
        .iter()
        .position(|value| same_city(value, city));
    let mut items = Vec::<(u8, String)>::new();
    if !is_primary || pinned.is_none() {
        items.push((0, "绑定主城市".into()));
    }
    if pinned.is_some() {
        items.push((1, "取消绑定（恢复默认城市）".into()));
    }
    if !is_primary && !is_network && saved_index.is_some() {
        items.push((2, "删除该城市".into()));
    }
    if let Some(index) = choose(
        window,
        &items
            .iter()
            .map(|(_, label)| label.clone())
            .collect::<Vec<_>>(),
    ) {
        match items[index].0 {
            0 => next.set("weather.pinned_city", city.clone()),
            1 => next.set("weather.pinned_city", Value::Null),
            2 => save_city(&mut next, saved_index, None)?,
            _ => {}
        }
    }
    Ok(next)
}

pub fn add_city(config: &mut Config, city: Value) -> Result<(), String> {
    if cities(config).iter().any(|entry| same_city(entry, &city)) {
        return Err("城市列表中已有该城市".into());
    }
    save_city(config, None, Some(city))
}

pub async fn resolve_city(query: &str) -> Result<Value, String> {
    let query = query.trim();
    if query.is_empty() || query.chars().count() > 80 {
        return Err("请填写有效的城市名称或经纬度".into());
    }
    let (resolved_name, lat, lon) = if query
        .split_once([',', '，'])
        .is_some_and(|(a, b)| a.trim().parse::<f64>().is_ok() && b.trim().parse::<f64>().is_ok())
    {
        let (lat, lon) = parse_coordinates(query)?.ok_or("坐标为空")?;
        (query.to_owned(), lat, lon)
    } else {
        if !is_valid_city_query(query) {
            return Err(format!("「{query}」不是有效的城市名称"));
        }
        let client = ClientWeather::new().ok_or("无法创建天气连接")?;
        client
            .geocode_place(query)
            .await
            .ok_or_else(|| format!("找不到城市「{query}」，请输入具体的城市或区县名"))?
    };
    Ok(json!({"name":resolved_name,"lat":lat,"lon":lon}))
}

fn is_valid_city_query(query: &str) -> bool {
    let mut has_alpha = false;
    for ch in query.chars() {
        if ch.is_control() {
            return false;
        }
        if ch.is_alphabetic() {
            has_alpha = true;
        }
    }
    has_alpha
}

fn pick_open_meteo_city(value: &Value) -> Option<(String, f64, f64)> {
    let results = value.get("results")?.as_array()?;
    for place in results {
        let code = place
            .get("feature_code")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let is_populated = code.starts_with("PPL") && !matches!(code, "PPLQ" | "PPLH");
        let is_admin = matches!(code, "ADM1" | "ADM2" | "ADM3" | "ADM4");
        if !is_populated && !is_admin {
            continue;
        }
        let name = place
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())?;
        if let Some((lat, lon)) = place["latitude"].as_f64().zip(place["longitude"].as_f64()) {
            return Some((name.to_owned(), lat, lon));
        }
    }
    None
}

fn pick_photon_city(value: &Value, fallback_name: &str) -> Option<(String, f64, f64)> {
    let features = value.get("features")?.as_array()?;
    for feature in features {
        let props = feature.get("properties")?;
        let place_type = props
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !matches!(
            place_type,
            "city" | "town" | "village" | "county" | "district" | "locality" | "borough" | "suburb"
        ) {
            continue;
        }
        let pair = feature.pointer("/geometry/coordinates")?;
        let (lat, lon) = pair[1].as_f64().zip(pair[0].as_f64())?;
        let name = props
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback_name);
        return Some((name.to_owned(), lat, lon));
    }
    None
}

fn pick_nominatim_city(value: &Value, fallback_name: &str) -> Option<(String, f64, f64)> {
    let items = value.as_array()?;
    for item in items {
        let class = item
            .get("class")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let kind = item
            .get("addresstype")
            .or_else(|| item.get("type"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let is_valid_place = matches!(
            kind,
            "city"
                | "town"
                | "village"
                | "county"
                | "district"
                | "municipality"
                | "state_district"
                | "suburb"
                | "borough"
                | "locality"
                | "administrative"
                | "province"
                | "state"
        ) || (class == "place"
            && !matches!(kind, "country" | "continent" | "house"));
        if !is_valid_place {
            continue;
        }
        let Some((lat, lon)) = coordinates(item) else {
            continue;
        };
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                item.get("display_name")
                    .and_then(Value::as_str)
                    .and_then(|s| s.split([',', '，']).next())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or(fallback_name);
        return Some((name.to_owned(), lat, lon));
    }
    None
}

fn parse_windows_proxy_url(server: &str) -> Option<String> {
    let raw = server.trim();
    if raw.is_empty() {
        return None;
    }
    let chosen = if raw.contains('=') {
        let mut https = None;
        let mut http = None;
        let mut first = None;
        for part in raw.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            let Some((scheme, addr)) = part.split_once('=') else {
                continue;
            };
            let addr = addr.trim();
            if addr.is_empty() {
                continue;
            }
            if first.is_none() {
                first = Some((scheme.trim().to_ascii_lowercase(), addr));
            }
            if scheme.eq_ignore_ascii_case("https") {
                https = Some(addr);
            } else if scheme.eq_ignore_ascii_case("http") {
                http = Some(addr);
            }
        }
        if let Some(addr) = https.or(http) {
            addr.to_owned()
        } else if let Some((scheme, addr)) = first {
            if addr.contains("://") {
                addr.to_owned()
            } else if scheme.starts_with("socks") {
                format!("socks5://{addr}")
            } else {
                format!("http://{addr}")
            }
        } else {
            return None;
        }
    } else {
        raw.to_owned()
    };
    if chosen.contains("://") {
        Some(chosen)
    } else {
        Some(format!("http://{chosen}"))
    }
}

fn parse_ip_city_payload(value: &Value) -> Option<Value> {
    if value.get("success").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    if let Some(status) = value.get("status").and_then(Value::as_str)
        && !status.eq_ignore_ascii_case("success")
    {
        return None;
    }
    let name = value
        .get("city")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            value
                .get("regionName")
                .or_else(|| value.get("region"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })?;
    let lat = value
        .get("latitude")
        .or_else(|| value.get("lat"))
        .and_then(|v| v.as_f64().or_else(|| v.as_str()?.parse().ok()));
    let lon = value
        .get("longitude")
        .or_else(|| value.get("lon"))
        .and_then(|v| v.as_f64().or_else(|| v.as_str()?.parse().ok()));
    let coords = lat
        .zip(lon)
        .filter(|&(lat, lon)| (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon));
    Some(json!({
        "name": name,
        "lat": coords.map(|(lat, _)| lat),
        "lon": coords.map(|(_, lon)| lon),
    }))
}

pub async fn detect_public_ip_city() -> Option<Value> {
    let client = ClientWeather::new()?;
    client.detect_ip_city().await
}

pub fn sync_views(
    cities: &[Value],
    data: &[Option<WeatherPageView>],
    selected: usize,
    expanded: &mut ExpandedRenderState,
    compact: &mut CompactRenderState,
) {
    let pages = &mut expanded.m4;
    pages.weather_selected = selected.min(cities.len().saturating_sub(1));
    pages.weather_cities = cities
        .iter()
        .enumerate()
        .map(|(i, city)| {
            let weather = data.get(i).and_then(Option::as_ref);
            WeatherCityView {
                name: city_name(city).unwrap_or_default().into(),
                temperature: weather.map_or_else(String::new, |view| view.temp_text.clone()),
                glyph: weather.map_or('\0', |view| view.glyph),
            }
        })
        .collect();
    pages.weather = data
        .get(pages.weather_selected)
        .and_then(Option::as_ref)
        .cloned()
        .unwrap_or_default();
    if let Some(primary) = data.first().and_then(Option::as_ref) {
        compact.weather_temp = (!primary.temp_text.is_empty()).then(|| primary.temp_text.clone());
        compact.weather_glyph = match primary.glyph {
            '\0' => None,
            '\u{2600}' => Some(wisland_core::theme::Glyphs::SUN),
            '\u{e708}' => Some('\u{e708}'),
            _ => Some(wisland_core::theme::Glyphs::CLOUD),
        };
    } else {
        compact.weather_temp = None;
        compact.weather_glyph = None;
    }
}

fn glyph(icon: WeatherIcon) -> char {
    match icon {
        WeatherIcon::Sun => '☀',
        WeatherIcon::Moon => '\u{e708}',
        WeatherIcon::PartlyCloudy => '🌤',
        WeatherIcon::Cloud => '☁',
        WeatherIcon::Showers => '🌧',
        WeatherIcon::SunRain => '🌦',
        WeatherIcon::Thunder => '🌩',
        WeatherIcon::Snow => '❄',
        WeatherIcon::Fog => '🌫',
        WeatherIcon::Unknown => '\0',
    }
}

fn wind_direction(degrees: f64) -> &'static str {
    [
        "北风",
        "东北风",
        "东风",
        "东南风",
        "南风",
        "西南风",
        "西风",
        "西北风",
    ][((degrees + 22.5).rem_euclid(360.0) / 45.0) as usize]
}

pub fn report_view(city: &str, report: WeatherReport) -> WeatherPageView {
    let value =
        |number: Option<f64>, fmt: fn(f64) -> String| number.map_or_else(|| "--".into(), fmt);
    let wind = report.wind_ms.map_or_else(
        || "--".into(),
        |speed| {
            let compass = report.wind_degrees.map(wind_direction).unwrap_or_default();
            let speed = format!("{speed:.2}");
            let speed = speed.trim_end_matches('0').trim_end_matches('.');
            if compass.is_empty() {
                format!("{speed}m/s")
            } else {
                format!("{compass} {speed}m/s")
            }
        },
    );
    let clock = |timestamp: Option<i64>| {
        timestamp
            .and_then(|time| local_time(time, report.utc_offset))
            .map_or_else(|| "--".into(), |time| time.format("%H:%M").to_string())
    };
    let facts = vec![
        ("体感", value(report.feels_like, temperature)),
        ("湿度", value(report.humidity, |v| format!("{v:.0}%"))),
        ("风", wind),
        ("气压", value(report.pressure_hpa, |v| format!("{v}hPa"))),
        (
            "能见度",
            value(report.visibility_m, |v| format!("{:.0}km", v / 1000.0)),
        ),
        ("云量", value(report.clouds, |v| format!("{v:.0}%"))),
        ("日出", clock(report.sunrise)),
        ("日落", clock(report.sunset)),
    ];
    let location_summary = report.today_range().map_or_else(
        || city.into(),
        |(lo, hi)| format!("{city}   最低 {} 最高 {}", temperature(lo), temperature(hi)),
    );
    let daily = report
        .daily
        .iter()
        .map(|day| WeatherDayView {
            label: report.day_label(day.date),
            glyph: glyph(day.icon),
            min: day.min,
            max: day.max,
        })
        .collect();
    let hourly = report
        .hourly
        .iter()
        .filter_map(|hour| {
            Some(WeatherHourView {
                hour: local_time(hour.time, report.utc_offset)?
                    .format("%H时")
                    .to_string(),
                glyph: glyph(hour.icon),
                temp: temperature(hour.temp),
                precipitation: hour
                    .precipitation
                    .filter(|value| (0.0..=1.0).contains(value))
                    .map(|value| (value * 100.0).round() as u8),
            })
        })
        .collect();
    WeatherPageView {
        temp_text: temperature(report.temperature),
        condition: report.condition,
        glyph: glyph(report.icon),
        location_summary,
        facts,
        hourly,
        daily,
        error: String::new(),
    }
}

#[derive(Clone)]
struct ClientWeather {
    direct: reqwest::Client,
}

impl ClientWeather {
    fn new() -> Option<Self> {
        let direct = reqwest::Client::builder()
            .no_proxy()
            .user_agent(WEATHER_USER_AGENT)
            .connect_timeout(WEATHER_CONNECT_TIMEOUT)
            .timeout(WEATHER_REQUEST_TIMEOUT)
            .pool_max_idle_per_host(2)
            .pool_idle_timeout(Duration::from_secs(30))
            .build()
            .ok()?;
        Some(Self { direct })
    }

    fn proxy_client() -> Option<reqwest::Client> {
        let (enabled, server) = wisland_win32::read_sysproxy();
        if !enabled {
            return None;
        }
        let proxy_url = parse_windows_proxy_url(&server)?;
        let proxy = reqwest::Proxy::all(&proxy_url).ok()?;
        reqwest::Client::builder()
            .proxy(proxy)
            .user_agent(WEATHER_USER_AGENT)
            .connect_timeout(WEATHER_CONNECT_TIMEOUT)
            .timeout(WEATHER_REQUEST_TIMEOUT)
            .build()
            .ok()
    }

    async fn fetch_json_with_client<T: serde::de::DeserializeOwned>(
        client: &reqwest::Client,
        build: &(impl Fn(&reqwest::Client) -> reqwest::RequestBuilder + Sync),
    ) -> Result<T, bool> {
        let mut last_retryable = false;
        let attempts = WEATHER_RETRY_DELAYS_MS.len() + 1;
        for attempt in 0..attempts {
            match build(client).send().await {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_success() {
                        match resp.json::<T>().await {
                            Ok(val) => return Ok(val),
                            Err(_) => return Err(false),
                        }
                    }
                    last_retryable = status.is_server_error() || status.as_u16() == 429;
                    if !last_retryable {
                        return Err(false);
                    }
                }
                Err(_) => {
                    last_retryable = true;
                }
            }
            if let Some(&delay_ms) = WEATHER_RETRY_DELAYS_MS.get(attempt) {
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            }
        }
        Err(last_retryable)
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        build: impl Fn(&reqwest::Client) -> reqwest::RequestBuilder + Sync,
    ) -> Option<T> {
        match Self::fetch_json_with_client(&self.direct, &build).await {
            Ok(val) => Some(val),
            Err(retryable) => {
                if !retryable {
                    return None;
                }
                let proxy = Self::proxy_client()?;
                Self::fetch_json_with_client(&proxy, &build).await.ok()
            }
        }
    }

    async fn geocode(&self, name: &str) -> Option<(f64, f64)> {
        let key = cache_key(name);
        if let Ok(cache) = geocode_cache().lock()
            && let Some(&coords) = cache.get(&key)
        {
            return Some(coords);
        }
        let (_, lat, lon) = self.geocode_place(name).await?;
        if let Ok(mut cache) = geocode_cache().lock() {
            cache.insert(key, (lat, lon));
        }
        Some((lat, lon))
    }

    async fn geocode_place(&self, name: &str) -> Option<(String, f64, f64)> {
        if name == "上海" || name.eq_ignore_ascii_case("shanghai") {
            return Some(("上海".to_owned(), 31.2304, 121.4737));
        }
        if !is_valid_city_query(name) {
            return None;
        }
        if let Some(value) = self
            .get_json::<Value>(|client| {
                client
                    .get("https://geocoding-api.open-meteo.com/v1/search")
                    .query(&[("name", name), ("count", "5"), ("language", "zh")])
            })
            .await
            && let Some(place) = pick_open_meteo_city(&value)
        {
            return Some(place);
        }
        if let Some(value) = self
            .get_json::<Value>(|client| {
                client
                    .get("https://photon.komoot.io/api/")
                    .query(&[("q", name), ("limit", "5")])
            })
            .await
            && let Some(place) = pick_photon_city(&value, name)
        {
            return Some(place);
        }
        let value = self
            .get_json::<Value>(|client| {
                client
                    .get("https://nominatim.openstreetmap.org/search")
                    .query(&[
                        ("q", name),
                        ("format", "jsonv2"),
                        ("limit", "5"),
                        ("accept-language", "zh-CN,zh"),
                    ])
            })
            .await?;
        pick_nominatim_city(&value, name)
    }

    async fn detect_ip_city(&self) -> Option<Value> {
        const ENDPOINTS: [&str; 3] = [
            "https://ipwho.is/?lang=zh-CN",
            "http://ip-api.com/json/?lang=zh-CN&fields=status,city,regionName,lat,lon",
            "https://ipapi.co/json/",
        ];
        for url in ENDPOINTS {
            if let Some(value) = self.get_json::<Value>(|client| client.get(url)).await
                && let Some(city) = parse_ip_city_payload(&value)
            {
                return Some(city);
            }
        }
        None
    }

    async fn report(&self, config: &Config, (lat, lon): (f64, f64)) -> Option<WeatherReport> {
        let now = chrono::Utc::now().timestamp();
        let imperial = config.get_str("weather.units") == Some("imperial");
        if let Some(key) = config
            .get_str("weather.api_key")
            .map(str::trim)
            .filter(|key| !key.is_empty())
        {
            let units = if imperial { "imperial" } else { "metric" };
            let (current, forecast) = tokio::join!(
                self.get_json::<Value>(|client| {
                    client
                        .get("https://api.openweathermap.org/data/2.5/weather")
                        .query(&[("lat", lat), ("lon", lon)])
                        .query(&[("appid", key), ("units", units), ("lang", "zh_cn")])
                }),
                self.get_json::<Value>(|client| {
                    client
                        .get("https://api.openweathermap.org/data/2.5/forecast")
                        .query(&[("lat", lat), ("lon", lon)])
                        .query(&[("appid", key), ("units", units), ("lang", "zh_cn")])
                }),
            );
            if let Some(current) = current
                && let Some(report) = parse_openweather(&current, forecast.as_ref(), now, imperial)
            {
                return Some(report);
            }
        }
        let response: WeatherForecast = self
            .get_json(|client| {
                client
                    .get("https://api.open-meteo.com/v1/forecast")
                    .query(&[("latitude", lat), ("longitude", lon)])
                    .query(&FORECAST_FIELDS)
            })
            .await?;
        let report = response.report(now)?;
        Some(if imperial { fahrenheit(report) } else { report })
    }
}

// Open-Meteo returns Celsius. OpenWeather already applies the requested units.
fn fahrenheit(mut report: WeatherReport) -> WeatherReport {
    let convert = |c: f64| c * 1.8 + 32.;
    report.temperature = convert(report.temperature);
    report.feels_like = report.feels_like.map(convert);
    for hour in &mut report.hourly {
        hour.temp = convert(hour.temp);
    }
    for day in &mut report.daily {
        day.min = convert(day.min);
        day.max = convert(day.max);
    }
    report
}

pub async fn run_weather_worker(
    wake: std::sync::Arc<crate::workers::PageWake>,
    config: Config,
    cities: Vec<Value>,
    generation: u64,
    tx: mpsc::UnboundedSender<AsyncMsg>,
) {
    let config = std::sync::Arc::new(config);
    let mut coordinates: Vec<_> = cities.iter().map(coordinates).collect();
    let interval = config
        .get_u64("weather.interval_min")
        .unwrap_or(15)
        .clamp(5, 1440);
    loop {
        wake.wait_visible().await;
        let Some(client) = ClientWeather::new() else {
            return;
        };
        // Keep all visible city temperatures current, with a bounded number of requests at once.
        let mut all_ok = true;
        for start in (0..cities.len()).step_by(3) {
            let mut jobs = tokio::task::JoinSet::new();
            for index in start..(start + 3).min(cities.len()) {
                let name = city_name(&cities[index]).unwrap_or_default().to_owned();
                let cached = coordinates[index];
                let client = client.clone();
                let config = config.clone();
                jobs.spawn(async move {
                    let coordinates = match cached {
                        Some(value) => Some(value),
                        None => client.geocode(&name).await,
                    };
                    let view = match coordinates {
                        Some(point) => client
                            .report(&config, point)
                            .await
                            .map(|raw| report_view(&name, raw))
                            .ok_or_else(|| format!("暂时无法获取{name}的天气")),
                        None => Err(format!("找不到城市「{name}」")),
                    };
                    (index, coordinates, view)
                });
            }
            while let Some(Ok((index, location, view))) = jobs.join_next().await {
                coordinates[index] = location;
                all_ok &= view.is_ok();
                if tx.send(AsyncMsg::Weather(generation, index, view)).is_err() {
                    return;
                }
            }
        }
        drop(client);
        tokio::time::sleep(Duration::from_secs(if all_ok {
            interval * 60
        } else {
            WEATHER_FAIL_RETRY_SECS
        }))
        .await;
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires live Open-Meteo"]
    fn default_weather_source_obeys_units() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let client = ClientWeather::new().unwrap();
            let mut config = Config::default();
            let point = (31.2304, 121.4737);
            let c = client.report(&config, point).await.unwrap();
            config.set("weather.units", json!("imperial"));
            let f = client.report(&config, point).await.unwrap();
            for (c, f) in [
                (c.temperature, f.temperature),
                (c.hourly[0].temp, f.hourly[0].temp),
                (c.daily[0].max, f.daily[0].max),
                (c.feels_like.unwrap(), f.feels_like.unwrap()),
            ] {
                assert!((c * 1.8 + 32. - f).abs() < 0.3);
            }
        });
    }

    #[test]
    fn weather_page_formats_the_reference_fields_and_distinguishes_night_from_day() {
        let midnight = chrono::DateTime::parse_from_rfc3339("2026-12-11T00:00:00+08:00")
            .unwrap()
            .timestamp();
        let now = midnight + 20 * 3600;
        let hourly: Vec<_> = (0..48).map(|i| midnight + i * 3600).collect();
        let mut codes = vec![3; 48];
        codes[24] = 0;
        let mut day = vec![1; 48];
        day[24] = 0;
        let forecast:WeatherForecast=serde_json::from_value(json!({
            "utc_offset_seconds":28800,
            "current":{"time":now,"temperature_2m":-1.0,"apparent_temperature":-5.0,"weather_code":3,
                "visibility":12000,"wind_speed_10m":1.19,"wind_direction_10m":320,
                "relative_humidity_2m":75,"pressure_msl":1036.5,"cloud_cover":81},
            "hourly":{"time":hourly,"temperature_2m":vec![-2;48],"weather_code":codes,"is_day":day},
            "daily":{"time":[midnight,midnight+86400],"temperature_2m_min":[-4,-3],"temperature_2m_max":[1,2],
                "weather_code":[45,3],"sunrise":[midnight+447*60],"sunset":[midnight+1022*60]},
        })).unwrap();
        let report = forecast.report(now).unwrap();
        let us = report_view("石家庄", fahrenheit(report.clone()));
        assert_eq!(us.temp_text, "30°");
        assert_eq!(us.facts[0].1, "23°");
        assert_eq!(us.hourly[0].temp, "28°");
        assert_eq!(us.location_summary, "石家庄   最低 25° 最高 34°");
        let view = report_view("石家庄", report);
        assert_eq!(view.condition, "阴");
        assert_eq!(view.location_summary, "石家庄   最低 -4° 最高 1°");
        assert_eq!(
            view.facts
                .iter()
                .map(|(key, value)| (*key, value.as_str()))
                .collect::<Vec<_>>(),
            [
                ("体感", "-5°"),
                ("湿度", "75%"),
                ("风", "西北风 1.19m/s"),
                ("气压", "1036.5hPa"),
                ("能见度", "12km"),
                ("云量", "81%"),
                ("日出", "07:27"),
                ("日落", "17:02")
            ]
        );
        assert_eq!(view.daily[1].label, "周六");
        assert_eq!(view.hourly.len(), 8);
        assert_eq!(view.hourly[0].hour, "21时");
        assert_eq!(view.hourly[1].hour, "00时");
        assert_eq!(view.hourly[1].glyph, '\u{e708}');
    }

    #[test]
    fn edits_preserve_entries_and_removing_the_pinned_city_clears_its_binding() {
        let mut config = Config::default();
        let first = json!({"name":"苏州","lat":null,"lon":null});
        let second = json!({"name":"杭州","lat":30.25,"lon":120.17});
        save_city(&mut config, None, Some(first.clone())).unwrap();
        save_city(&mut config, None, Some(second.clone())).unwrap();
        assert!(save_city(&mut config, None, Some(first.clone())).is_err());
        config.set("weather.pinned_city", second);
        let changed = json!({"name":"杭州","lat":30.25,"lon":120.16});
        save_city(&mut config, Some(1), Some(changed.clone())).unwrap();
        assert_eq!(primary(&config), changed);
        save_city(&mut config, Some(1), None).unwrap();
        assert_eq!(saved(&config), [first]);
        assert!(config.get("weather.pinned_city").unwrap().is_null());
        assert_eq!(city_name(&primary(&config)), Some("上海"));
    }

    #[test]
    fn unpin_follows_ip_city_and_falls_back_to_default_city() {
        let mut cfg = Config::default();
        cfg.set("weather.city", json!("广州"));
        cfg.set(
            "weather.ip_city",
            json!({"name":"上海","lat":31.23,"lon":121.47}),
        );
        cfg.set("weather.pinned_city", json!({"name":"北京"}));
        assert_eq!(city_name(&primary(&cfg)), Some("北京"));
        cfg.set("weather.pinned_city", Value::Null);
        assert_eq!(city_name(&primary(&cfg)), Some("上海"));
        cfg.set("weather.ip_city", Value::Null);
        assert_eq!(city_name(&primary(&cfg)), Some("广州"));
    }

    #[test]
    fn combines_saved_cities_with_primary_and_checks_coordinate_pairs() {
        let mut config = Config::default();
        config.set(
            "weather.pinned_city",
            json!({"name":"杭州","lat":30.25,"lon":120.17}),
        );
        config.set(
            "weather.cities",
            json!([{"name":"杭州","lat":30.25,"lon":120.17},{"name":"成都","lat":null,"lon":null}]),
        );
        assert_eq!(
            cities(&config)
                .iter()
                .filter_map(city_name)
                .collect::<Vec<_>>(),
            ["杭州", "成都"]
        );
        assert_eq!(
            parse_coordinates("30.25，120.17").unwrap(),
            Some((30.25, 120.17))
        );
        assert!(parse_coordinates("120,30").is_err());
    }

    #[test]
    fn geocode_filters_out_numbers_countries_and_non_city_pois() {
        assert!(!is_valid_city_query("666"));
        assert!(!is_valid_city_query("12345"));
        assert!(!is_valid_city_query("!!!"));
        assert!(is_valid_city_query("石家庄"));
        assert!(is_valid_city_query("Tokyo"));

        let country_only = json!({
            "results": [
                {"name": "中国", "feature_code": "PCLI", "latitude": 35.0, "longitude": 105.0}
            ]
        });
        assert!(pick_open_meteo_city(&country_only).is_none());

        let mixed = json!({
            "results": [
                {"name": "中国", "feature_code": "PCLI", "latitude": 35.0, "longitude": 105.0},
                {"name": "石家庄", "feature_code": "PPLA", "latitude": 38.04, "longitude": 114.51}
            ]
        });
        assert_eq!(
            pick_open_meteo_city(&mixed),
            Some(("石家庄".to_owned(), 38.04, 114.51))
        );

        let photon_junk = json!({
            "features": [
                {"properties": {"type": "house", "name": "666"}, "geometry": {"coordinates": [1.0, 2.0]}},
                {"properties": {"type": "country", "name": "Foo"}, "geometry": {"coordinates": [3.0, 4.0]}}
            ]
        });
        assert!(pick_photon_city(&photon_junk, "666").is_none());

        let photon_city = json!({
            "features": [
                {"properties": {"type": "city", "name": "苏州"}, "geometry": {"coordinates": [120.62, 31.30]}}
            ]
        });
        assert_eq!(
            pick_photon_city(&photon_city, "苏州"),
            Some(("苏州".to_owned(), 31.30, 120.62))
        );

        let nominatim_junk = json!([
            {"class": "place", "type": "country", "name": "中国", "lat": "35.0", "lon": "105.0"},
            {"class": "shop", "type": "supermarket", "name": "超市", "lat": "31.0", "lon": "121.0"}
        ]);
        assert!(pick_nominatim_city(&nominatim_junk, "超市").is_none());

        let nominatim_city = json!([
            {"class": "boundary", "addresstype": "city", "name": "杭州", "lat": "30.2489", "lon": "120.2052"}
        ]);
        assert_eq!(
            pick_nominatim_city(&nominatim_city, "杭州"),
            Some(("杭州".to_owned(), 30.2489, 120.2052))
        );
    }

    #[test]
    fn parses_windows_proxy_strings_and_ip_city_payloads() {
        assert_eq!(
            parse_windows_proxy_url("127.0.0.1:7897").as_deref(),
            Some("http://127.0.0.1:7897")
        );
        assert_eq!(
            parse_windows_proxy_url("http=127.0.0.1:8080;https=127.0.0.1:8443").as_deref(),
            Some("http://127.0.0.1:8443")
        );
        assert_eq!(
            parse_windows_proxy_url("socks=127.0.0.1:1080").as_deref(),
            Some("socks5://127.0.0.1:1080")
        );
        assert!(parse_windows_proxy_url("   ").is_none());

        let ipwho =
            json!({"success": true, "city": "深圳市", "latitude": 22.5431, "longitude": 114.0579});
        assert_eq!(
            parse_ip_city_payload(&ipwho),
            Some(json!({"name": "深圳市", "lat": 22.5431, "lon": 114.0579}))
        );
        let ip_api_fail = json!({"status": "fail", "city": "X"});
        assert!(parse_ip_city_payload(&ip_api_fail).is_none());
    }
}
