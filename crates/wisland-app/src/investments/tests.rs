use super::editor::{parse_strategies, strategy_entry};
use super::view::details;
use super::*;
use crate::plans::Cycle;
use wisland_render::FundWatchView;
#[test]
fn watchlist_merges_explicit_funds_and_plans_without_stock_rows() {
    let p = Portfolio {
        watched_funds: vec!["000001".into(), "000002".into()],
        plans: ["000002", "000003", "sh600000"]
            .map(|code| {
                Plan::from_fields(code.into(), Cycle::Once, "10", "2026-01-01", "", "").unwrap()
            })
            .into(),
        ..Default::default()
    };
    let rows = p.fund_watchlist_rows(&FundWatchView::default());
    assert_eq!(
        rows.iter().map(|r| r.code.as_str()).collect::<Vec<_>>(),
        ["000001", "000002", "000003"]
    );
}

#[test]
fn upcoming_plan_does_not_hide_or_inflate_current_holdings() {
    let actual = Plan::from_fields(
        "000001".into(),
        Cycle::Confirmed,
        "100",
        "2026-02-01",
        "100",
        "",
    )
    .unwrap();
    let future =
        Plan::from_fields("000001".into(), Cycle::Weekly, "50", "2026-03-01", "0", "").unwrap();
    let mut p = Portfolio {
        plans: vec![actual, future],
        ..Default::default()
    };
    p.prices.insert(
        "000001".into(),
        Some(History {
            name: "测试基金".into(),
            days: [(
                "2026-02-02".parse().unwrap(),
                investment_prices::DailyPrice {
                    micros: 1_050_000,
                    distribution: false,
                },
            )]
            .into(),
        }),
    );
    let mut view = Investments::default();
    p.render(&mut view);
    assert_eq!(view.watch.len(), 1);
    assert_eq!(view.watch[0].metric, "+5.00%");
    assert!(view.watch[0].subtitle.contains("待生效"));
}

#[test]
fn private_view_excludes_cash_and_quantity_even_in_detail_text() {
    let actual = Plan::from_fields(
        "000001".into(),
        Cycle::Confirmed,
        "867.52",
        "2026-02-01",
        "300.123456",
        "",
    )
    .unwrap();
    let h = History {
        name: "隐私测试".into(),
        days: [(
            "2026-02-02".parse().unwrap(),
            investment_prices::DailyPrice {
                micros: 2_000_000,
                distribution: false,
            },
        )]
        .into(),
    };
    let mut p = Portfolio::default();
    p.plans.push(actual.clone());
    p.prices.insert(actual.code.clone(), Some(h.clone()));
    let mut v = Investments::default();
    p.render(&mut v);
    assert_eq!(v.watch.len(), 1);
    assert!(v.watch[0].metric.contains('%'));
    let hidden = format!("{v:?} {}", details(&actual, Some(&h), false));
    for s in ["867.52", "300.123456", "600.25", "-267.27"] {
        assert!(!hidden.contains(s));
    }
    p.visible_until = Some(Instant::now() + Duration::from_secs(30));
    p.render(&mut v);
    assert!(v.watch[0].amount.contains("600.25"));
}

#[test]
fn form_preserves_all_cycles_end_dates_and_explicit_units() {
    let today = "2026-12-23".parse().unwrap();
    let mut plans = Vec::new();
    for (i, cycle) in Cycle::ALL.into_iter().enumerate() {
        let end = if cycle.recurring() { "2026-12-31" } else { "" };
        let mut p =
            Plan::from_fields(format!("{i:06}"), cycle, "100", "2026-01-01", "0.15", end).unwrap();
        if cycle == Cycle::Sell {
            p.units = Some(12345678);
        }
        plans.push(p);
    }
    let mut entries: Vec<_> = plans.iter().map(strategy_entry).collect();
    assert_eq!(parse_strategies(&entries, today).unwrap(), plans);
    entries.push(entries[0].clone());
    assert!(parse_strategies(&entries, today).is_err());
}

#[test]
fn foreign_currency_is_never_summed_as_yuan_or_with_missing_quotes() {
    let mut p = Portfolio {
        visible_until: Some(Instant::now() + Duration::from_secs(30)),
        ..Default::default()
    };
    let mut v = Investments::default();
    for code in ["usABC", "hk00001"] {
        p.plans.push(
            Plan::from_fields(code.into(), Cycle::Once, "100", "2026-01-01", "", "").unwrap(),
        );
        p.render(&mut v);
        assert_eq!(v.summary.total_value, "--");
        p.prices.insert(
            code.into(),
            Some(History {
                name: code.into(),
                days: [(
                    "2026-01-01".parse().unwrap(),
                    investment_prices::DailyPrice {
                        micros: 1000000,
                        distribution: false,
                    },
                )]
                .into(),
            }),
        );
        p.render(&mut v);
        if code == "usABC" {
            assert_eq!(v.summary.total_value, "$100.00");
        }
    }
    assert_eq!(v.summary.total_value, "多币种");
    assert_eq!(v.summary.total_profit, "--");
    assert!(v.summary.total_pct.is_empty());
}

#[test]
fn quick_import_without_shares_and_sell_reduce_holding_cleanly() {
    let imported = Plan::from_fields(
        "000001".into(),
        Cycle::Confirmed,
        "1000",
        "2026-02-01",
        "",
        "",
    )
    .unwrap();
    let sell =
        Plan::from_fields("000001".into(), Cycle::Sell, "550", "2026-02-02", "0", "").unwrap();
    let h = History {
        name: "减仓测试".into(),
        days: [
            (
                "2026-02-01".parse().unwrap(),
                investment_prices::DailyPrice {
                    micros: 1_000_000,
                    distribution: false,
                },
            ),
            (
                "2026-02-02".parse().unwrap(),
                investment_prices::DailyPrice {
                    micros: 1_100_000,
                    distribution: false,
                },
            ),
        ]
        .into(),
    };
    let mut p = Portfolio {
        plans: vec![imported, sell],
        ..Default::default()
    };
    p.prices.insert("000001".into(), Some(h));
    p.visible_until = Some(Instant::now() + Duration::from_secs(30));
    let mut v = Investments::default();
    p.render(&mut v);
    assert_eq!(v.watch.len(), 1);
    // Imported 1000 @ 1.00 = 1000 units; sold 550 @ 1.10 = 500 units -> 500 units left = 550 value, net paid = 450, profit = +100
    assert_eq!(v.watch[0].amount, "¥550.00");
    assert_eq!(v.watch[0].detail, "¥+100.00");
    assert_eq!(v.summary.total_value, "¥550.00");
    assert_eq!(v.summary.today_profit, "+100.00");
}
