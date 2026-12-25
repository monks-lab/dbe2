//! What a model's verdicts on dependencies do to the schema.

use crate::cleaning::{Decisions, Verdict};
use crate::types::Fd;

/// Drop the dependencies judged coincidental. A table keeps its key: whatever loses its determinant this way still
/// depends on `key`, so the split stays lossless and no column is orphaned.
pub fn drop_coincidences(fds: &mut Vec<Fd>, decisions: &Decisions, key: &[String], rows: usize) -> Vec<Verdict> {
    let mut dropped = Vec::new();
    fds.retain(|f| match decisions.verdict(&f.lhs, &f.rhs_name()) {
        Some(v) if !v.real && !crate::types::same_set(&f.lhs, key) => {
            dropped.push(v.clone());
            false
        }
        _ => true,
    });
    for v in &dropped {
        let known = fds
            .iter()
            .any(|f| f.rhs_name() == v.dependent && crate::types::same_set(&f.lhs, key));
        if !known && !key.contains(&v.dependent) {
            fds.push(Fd::new(key.to_vec(), v.dependent.clone(), 1.0, 1.0, 0.0, rows as f64));
        }
    }
    dropped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_dependency_falls_back_to_the_key() {
        let fd = |l: &str, r: &str| Fd::new(vec![l.into()], r.into(), 1.0, 1.0, 0.0, 9.0);
        let mut fds = vec![fd("id", "price"), fd("price", "name")];
        let d = Decisions {
            dependencies: vec![Verdict {
                determinant: vec!["price".into()],
                dependent: "name".into(),
                real: false,
                reason: String::new(),
            }],
            ..Default::default()
        };
        assert_eq!(drop_coincidences(&mut fds, &d, &["id".into()], 9).len(), 1);
        assert!(fds.iter().any(|f| f.lhs == ["id"] && f.rhs_name() == "name"));
        assert!(!fds.iter().any(|f| f.lhs == ["price"]));
    }
}
