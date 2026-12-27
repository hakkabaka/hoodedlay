//! Asking prices in the fetched sample only. Stack size alone doesn't
//! establish whether a seller priced a whole stack or a single unit.
use std::collections::BTreeMap;

use crate::trade::Listing;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Sample {
    pub currency: String,
    pub stack: u32,
    pub count: usize,
    pub low: f64,
    pub median: f64,
}

pub(super) fn summarize(listings: &[Listing]) -> Vec<Sample> {
    let mut groups = BTreeMap::<_, Vec<f64>>::new();
    for listing in listings {
        let Some(p) = &listing.listing.price else {
            continue;
        };
        let stack = listing.item.stack_size.unwrap_or(1);
        if stack > 0 && p.amount.is_finite() && p.amount > 0.0 && !p.currency.is_empty() {
            groups
                .entry((&p.currency, stack))
                .or_default()
                .push(p.amount);
        }
    }
    let mut samples: Vec<_> = groups
        .into_iter()
        .map(|((currency, stack), mut amounts)| {
            amounts.sort_unstable_by(f64::total_cmp);
            let count = amounts.len();
            let lower = amounts[(count - 1) / 2];
            Sample {
                currency: currency.clone(),
                stack,
                count,
                low: amounts[0],
                median: lower + (amounts[count / 2] - lower) / 2.0,
            }
        })
        .collect();
    samples.sort_by_key(|s| std::cmp::Reverse(s.count));
    samples
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_stacks_and_currencies_separate_and_skips_missing_prices() {
        let listing = |amount: f64, currency: &str, stack: u32| -> Listing {
            serde_json::from_value(serde_json::json!({
                "listing": {"price": {"amount": amount, "currency": currency}},
                "item": {"stackSize": stack}
            }))
            .unwrap()
        };
        let mut missing = listing(1.0, "ex", 1);
        missing.listing.price = None;
        let samples = summarize(&[
            listing(10.0, "ex", 1),
            listing(2.0, "ex", 1),
            listing(6.0, "ex", 1),
            listing(1.0, "div", 1),
            listing(2.0, "div", 1),
            listing(4.0, "ex", 10),
            listing(0.0, "ex", 1),
            missing,
        ]);
        assert_eq!(samples.len(), 3);
        assert_eq!(
            (samples[0].count, samples[0].low, samples[0].median),
            (3, 2.0, 6.0)
        );
        assert_eq!(samples[1].median, 1.5);
        assert_eq!(samples[2].stack, 10);
    }
}
