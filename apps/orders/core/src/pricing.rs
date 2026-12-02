//! Pricing in integer cents. No floating point ever reaches a stored amount.
//!
//! Quantity discounts are MARGINAL: units 1-9 at full price, units 10-49 at the
//! first tier, and so on, like income-tax brackets. Whole-quantity tiers (every
//! unit at the best tier reached) make buying one more unit cheaper at each
//! boundary -- 49 units at 5% off cost more than 50 at 10% off. The property
//! test "net line total never decreases as quantity grows" exists for that.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiscountTier {
    /// First unit (1-based) this tier's rate applies to.
    pub min_quantity: u64,
    /// Discount in basis points (1/100 of a percent).
    pub bps: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PricingPolicy {
    pub tiers: Vec<DiscountTier>,
    /// Tax rate in basis points, applied to the discounted amount.
    pub tax_bps: u64,
}

impl Default for PricingPolicy {
    fn default() -> Self {
        Self {
            tiers: vec![
                DiscountTier { min_quantity: 10, bps: 500 },
                DiscountTier { min_quantity: 50, bps: 1000 },
                DiscountTier { min_quantity: 100, bps: 1500 },
            ],
            tax_bps: 825,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineInput {
    pub sku: String,
    pub quantity: u64,
    pub unit_price_cents: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PricedLine {
    pub sku: String,
    pub quantity: u64,
    pub unit_price_cents: u64,
    pub gross_cents: u64,
    pub discount_cents: u64,
    pub net_cents: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PricedOrder {
    pub lines: Vec<PricedLine>,
    pub subtotal_cents: u64,
    pub discount_cents: u64,
    pub tax_cents: u64,
    pub total_cents: u64,
}

/// round(numerator / denominator), halves rounded up. Non-negative integers only.
pub fn round_half_up(numerator: u64, denominator: u64) -> u64 {
    (2 * numerator + denominator) / (2 * denominator)
}

pub fn line_discount_cents(quantity: u64, unit_price_cents: u64, tiers: &[DiscountTier]) -> u64 {
    let mut sorted = tiers.to_vec();
    sorted.sort_by_key(|t| t.min_quantity);
    // Sum of (units in band x band rate), so a single floor at the end.
    let mut weighted_bps = 0;
    for (i, tier) in sorted.iter().enumerate() {
        let lo = tier.min_quantity;
        let hi = sorted.get(i + 1).map_or(u64::MAX, |next| next.min_quantity);
        let units = (quantity.min(hi - 1) + 1).saturating_sub(lo);
        weighted_bps += units * tier.bps;
    }
    weighted_bps * unit_price_cents / 10_000
}

pub fn price_line(line: &LineInput, policy: &PricingPolicy) -> PricedLine {
    let gross_cents = line.quantity * line.unit_price_cents;
    let discount_cents = line_discount_cents(line.quantity, line.unit_price_cents, &policy.tiers);
    PricedLine {
        sku: line.sku.clone(),
        quantity: line.quantity,
        unit_price_cents: line.unit_price_cents,
        gross_cents,
        discount_cents,
        net_cents: gross_cents - discount_cents,
    }
}

pub fn tax_cents(taxable_cents: u64, tax_bps: u64) -> u64 {
    round_half_up(taxable_cents * tax_bps, 10_000)
}

pub fn price_order(lines: &[LineInput], policy: &PricingPolicy) -> PricedOrder {
    let priced: Vec<PricedLine> = lines.iter().map(|l| price_line(l, policy)).collect();
    let subtotal_cents = priced.iter().map(|l| l.gross_cents).sum::<u64>();
    let discount_cents = priced.iter().map(|l| l.discount_cents).sum::<u64>();
    let taxable = subtotal_cents - discount_cents;
    let tax = tax_cents(taxable, policy.tax_bps);
    PricedOrder {
        lines: priced,
        subtotal_cents,
        discount_cents,
        tax_cents: tax,
        total_cents: subtotal_cents - discount_cents + tax,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prng::Prng;

    fn line(quantity: u64, unit: u64) -> LineInput {
        LineInput { sku: "WIDGET".into(), quantity, unit_price_cents: unit }
    }

    #[test]
    fn below_first_tier_has_no_discount() {
        let p = price_line(&line(9, 1000), &PricingPolicy::default());
        assert_eq!((p.gross_cents, p.discount_cents, p.net_cents), (9000, 0, 9000));
    }

    #[test]
    fn discount_is_marginal() {
        // units 10..=12 at 5%: 3 * 1000 * 0.05 = 150
        assert_eq!(line_discount_cents(12, 1000, &PricingPolicy::default().tiers), 150);
        // units 10..=49 at 5% (40 units) + unit 50 at 10%: 2000 + 100
        assert_eq!(line_discount_cents(50, 1000, &PricingPolicy::default().tiers), 2100);
    }

    #[test]
    fn fifty_units_never_cost_less_than_forty_nine() {
        let p = PricingPolicy::default();
        assert!(price_line(&line(50, 1299), &p).net_cents > price_line(&line(49, 1299), &p).net_cents);
    }

    #[test]
    fn tax_is_on_the_discounted_amount_rounded_half_up() {
        // 20 * 1000 = 20000 gross; discount units 10..=20 (11) at 5% = 550; taxable 19450
        // tax 19450 * 8.25% = 1604.625 -> 1605
        let o = price_order(&[line(20, 1000)], &PricingPolicy::default());
        assert_eq!(o.discount_cents, 550);
        assert_eq!(o.tax_cents, 1605);
        assert_eq!(o.total_cents, 20000 - 550 + 1605);
    }

    #[test]
    fn round_half_up_rounds_halves_up() {
        assert_eq!(round_half_up(5, 10), 1);
        assert_eq!(round_half_up(4, 10), 0);
        assert_eq!(round_half_up(15, 10), 2);
        assert_eq!(round_half_up(149, 100), 1);
    }

    #[test]
    fn property_net_never_decreases_as_quantity_grows() {
        let p = PricingPolicy::default();
        let mut rng = Prng::new(42);
        for _ in 0..200 {
            let unit = rng.int(1, 100_000);
            let mut last = 0;
            for q in 1..=150 {
                let net = price_line(&line(q, unit), &p).net_cents;
                assert!(net >= last, "q={q} unit={unit}: {net} < {last}");
                last = net;
            }
        }
    }

    #[test]
    fn property_totals_add_up() {
        let p = PricingPolicy::default();
        let mut rng = Prng::new(7);
        for _ in 0..500 {
            let lines: Vec<LineInput> = (0..rng.int(1, 5)).map(|_| line(rng.int(1, 999), rng.int(1, 50_000))).collect();
            let o = price_order(&lines, &p);
            assert_eq!(o.subtotal_cents, o.lines.iter().map(|l| l.gross_cents).sum::<u64>());
            assert_eq!(o.total_cents, o.subtotal_cents - o.discount_cents + o.tax_cents);
            assert!(o.discount_cents <= o.subtotal_cents);
        }
    }
}
