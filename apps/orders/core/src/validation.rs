//! Validation of an incoming order request. Returns every problem, not the first.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OrderLineRequest {
    pub sku: String,
    pub quantity: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OrderRequest {
    pub customer_id: String,
    pub currency: String,
    pub lines: Vec<OrderLineRequest>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FieldError {
    pub path: String,
    pub message: String,
}

pub const MAX_LINES: usize = 20;
pub const MAX_QUANTITY: u64 = 999;
pub const MAX_CUSTOMER_ID_LENGTH: usize = 64;

fn unexpected_keys(obj: &Map<String, Value>, allowed: &[&str], path: &str, errors: &mut Vec<FieldError>) {
    for k in obj.keys() {
        if !allowed.contains(&k.as_str()) {
            errors.push(FieldError { path: format!("{path}{k}"), message: "unexpected field".into() });
        }
    }
}

fn is_id(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// A JSON number that is a whole number in 1..=MAX_QUANTITY (`2.0` counts, as in JSON it is 2).
fn quantity(v: Option<&Value>) -> Option<u64> {
    let f = v?.as_f64()?;
    (f.fract() == 0.0 && (1.0..=MAX_QUANTITY as f64).contains(&f)).then_some(f as u64)
}

/// `catalog` maps sku to unit price in cents. A sku not in it is rejected here,
/// so pricing never sees one.
pub fn validate_order_request(input: &Value, catalog: &BTreeMap<String, u64>) -> Result<OrderRequest, Vec<FieldError>> {
    let err = |path: &str, message: &str| FieldError { path: path.into(), message: message.into() };
    let Some(obj) = input.as_object() else {
        return Err(vec![err("", "body must be an object")]);
    };
    let mut errors = Vec::new();
    unexpected_keys(obj, &["customerId", "currency", "lines"], "", &mut errors);

    match obj.get("customerId").and_then(Value::as_str) {
        None | Some("") => errors.push(err("customerId", "required non-empty string")),
        Some(id) if id.len() > MAX_CUSTOMER_ID_LENGTH || !is_id(id) => {
            errors.push(err("customerId", "must be 1-64 characters of A-Z a-z 0-9 _ -"));
        }
        Some(_) => {}
    }
    if obj.get("currency").and_then(Value::as_str) != Some("USD") {
        errors.push(err("currency", "must be \"USD\""));
    }

    let mut lines_out = Vec::new();
    match obj.get("lines").and_then(Value::as_array) {
        None => errors.push(err("lines", "required non-empty array")),
        Some(lines) if lines.is_empty() => errors.push(err("lines", "required non-empty array")),
        Some(lines) => {
            if lines.len() > MAX_LINES {
                errors.push(err("lines", &format!("at most {MAX_LINES} lines")));
            }
            let mut seen = BTreeSet::new();
            for (i, line) in lines.iter().enumerate() {
                let p = format!("lines[{i}]");
                let Some(l) = line.as_object() else {
                    errors.push(err(&p, "must be an object"));
                    continue;
                };
                unexpected_keys(l, &["sku", "quantity"], &format!("{p}."), &mut errors);
                let sku = l.get("sku").and_then(Value::as_str).unwrap_or("");
                if sku.is_empty() {
                    errors.push(err(&format!("{p}.sku"), "required non-empty string"));
                } else if !catalog.contains_key(sku) {
                    errors.push(err(&format!("{p}.sku"), &format!("unknown sku {}", Value::String(sku.into()))));
                } else if !seen.insert(sku.to_string()) {
                    errors.push(err(&format!("{p}.sku"), "duplicate sku; combine the lines"));
                }
                let q = quantity(l.get("quantity"));
                if q.is_none() {
                    errors.push(err(&format!("{p}.quantity"), &format!("integer 1-{MAX_QUANTITY}")));
                }
                lines_out.push(OrderLineRequest { sku: sku.to_string(), quantity: q.unwrap_or(0) });
            }
        }
    }

    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(OrderRequest {
        customer_id: obj["customerId"].as_str().unwrap_or_default().to_string(),
        currency: "USD".into(),
        lines: lines_out,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn catalog() -> BTreeMap<String, u64> {
        [("WIDGET".to_string(), 1299), ("GADGET".to_string(), 2450)].into()
    }

    #[test]
    fn valid_request() {
        let r = validate_order_request(
            &json!({"customerId": "c-1", "currency": "USD", "lines": [{"sku": "WIDGET", "quantity": 2.0}]}),
            &catalog(),
        )
        .unwrap();
        assert_eq!(r.lines, vec![OrderLineRequest { sku: "WIDGET".into(), quantity: 2 }]);
    }

    #[test]
    fn reports_every_problem() {
        let errors = validate_order_request(
            &json!({"customerId": "bad id", "currency": "EUR", "extra": 1,
                    "lines": [{"sku": "NOPE", "quantity": 0}, {"sku": "WIDGET", "quantity": 1.5}, {"sku": "WIDGET", "quantity": 1}, 3]}),
            &catalog(),
        )
        .unwrap_err();
        let paths: Vec<&str> = errors.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "extra",
                "customerId",
                "currency",
                "lines[0].sku",
                "lines[0].quantity",
                "lines[1].quantity",
                "lines[2].sku",
                "lines[3]"
            ]
        );
    }

    #[test]
    fn not_an_object() {
        assert_eq!(validate_order_request(&json!([1]), &catalog()).unwrap_err()[0].message, "body must be an object");
    }

    #[test]
    fn line_limits() {
        let lines: Vec<Value> = (0..21).map(|_| json!({"sku": "WIDGET", "quantity": 1})).collect();
        let errors = validate_order_request(&json!({"customerId": "c", "currency": "USD", "lines": lines}), &catalog())
            .unwrap_err();
        assert!(errors.iter().any(|e| e.path == "lines" && e.message == "at most 20 lines"));
        let errors = validate_order_request(
            &json!({"customerId": "c", "currency": "USD", "lines": [{"sku": "WIDGET", "quantity": 1000}]}),
            &catalog(),
        )
        .unwrap_err();
        assert_eq!(errors[0].path, "lines[0].quantity");
    }
}
