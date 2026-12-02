//! In-memory stock, all-or-nothing reservations, idempotent per order:
//! reserving the same order twice (a redelivered message) holds stock once.
//!
//! Process-local. A restarted worker starts from the configured stock again;
//! the API's compare-and-set transition is what keeps a redelivery from
//! changing an order twice, not this.

use std::collections::BTreeMap;

use crate::messages::Line;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReserveResult {
    Reserved,
    OutOfStock,
}

pub fn default_stock() -> BTreeMap<String, u64> {
    [("WIDGET", 1_000_000), ("GADGET", 1_000_000), ("GIZMO", 1_000_000), ("DOOHICKEY", 1_000_000), ("RARE-ITEM", 0)]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect()
}

#[derive(Debug, Clone, Default)]
pub struct Inventory {
    stock: BTreeMap<String, u64>,
    held: BTreeMap<String, Vec<Line>>,
}

impl Inventory {
    pub fn new(stock: BTreeMap<String, u64>) -> Self {
        Self { stock, held: BTreeMap::new() }
    }

    pub fn available(&self, sku: &str) -> u64 {
        self.stock.get(sku).copied().unwrap_or(0)
    }

    pub fn reserve(&mut self, order_id: &str, lines: &[Line]) -> ReserveResult {
        if self.held.contains_key(order_id) {
            return ReserveResult::Reserved;
        }
        if lines.iter().any(|l| self.available(&l.sku) < l.quantity) {
            return ReserveResult::OutOfStock;
        }
        for l in lines {
            let left = self.available(&l.sku) - l.quantity;
            self.stock.insert(l.sku.clone(), left);
        }
        self.held.insert(order_id.to_string(), lines.to_vec());
        ReserveResult::Reserved
    }

    /// Give back an order's stock. False if it held none.
    pub fn release(&mut self, order_id: &str) -> bool {
        let Some(held) = self.held.remove(order_id) else {
            return false;
        };
        for l in held {
            let back = self.available(&l.sku) + l.quantity;
            self.stock.insert(l.sku, back);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(sku: &str, quantity: u64) -> Line {
        Line { sku: sku.into(), quantity }
    }

    #[test]
    fn reserve_is_all_or_nothing_and_idempotent() {
        let mut inv = Inventory::new([("A".to_string(), 5), ("B".to_string(), 1)].into());
        assert_eq!(inv.reserve("o1", &[line("A", 2), line("B", 2)]), ReserveResult::OutOfStock);
        assert_eq!(inv.available("A"), 5, "nothing held on failure");
        assert_eq!(inv.reserve("o1", &[line("A", 2)]), ReserveResult::Reserved);
        assert_eq!(inv.reserve("o1", &[line("A", 2)]), ReserveResult::Reserved);
        assert_eq!(inv.available("A"), 3, "held once");
        assert!(inv.release("o1"));
        assert!(!inv.release("o1"));
        assert_eq!(inv.available("A"), 5);
    }
}
