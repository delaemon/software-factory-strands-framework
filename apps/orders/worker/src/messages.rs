//! The worker's reading of an `order.created` message. It checks only what it
//! uses, the way a real consumer does.

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub sku: String,
    pub quantity: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderCreated {
    pub order_id: String,
    pub lines: Vec<Line>,
}

pub fn decode_order_created(payload: &Value) -> Option<OrderCreated> {
    let p = payload.as_object()?;
    if p.get("type")?.as_str()? != "order.created" {
        return None;
    }
    let order_id = p.get("orderId")?.as_str().filter(|s| !s.is_empty())?.to_string();
    let lines = p.get("lines")?.as_array().filter(|l| !l.is_empty())?;
    let lines = lines
        .iter()
        .map(|l| {
            let sku = l.get("sku")?.as_str()?.to_string();
            let quantity = l.get("quantity")?.as_u64().filter(|q| *q >= 1)?;
            Some(Line { sku, quantity })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(OrderCreated { order_id, lines })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn decodes_and_rejects() {
        let ok = decode_order_created(
            &json!({"type": "order.created", "orderId": "o1", "lines": [{"sku": "A", "quantity": 2}]}),
        );
        assert_eq!(ok.unwrap().lines, vec![Line { sku: "A".into(), quantity: 2 }]);
        for bad in [
            json!({"type": "other", "orderId": "o1", "lines": [{"sku": "A", "quantity": 1}]}),
            json!({"type": "order.created", "orderId": "", "lines": [{"sku": "A", "quantity": 1}]}),
            json!({"type": "order.created", "orderId": "o1", "lines": []}),
            json!({"type": "order.created", "orderId": "o1", "lines": [{"sku": "A", "quantity": 0}]}),
            json!("nope"),
        ] {
            assert_eq!(decode_order_created(&bad), None, "{bad}");
        }
    }
}
