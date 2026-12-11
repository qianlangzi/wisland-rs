use serde::Deserialize;

/// Current conditions from an Open-Meteo response requested with `timeformat=unixtime`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct WeatherSnapshot {
    #[serde(rename = "time")]
    pub observed_at: i64,
    #[serde(rename = "temperature_2m")]
    pub temperature: f64,
    pub apparent_temperature: Option<f64>,
    pub relative_humidity_2m: Option<f64>,
    pub wind_speed_10m: Option<f64>,
    pub weather_code: u8,
}

impl WeatherSnapshot {
    pub fn from_open_meteo_json(raw: &str) -> Result<Self, serde_json::Error> {
        #[derive(Deserialize)]
        struct Forecast {
            current: WeatherSnapshot,
        }

        Ok(serde_json::from_str::<Forecast>(raw)?.current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_current_conditions_and_preserves_missing_values() {
        let snapshot = WeatherSnapshot::from_open_meteo_json(
            r#"{"current":{"time":1700000000,"temperature_2m":-2.5,"weather_code":71,"relative_humidity_2m":80}}"#,
        ).unwrap();
        assert_eq!(snapshot.observed_at, 1_700_000_000);
        assert_eq!(snapshot.temperature, -2.5);
        assert_eq!(snapshot.weather_code, 71);
        assert_eq!(snapshot.relative_humidity_2m, Some(80.0));
        assert_eq!(snapshot.apparent_temperature, None);
        assert!(WeatherSnapshot::from_open_meteo_json(r#"{"current":{}}"#).is_err());
    }
}
