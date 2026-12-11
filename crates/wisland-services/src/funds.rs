use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub struct FundQuote {
    pub code: String,
    pub name: String,
    pub nav: f64,
    pub est_nav: f64,
    pub est_pct: f64,
    pub updated_at: String,
}

pub fn parse_eastmoney_fund_jsonp(raw: &str) -> Option<FundQuote> {
    let raw = raw.trim().trim_start_matches('\u{feff}').trim_start();
    let body = raw
        .strip_prefix("jsonpgz")?
        .trim_start()
        .strip_prefix('(')?;
    let body = body
        .trim_end()
        .trim_end_matches(';')
        .trim_end()
        .strip_suffix(')')?;
    let data: Value = serde_json::from_str(body).ok()?;
    let number = |key: &str| {
        let field = data.get(key)?;
        let value = match field {
            Value::String(text) => text.trim().parse::<f64>().ok()?,
            _ => field.as_f64()?,
        };
        value.is_finite().then_some(value)
    };

    let nav = number("dwjz")?;
    let est_nav = number("gsz")?;
    if !positive(nav) || !positive(est_nav) {
        return None;
    }
    Some(FundQuote {
        code: data["fundcode"].as_str()?.to_owned(),
        name: data["name"].as_str()?.to_owned(),
        nav,
        est_nav,
        est_pct: number("gszzl")?,
        updated_at: data["gztime"].as_str()?.to_owned(),
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct FundHolding {
    pub code: String,
    pub name: String,
    pub shares: f64,
    pub cost_nav: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HoldingSummary {
    pub market_value: f64,
    pub cost_value: f64,
    pub pnl: f64,
    pub pnl_pct: f64,
}

/// Computes gain or loss as a percentage of cost; a zero cost basis gives 0%.
pub fn compute_holding_summary(holding: &FundHolding, current_nav: f64) -> HoldingSummary {
    let market_value = holding.shares * current_nav;
    let cost_value = holding.shares * holding.cost_nav;
    let pnl = market_value - cost_value;
    let pnl_pct = if cost_value == 0.0 {
        0.0
    } else {
        pnl / cost_value * 100.0
    };
    HoldingSummary {
        market_value,
        cost_value,
        pnl,
        pnl_pct,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SimPosition {
    pub code: String,
    pub shares: f64,
    pub avg_cost: f64,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct SimPortfolio {
    pub cash: f64,
    pub positions: Vec<SimPosition>,
}

fn positive(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

impl SimPortfolio {
    /// Spends cash at the given NAV and updates the share-weighted cost basis.
    pub fn buy(&mut self, code: &str, amount: f64, nav: f64) -> bool {
        if code.trim().is_empty()
            || !positive(amount)
            || !positive(nav)
            || !self.cash.is_finite()
            || amount > self.cash
        {
            return false;
        }
        let shares = amount / nav;
        if !positive(shares) {
            return false;
        }
        if let Some(position) = self
            .positions
            .iter_mut()
            .find(|position| position.code == code)
        {
            let total_shares = position.shares + shares;
            let avg_cost =
                position.avg_cost * (position.shares / total_shares) + amount / total_shares;
            if !positive(total_shares) || !positive(avg_cost) {
                return false;
            }
            position.shares = total_shares;
            position.avg_cost = avg_cost;
        } else {
            self.positions.push(SimPosition {
                code: code.to_owned(),
                shares,
                avg_cost: nav,
            });
        }
        self.cash -= amount;
        true
    }

    /// Credits the sale proceeds without changing the cost basis of remaining shares.
    pub fn sell(&mut self, code: &str, shares: f64, nav: f64) -> bool {
        if !positive(shares) || !positive(nav) {
            return false;
        }
        let Some(index) = self
            .positions
            .iter()
            .position(|position| position.code == code)
        else {
            return false;
        };
        let available_shares = self.positions[index].shares;
        let proceeds = shares * nav;
        let cash = self.cash + proceeds;
        if !positive(available_shares)
            || shares > available_shares
            || !positive(proceeds)
            || !cash.is_finite()
        {
            return false;
        }
        if shares == available_shares {
            self.positions.remove(index);
        } else {
            self.positions[index].shares -= shares;
        }
        self.cash = cash;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_eastmoney_jsonp() {
        let raw = r#"jsonpgz({"fundcode":"000001","name":"华夏成长","dwjz":"1.25","gsz":1.23,"gszzl":"-1.60","gztime":"2026-12-10 14:45"});"#;
        assert_eq!(
            parse_eastmoney_fund_jsonp(raw),
            Some(FundQuote {
                code: "000001".into(),
                name: "华夏成长".into(),
                nav: 1.25,
                est_nav: 1.23,
                est_pct: -1.6,
                updated_at: "2026-12-10 14:45".into(),
            })
        );
        assert!(parse_eastmoney_fund_jsonp(&raw.replace("-1.60", "NaN")).is_none());
        assert!(parse_eastmoney_fund_jsonp(&raw.replace("jsonpgz", "other")).is_none());
        assert!(parse_eastmoney_fund_jsonp("jsonpgz();").is_none());
    }

    #[test]
    fn computes_value_cost_and_return() {
        let mut holding = FundHolding {
            code: "000001".into(),
            name: "Growth Fund".into(),
            shares: 100.0,
            cost_nav: 2.0,
        };
        assert_eq!(
            compute_holding_summary(&holding, 2.5),
            HoldingSummary {
                market_value: 250.0,
                cost_value: 200.0,
                pnl: 50.0,
                pnl_pct: 25.0,
            }
        );
        assert_eq!(compute_holding_summary(&holding, 1.5).pnl_pct, -25.0);
        holding.cost_nav = 0.0;
        assert_eq!(compute_holding_summary(&holding, 2.5).pnl_pct, 0.0);
    }

    #[test]
    fn buys_and_sells_with_weighted_average_cost() {
        let mut portfolio = SimPortfolio {
            cash: 100.0,
            positions: Vec::new(),
        };
        assert!(portfolio.buy("000001", 60.0, 2.0));
        assert!(portfolio.buy("000001", 40.0, 4.0));
        assert_eq!(portfolio.cash, 0.0);
        assert_eq!(
            portfolio.positions,
            [SimPosition {
                code: "000001".into(),
                shares: 40.0,
                avg_cost: 2.5,
            }]
        );
        assert!(portfolio.sell("000001", 15.0, 3.0));
        assert_eq!(portfolio.cash, 45.0);
        assert_eq!(portfolio.positions[0].shares, 25.0);
        assert_eq!(portfolio.positions[0].avg_cost, 2.5);
        assert!(portfolio.sell("000001", 25.0, 4.0));
        assert_eq!(portfolio.cash, 145.0);
        assert!(portfolio.positions.is_empty());
    }

    #[test]
    fn rejected_trades_leave_the_portfolio_unchanged() {
        let mut portfolio = SimPortfolio {
            cash: 100.0,
            positions: Vec::new(),
        };
        assert!(portfolio.buy("000001", 60.0, 2.0));
        let before = portfolio.clone();
        assert!(!portfolio.buy("000001", 41.0, 2.0));
        assert!(!portfolio.buy("000001", 1.0, 0.0));
        assert!(!portfolio.buy("000001", f64::NAN, 2.0));
        assert!(!portfolio.sell("000001", 31.0, 2.0));
        assert!(!portfolio.sell("000002", 1.0, 2.0));
        assert!(!portfolio.sell("000001", -1.0, 2.0));
        assert_eq!(portfolio, before);
    }
}
