//! Order types shared by the native strategy form and the portfolio model.
//! JSON persists variant names. The form uses the historical display order.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum Cycle {
    Confirmed,
    Once,
    Sell,
    Weekly,
    Monthly,
    Daily,
}
impl Cycle {
    pub const ALL: [Self; 6] = [
        Self::Confirmed,
        Self::Once,
        Self::Sell,
        Self::Weekly,
        Self::Monthly,
        Self::Daily,
    ];
    pub fn recurring(self) -> bool {
        matches!(self, Self::Daily | Self::Weekly | Self::Monthly)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Confirmed => "快捷导入持仓",
            Self::Once => "单次买入",
            Self::Sell => "单次卖出",
            Self::Weekly => "每周定投",
            Self::Monthly => "每月定投",
            Self::Daily => "每日定投",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Confirmed => "持仓",
            Self::Once => "买入",
            Self::Sell => "卖出",
            Self::Weekly => "周定投",
            Self::Monthly => "月定投",
            Self::Daily => "日定投",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strategy_indices_and_stored_names_remain_compatible() {
        let names = ["Confirmed", "Once", "Sell", "Weekly", "Monthly", "Daily"];
        for (index, cycle) in Cycle::ALL.into_iter().enumerate() {
            assert_eq!(cycle as usize, index);
            assert_eq!(serde_json::to_value(cycle).unwrap(), names[index]);
        }
    }
}
