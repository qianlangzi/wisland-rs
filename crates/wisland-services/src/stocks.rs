use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub struct StockQuote {
    pub code: String,
    pub sym: String,
    pub name: String,
    pub price: f64,
    pub prev_close: f64,
    pub change: f64,
    pub pct: f64,
    pub market: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockSearchHit {
    pub code: String,
    pub name: String,
    pub market: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StockAlert {
    pub code: String,
    pub name: String,
    pub pct: f64,
    pub text: String,
}

pub fn normalize_stock_code(code: &str) -> Option<(String, &'static str)> {
    normalize_code(code)
}

fn normalize_code(code: &str) -> Option<(String, &'static str)> {
    let code = code.trim();
    let prefix = code.get(..2)?.to_ascii_lowercase();
    let symbol = &code[2..];
    let (symbol, market) = match prefix.as_str() {
        "sh" | "sz" | "bj" | "hk" if symbol.bytes().all(|byte| byte.is_ascii_digit()) => {
            (symbol.to_owned(), if prefix == "hk" { "hk" } else { "a" })
        }
        "us" => {
            let symbol = symbol.split('.').next()?;
            if !symbol
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            {
                return None;
            }
            (symbol.to_ascii_uppercase(), "us")
        }
        _ => return None,
    };
    (!symbol.is_empty()).then(|| (format!("{prefix}{symbol}"), market))
}

pub fn parse_tencent_quote_line(line: &str) -> Option<StockQuote> {
    let line = line.trim().trim_end_matches(';').trim_end();
    let (key, body) = line.split_once('=')?;
    let (code, market) = normalize_code(key.trim_end().strip_prefix("v_")?)?;
    let fields: Vec<_> = body
        .trim()
        .strip_prefix('"')?
        .strip_suffix('"')?
        .split('~')
        .collect();
    let number = |index: usize| {
        let number: f64 = fields.get(index)?.trim().parse().ok()?;
        number.is_finite().then_some(number)
    };
    Some(StockQuote {
        code,
        sym: fields.get(2).copied().unwrap_or_default().to_string(),
        name: fields.get(1)?.to_string(),
        price: number(3)?,
        prev_close: number(4)?,
        change: number(31)?,
        pct: number(32)?,
        market: market.to_owned(),
    })
}

/// Emits at most one alert per code until the caller resets the set.
pub fn evaluate_alerts(
    quotes: &[StockQuote],
    pct_threshold: f64,
    alerted_codes: &mut BTreeSet<String>,
) -> Vec<StockAlert> {
    if !pct_threshold.is_finite() || pct_threshold <= 0.0 {
        return Vec::new();
    }
    quotes
        .iter()
        .filter(|quote| {
            quote.price.is_finite()
                && quote.price > 0.0
                && quote.pct.is_finite()
                && quote.pct.abs() >= pct_threshold
                && alerted_codes.insert(quote.code.clone())
        })
        .map(|quote| {
            let name = if quote.name.is_empty() {
                &quote.code
            } else {
                &quote.name
            };
            StockAlert {
                code: quote.code.clone(),
                name: name.clone(),
                pct: quote.pct,
                text: format!("{name} {:+.2}%", quote.pct),
            }
        })
        .collect()
}

#[derive(Debug, Clone)]
pub struct StockService {
    client: reqwest::Client,
}

impl StockService {
    pub fn new() -> Result<Self, reqwest::Error> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(6))
            .build()?;
        Ok(Self { client })
    }

    /// Fetches available quotes in watchlist order, skipping invalid or missing symbols.
    pub async fn fetch_quotes(
        &self,
        watchlist: &[impl AsRef<str>],
    ) -> Result<Vec<StockQuote>, reqwest::Error> {
        let codes: Vec<_> = watchlist
            .iter()
            .filter_map(|entry| normalize_code(entry.as_ref()).map(|(code, _)| code))
            .collect();
        let mut result = Vec::new();
        for batch in codes.chunks(50) {
            let url = format!("https://qt.gtimg.cn/q={}", batch.join(","));
            let response = self
                .client
                .get(url)
                .send()
                .await?
                .error_for_status()?
                .bytes()
                .await?;
            let quotes: BTreeMap<_, _> = decode_quote_body(&response)
                .split(';')
                .filter_map(parse_tencent_quote_line)
                .map(|quote| (quote.code.clone(), quote))
                .collect();
            result.extend(batch.iter().filter_map(|code| quotes.get(code).cloned()));
        }
        Ok(result)
    }

    pub async fn search(&self, query: &str) -> Result<Vec<StockSearchHit>, reqwest::Error> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let response = self
            .client
            .get("https://smartbox.gtimg.cn/s3/")
            .query(&[("v", "2"), ("t", "all"), ("c", "1"), ("q", q)])
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?;
        let text = decode_quote_body(&response);
        Ok(parse_smartbox_search(&text))
    }

    pub async fn fetch_minute(
        &self,
        code: &str,
        sym_hint: Option<&str>,
    ) -> Result<Vec<f32>, reqwest::Error> {
        let Some((norm, market)) = normalize_code(code) else {
            return Ok(Vec::new());
        };
        let path = match market {
            "us" => "UsMinute",
            "hk" => "hkMinute",
            _ => "minute",
        };
        let key = if market == "us" {
            let sym = match sym_hint.filter(|s| s.contains('.')) {
                Some(s) => s.to_owned(),
                None => self
                    .fetch_quotes(&[norm.as_str()])
                    .await
                    .ok()
                    .and_then(|v| v.into_iter().next())
                    .map(|q| q.sym)
                    .unwrap_or_default(),
            };
            if sym.contains('.') {
                format!("us{sym}")
            } else {
                format!("{norm}.OQ")
            }
        } else {
            norm
        };
        let url = format!("https://web.ifzq.gtimg.cn/appstock/app/{path}/query");
        let payload: serde_json::Value = self
            .client
            .get(url)
            .query(&[("code", key.as_str())])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(parse_minute_prices(&payload))
    }
}

fn decode_unicode_escapes(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && i + 5 < bytes.len()
            && bytes[i + 1] == b'u'
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 2..i + 6])
            && let Ok(code) = u32::from_str_radix(hex, 16)
            && let Some(ch) = char::from_u32(code)
        {
            out.push(ch);
            i += 6;
            continue;
        }
        let ch = raw[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub fn parse_smartbox_search(text: &str) -> Vec<StockSearchHit> {
    let body = text
        .split_once('=')
        .map(|(_, rhs)| rhs)
        .unwrap_or(text)
        .trim()
        .trim_end_matches(';')
        .trim()
        .trim_matches('"');
    let decoded = decode_unicode_escapes(body);
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for item in decoded.split('^') {
        let fields: Vec<_> = item.split('~').collect();
        if fields.len() < 3 {
            continue;
        }
        let prefix = fields[0].to_ascii_lowercase();
        if !matches!(prefix.as_str(), "sh" | "sz" | "bj" | "hk" | "us") {
            continue;
        }
        let raw_code = format!("{prefix}{}", fields[1]);
        let Some((code, market)) = normalize_code(&raw_code) else {
            continue;
        };
        if seen.insert(code.clone()) {
            out.push(StockSearchHit {
                code,
                name: fields[2].trim().to_owned(),
                market: market.to_owned(),
            });
        }
    }
    out
}

pub fn parse_minute_prices(payload: &serde_json::Value) -> Vec<f32> {
    let Some(data) = payload.get("data").and_then(|v| v.as_object()) else {
        return Vec::new();
    };
    let Some((_, block)) = data.iter().next() else {
        return Vec::new();
    };
    let Some(rows) = block
        .get("data")
        .and_then(|d| d.get("data"))
        .and_then(|v| v.as_array())
    else {
        return Vec::new();
    };
    rows.iter()
        .filter_map(|row| {
            let line = row.as_str()?;
            let price = line.split_whitespace().nth(1)?.parse::<f32>().ok()?;
            price.is_finite().then_some(price)
        })
        .collect()
}

fn decode_quote_body(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.trim_start_matches('\u{feff}').into();
    }
    #[cfg(windows)]
    if let Some(text) = decode_gbk(bytes) {
        return text.into();
    }
    String::from_utf8_lossy(bytes)
}

#[cfg(windows)]
fn decode_gbk(bytes: &[u8]) -> Option<String> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MultiByteToWideChar(
            code_page: u32,
            flags: u32,
            input: *const u8,
            input_len: i32,
            output: *mut u16,
            output_len: i32,
        ) -> i32;
    }

    const GBK: u32 = 936;
    let input_len = i32::try_from(bytes.len()).ok()?;
    let mut wide = vec![0; bytes.len()];
    let written = unsafe {
        MultiByteToWideChar(
            GBK,
            0,
            bytes.as_ptr(),
            input_len,
            wide.as_mut_ptr(),
            input_len,
        )
    };
    (written > 0).then(|| String::from_utf16_lossy(&wide[..written as usize]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(code: &str, name: &str, symbol: &str, change: &str, pct: &str) -> String {
        let mut fields = [""; 35];
        fields[..5].copy_from_slice(&["1", name, symbol, "123.45", "120.00"]);
        fields[31] = change;
        fields[32] = pct;
        format!(" v_{code}=\"{}\";\r\n", fields.join("~"))
    }

    #[test]
    fn parses_tencent_quotes_for_each_market() {
        for (key, code, symbol, name, market) in [
            ("sh000001", "sh000001", "000001", "上证指数", "a"),
            ("sz399001", "sz399001", "399001", "深证成指", "a"),
            ("hk00700", "hk00700", "00700", "腾讯控股", "hk"),
            ("usAAPL.OQ", "usAAPL", "AAPL.OQ", "苹果", "us"),
        ] {
            let quote =
                parse_tencent_quote_line(&response(key, name, symbol, "3.45", "2.88")).unwrap();
            assert_eq!(
                quote,
                StockQuote {
                    code: code.into(),
                    sym: symbol.into(),
                    name: name.into(),
                    market: market.into(),
                    price: 123.45,
                    prev_close: 120.0,
                    change: 3.45,
                    pct: 2.88,
                }
            );
        }
    }

    #[test]
    fn rejects_missing_and_invalid_quotes() {
        assert!(parse_tencent_quote_line("v_sh000001=\"\";").is_none());
        assert!(
            parse_tencent_quote_line(&response("hk00700", "Tencent", "00700", "3.45", "NaN"))
                .is_none()
        );
    }

    #[test]
    fn alerts_at_threshold_in_both_directions_and_deduplicates() {
        let up =
            parse_tencent_quote_line(&response("usAAPL", "Apple", "AAPL", "3.45", "3")).unwrap();
        let down =
            parse_tencent_quote_line(&response("hk00700", "Tencent", "00700", "-3.45", "-4"))
                .unwrap();
        let small = parse_tencent_quote_line(&response("sh000001", "Index", "000001", "1", "2.99"))
            .unwrap();
        let quotes = [up.clone(), down, small, up];
        let mut seen = BTreeSet::new();

        assert!(evaluate_alerts(&quotes, 0.0, &mut seen).is_empty());
        let alerts = evaluate_alerts(&quotes, 3.0, &mut seen);
        assert_eq!(alerts.len(), 2);
        assert_eq!(alerts[0].text, "Apple +3.00%");
        assert_eq!(alerts[1].text, "Tencent -4.00%");
        assert_eq!(seen, BTreeSet::from(["hk00700".into(), "usAAPL".into()]));
        assert!(evaluate_alerts(&quotes, 3.0, &mut seen).is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn decodes_gbk_quote_names() {
        let raw = response("hk00700", "Tencent", "00700", "3.45", "2.88");
        let offset = raw.find("Tencent").unwrap();
        let mut bytes = raw.into_bytes();
        bytes.splice(offset..offset + "Tencent".len(), [0xcc, 0xda, 0xd1, 0xb6]);
        let quote = parse_tencent_quote_line(&decode_quote_body(&bytes)).unwrap();
        assert_eq!(quote.name, "腾讯");
    }

    #[test]
    fn parses_smartbox_search_and_minute_prices() {
        let raw = r#"v_hint="sh~600519~\u8d35\u5dde\u8305\u53f0~gzmt~GP-A^us~QQQ.OQ~Nasdaq~qqq~ETF";"#;
        let hits = parse_smartbox_search(raw);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].code, "sh600519");
        assert_eq!(hits[0].name, "贵州茅台");
        assert_eq!(hits[0].market, "a");
        assert_eq!(hits[1].code, "usQQQ");
        assert_eq!(hits[1].market, "us");

        let minute_json = serde_json::json!({
            "data": {
                "usQQQ.OQ": {
                    "data": {
                        "data": ["0930 638.50 100", "0931 639.25 200", "bad"]
                    }
                }
            }
        });
        assert_eq!(parse_minute_prices(&minute_json), vec![638.50, 639.25]);
    }
}
