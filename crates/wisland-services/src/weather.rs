use std::collections::BTreeMap;

use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, Timelike};
use serde::Deserialize;
use serde_json::Value;

pub const FORECAST_FIELDS: [(&str, &str); 7] = [
    ("timeformat", "unixtime"),
    ("timezone", "auto"),
    ("wind_speed_unit", "ms"),
    ("forecast_days", "6"),
    (
        "current",
        "temperature_2m,relative_humidity_2m,apparent_temperature,is_day,weather_code,cloud_cover,pressure_msl,wind_speed_10m,wind_direction_10m,visibility",
    ),
    (
        "hourly",
        "temperature_2m,weather_code,precipitation_probability,is_day",
    ),
    (
        "daily",
        "weather_code,temperature_2m_min,temperature_2m_max,sunrise,sunset",
    ),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WeatherIcon {
    #[default]
    Unknown,
    Sun,
    Moon,
    PartlyCloudy,
    Cloud,
    Showers,
    SunRain,
    Thunder,
    Snow,
    Fog,
}

#[derive(Clone, Debug)]
pub struct WeatherReport {
    pub temperature: f64,
    pub condition: String,
    pub icon: WeatherIcon,
    pub feels_like: Option<f64>,
    pub humidity: Option<f64>,
    pub wind_ms: Option<f64>,
    pub wind_degrees: Option<f64>,
    pub pressure_hpa: Option<f64>,
    pub visibility_m: Option<f64>,
    pub clouds: Option<f64>,
    pub sunrise: Option<i64>,
    pub sunset: Option<i64>,
    pub utc_offset: i64,
    pub today: NaiveDate,
    pub hourly: Vec<WeatherHour>,
    pub daily: Vec<WeatherDay>,
}

#[derive(Clone, Debug)]
pub struct WeatherHour {
    pub time: i64,
    pub temp: f64,
    pub icon: WeatherIcon,
    pub precipitation: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct WeatherDay {
    pub date: NaiveDate,
    pub min: f64,
    pub max: f64,
    pub icon: WeatherIcon,
}

impl WeatherReport {
    pub fn today_range(&self) -> Option<(f64, f64)> {
        self.daily
            .iter()
            .find(|day| day.date == self.today)
            .map(|day| (day.min, day.max))
    }

    pub fn day_label(&self, date: NaiveDate) -> String {
        if date == self.today {
            "今天".into()
        } else {
            format!(
                "周{}",
                ["一", "二", "三", "四", "五", "六", "日"]
                    [date.weekday().num_days_from_monday() as usize]
            )
        }
    }
}

pub fn local_time(timestamp: i64, offset: i64) -> Option<NaiveDateTime> {
    DateTime::from_timestamp(timestamp.checked_add(offset)?, 0).map(|time| time.naive_utc())
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct WeatherSnapshot {
    #[serde(rename = "time")]
    pub observed_at: i64,
    #[serde(rename = "temperature_2m")]
    pub temperature: f64,
    pub apparent_temperature: Option<f64>,
    pub relative_humidity_2m: Option<f64>,
    pub wind_speed_10m: Option<f64>,
    pub wind_direction_10m: Option<f64>,
    pub pressure_msl: Option<f64>,
    pub visibility: Option<f64>,
    pub cloud_cover: Option<f64>,
    pub weather_code: Option<u8>,
    pub is_day: Option<u8>,
}

#[derive(Debug, Deserialize)]
pub struct WeatherForecast {
    pub current: WeatherSnapshot,
    #[serde(default)]
    pub utc_offset_seconds: i64,
    hourly: Option<HourlyForecast>,
    daily: Option<DailyForecast>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct HourlyForecast {
    time: Vec<i64>,
    temperature_2m: Vec<Option<f64>>,
    weather_code: Vec<Option<u8>>,
    is_day: Vec<Option<u8>>,
    precipitation_probability: Vec<Option<f64>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct DailyForecast {
    time: Vec<i64>,
    temperature_2m_min: Vec<Option<f64>>,
    temperature_2m_max: Vec<Option<f64>>,
    weather_code: Vec<Option<u8>>,
    sunrise: Vec<Option<i64>>,
    sunset: Vec<Option<i64>>,
}

fn at<T: Copy>(values: &[Option<T>], index: usize) -> Option<T> {
    values.get(index).copied().flatten()
}

impl WeatherForecast {
    pub fn report(self, now: i64) -> Option<WeatherReport> {
        let current = self.current;
        let offset = self.utc_offset_seconds;
        let today = local_time(now, offset)?.date();
        let (condition, icon) = wmo(current.weather_code, current.is_day != Some(0));
        let mut hourly = Vec::new();
        if let Some(hours) = self.hourly {
            // Match the original display: the next aligned point, then seven 3-hour steps.
            let start = hours
                .time
                .partition_point(|&time| time < now.saturating_sub(1800));
            for (index, &time) in hours
                .time
                .iter()
                .enumerate()
                .skip(start + 1)
                .step_by(3)
                .take(8)
            {
                if let Some(temp) = at(&hours.temperature_2m, index) {
                    hourly.push(WeatherHour {
                        time,
                        temp,
                        icon: wmo(
                            at(&hours.weather_code, index),
                            at(&hours.is_day, index) != Some(0),
                        )
                        .1,
                        precipitation: at(&hours.precipitation_probability, index)
                            .map(|percent| percent / 100.0),
                    });
                }
            }
        }
        let (mut sunrise, mut sunset) = (None, None);
        let mut daily = Vec::new();
        if let Some(days) = self.daily {
            for (index, &time) in days.time.iter().enumerate() {
                let Some(date) = local_time(time, offset).map(|value| value.date()) else {
                    continue;
                };
                if date == today {
                    sunrise = at(&days.sunrise, index);
                    sunset = at(&days.sunset, index);
                }
                if date >= today
                    && daily.len() < 5
                    && let Some((min, max)) =
                        at(&days.temperature_2m_min, index).zip(at(&days.temperature_2m_max, index))
                    && min <= max
                {
                    daily.push(WeatherDay {
                        date,
                        min,
                        max,
                        icon: wmo(at(&days.weather_code, index), true).1,
                    });
                }
            }
        }
        Some(WeatherReport {
            temperature: current.temperature,
            condition: condition.into(),
            icon,
            feels_like: current.apparent_temperature,
            humidity: current.relative_humidity_2m,
            wind_ms: current.wind_speed_10m,
            wind_degrees: current.wind_direction_10m,
            pressure_hpa: current.pressure_msl,
            visibility_m: current.visibility,
            clouds: current.cloud_cover,
            sunrise,
            sunset,
            utc_offset: offset,
            today,
            hourly,
            daily,
        })
    }
}

impl WeatherSnapshot {
    pub fn from_open_meteo_json(raw: &str) -> Result<Self, serde_json::Error> {
        Ok(serde_json::from_str::<WeatherForecast>(raw)?.current)
    }
}

fn wmo(code: Option<u8>, day: bool) -> (&'static str, WeatherIcon) {
    use WeatherIcon::*;
    match code {
        Some(0) => ("晴", if day { Sun } else { Moon }),
        Some(1) => ("晴间多云", if day { PartlyCloudy } else { Cloud }),
        Some(2) => ("多云", Cloud),
        Some(3) => ("阴", Cloud),
        Some(45) => ("雾", Fog),
        Some(48) => ("雾凇", Fog),
        Some(51) => ("小毛毛雨", Showers),
        Some(53) => ("毛毛雨", Showers),
        Some(55) => ("大毛毛雨", Showers),
        Some(56 | 57) => ("冻毛毛雨", Showers),
        Some(61) => ("小雨", if day { SunRain } else { Showers }),
        Some(63) => ("中雨", if day { SunRain } else { Showers }),
        Some(65) => ("大雨", if day { SunRain } else { Showers }),
        Some(66 | 67) => ("冻雨", Snow),
        Some(71) => ("小雪", Snow),
        Some(73) => ("中雪", Snow),
        Some(75) => ("大雪", Snow),
        Some(77) => ("雪粒", Snow),
        Some(80 | 81) => ("阵雨", Showers),
        Some(82) => ("强阵雨", Showers),
        Some(85) => ("阵雪", Snow),
        Some(86) => ("强阵雪", Snow),
        Some(95) => ("雷暴", Thunder),
        Some(96 | 99) => ("雷暴伴冰雹", Thunder),
        _ => ("", Unknown),
    }
}

fn openweather_icon(code: &str) -> WeatherIcon {
    use WeatherIcon::*;
    match code.get(..2) {
        Some("01") => {
            if code.ends_with('n') {
                Moon
            } else {
                Sun
            }
        }
        Some("02") => {
            if code.ends_with('n') {
                Cloud
            } else {
                PartlyCloudy
            }
        }
        Some("03" | "04") => Cloud,
        Some("09") => Showers,
        Some("10") => {
            if code.ends_with('n') {
                Showers
            } else {
                SunRain
            }
        }
        Some("11") => Thunder,
        Some("13") => Snow,
        Some("50") => Fog,
        _ => Unknown,
    }
}

pub fn parse_openweather(
    current: &Value,
    forecast: Option<&Value>,
    now: i64,
    imperial: bool,
) -> Option<WeatherReport> {
    let main = &current["main"];
    let temp = main["temp"].as_f64()?;
    let weather = &current["weather"][0];
    let timezone = current["timezone"].as_i64().unwrap_or(0);
    let offset = forecast
        .and_then(|response| response["city"]["timezone"].as_i64())
        .unwrap_or(timezone);
    let today = local_time(now, offset)?.date();

    struct DailyData {
        min: f64,
        max: f64,
        icons: Vec<WeatherIcon>,
    }
    let mut groups = BTreeMap::<NaiveDate, DailyData>::new();
    let mut hourly = Vec::new();
    for entry in forecast
        .and_then(|response| response["list"].as_array())
        .into_iter()
        .flatten()
    {
        let Some(time) = entry["dt"].as_i64() else {
            continue;
        };
        if time < now {
            continue;
        }
        let Some(local) = local_time(time, offset) else {
            continue;
        };
        let data = &entry["main"];
        let code = entry["weather"][0]["icon"].as_str().unwrap_or_default();
        let icon = openweather_icon(code);
        if let Some(temp) = data["temp"].as_f64()
            && hourly.len() < 8
        {
            hourly.push(WeatherHour {
                time,
                temp,
                icon,
                precipitation: entry["pop"].as_f64(),
            });
        }
        let lo = data["temp_min"].as_f64().or_else(|| data["temp"].as_f64());
        let hi = data["temp_max"].as_f64().or_else(|| data["temp"].as_f64());
        if let Some((min, max)) = lo.zip(hi)
            && local.date() >= today
            && min <= max
        {
            let day = groups.entry(local.date()).or_insert_with(|| DailyData {
                min,
                max,
                icons: Vec::new(),
            });
            day.min = day.min.min(min);
            day.max = day.max.max(max);
            if icon != WeatherIcon::Unknown
                && ((6..=21).contains(&local.hour()) || day.icons.is_empty())
            {
                day.icons.push(if icon == WeatherIcon::Moon {
                    WeatherIcon::Sun
                } else {
                    icon
                });
            }
        }
    }
    if let Some(day) = groups.get_mut(&today) {
        for value in [
            Some(temp),
            main["temp_min"].as_f64(),
            main["temp_max"].as_f64(),
        ]
        .into_iter()
        .flatten()
        {
            day.min = day.min.min(value);
            day.max = day.max.max(value);
        }
    }
    let daily = groups
        .into_iter()
        .take(5)
        .map(|(date, day)| WeatherDay {
            date,
            min: day.min,
            max: day.max,
            icon: daily_icon(&day.icons),
        })
        .collect();
    Some(WeatherReport {
        temperature: temp,
        condition: weather["description"]
            .as_str()
            .or_else(|| weather["main"].as_str())
            .unwrap_or_default()
            .into(),
        icon: openweather_icon(weather["icon"].as_str().unwrap_or_default()),
        feels_like: main["feels_like"].as_f64(),
        humidity: main["humidity"].as_f64(),
        wind_ms: current["wind"]["speed"]
            .as_f64()
            .map(|value| if imperial { value * 0.44704 } else { value }),
        wind_degrees: current["wind"]["deg"].as_f64(),
        pressure_hpa: main["pressure"].as_f64(),
        visibility_m: current["visibility"].as_f64(),
        clouds: current["clouds"]["all"].as_f64(),
        sunrise: current["sys"]["sunrise"].as_i64(),
        sunset: current["sys"]["sunset"].as_i64(),
        utc_offset: offset,
        today,
        hourly,
        daily,
    })
}

fn daily_icon(icons: &[WeatherIcon]) -> WeatherIcon {
    use WeatherIcon::*;
    let rank = |icon| match icon {
        Thunder => 7,
        Snow => 6,
        Showers | SunRain => 5,
        Fog => 3,
        Cloud => 2,
        PartlyCloudy => 1,
        _ => 0,
    };
    let mut counts = Vec::<(WeatherIcon, usize)>::new();
    for &icon in icons {
        if let Some((_, count)) = counts.iter_mut().find(|(known, _)| *known == icon) {
            *count += 1;
        } else {
            counts.push((icon, 1));
        }
    }
    let worst = counts
        .iter()
        .max_by_key(|(icon, count)| (rank(*icon), *count));
    if let Some((icon, n)) = worst
        && *n >= 2
        && rank(*icon) >= 5
    {
        *icon
    } else {
        counts
            .into_iter()
            .rev()
            .max_by_key(|(_, count)| *count)
            .map_or(Unknown, |(icon, _)| icon)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn weather_fields_and_cadence_match_the_reference() {
        let first = 1_800_028_800_i64;
        let now = first + 20 * 3600 + 10 * 60;
        let hours: Vec<_> = (0..60).map(|i| first + i * 3600).collect();
        let mut codes = vec![3; 60];
        codes[24] = 0;
        let mut daylight = vec![1; 60];
        daylight[24] = 0;
        let forecast:WeatherForecast=serde_json::from_value(json!({
            "utc_offset_seconds":28800,
            "current":{"time":now,"temperature_2m":-1.2,"weather_code":3,"is_day":0,"visibility":12000,
                "relative_humidity_2m":75,"apparent_temperature":-4.7,"pressure_msl":1036.5,"cloud_cover":81,
                "wind_speed_10m":1.19,"wind_direction_10m":320},
            "hourly":{"time":hours,"temperature_2m":vec![-2.0;60],"weather_code":codes,
                "precipitation_probability":vec![30;60],"is_day":daylight},
            "daily":{"time":[first,first+86400],"temperature_2m_min":[-4.0,null],"temperature_2m_max":[1.0,2.0],
                "weather_code":[45,3],"sunrise":[first+447*60],"sunset":[first+1022*60]},
        })).unwrap();
        let report = forecast.report(now).unwrap();
        assert_eq!(report.condition, "阴");
        assert_eq!(report.visibility_m, Some(12000.0));
        assert_eq!(report.pressure_hpa, Some(1036.5));
        assert_eq!(report.today_range(), Some((-4.0, 1.0)));
        assert_eq!(report.daily.len(), 1);
        assert_eq!(report.daily[0].icon, WeatherIcon::Fog);
        assert_eq!(report.hourly.len(), 8);
        assert_eq!(report.hourly[0].time, first + 21 * 3600);
        assert_eq!(report.hourly[1].icon, WeatherIcon::Moon);
        assert_eq!(report.hourly[1].precipitation, Some(0.3));
        assert_eq!(report.sunrise, Some(first + 447 * 60));
    }

    #[test]
    fn openweather_aggregates_provider_temperatures_and_preserves_night_icons() {
        let now = 1_800_000_000;
        let current = json!({"main":{"temp":31.0,"temp_min":29.5,"temp_max":32.5},
            "weather":[{"description":"晴","icon":"01n"}],"wind":{"speed":2.0,"deg":315}});
        let forecast = json!({"city":{"timezone":0},"list":[
            {"dt":now+600,"main":{"temp":30.0,"temp_min":28.0,"temp_max":33.0},"weather":[{"icon":"01n"}]},
            {"dt":now+11400,"main":{"temp":34.0},"weather":[{"icon":"10d"}]}
        ]});
        let report = parse_openweather(&current, Some(&forecast), now, true).unwrap();
        assert_eq!(report.hourly[0].icon, WeatherIcon::Moon);
        assert_eq!(report.wind_ms, Some(0.89408));
        assert_eq!(report.today_range(), Some((28.0, 34.0)));
        assert!(
            parse_openweather(&current, None, now, false)
                .unwrap()
                .daily
                .is_empty()
        );
    }

    #[test]
    fn missing_weather_fields_are_neither_zero_nor_clear() {
        assert!(WeatherSnapshot::from_open_meteo_json(r#"{"current":{}}"#).is_err());
        let forecast: WeatherForecast =
            serde_json::from_str(r#"{"current":{"time":1800000000,"temperature_2m":0.0}}"#)
                .unwrap();
        let report = forecast.report(1_800_000_000).unwrap();
        assert_eq!(report.temperature, 0.0);
        assert_eq!(report.icon, WeatherIcon::Unknown);
        assert_eq!(report.visibility_m, None);
        assert!(report.today_range().is_none());
    }
}
