/// Splits a total amount in minor units into `parts` shares that add up to the total.
pub fn split_minor(total: i64, parts: i64) -> Vec<i64> {
    let base = total / parts;
    let mut out = vec![base; parts as usize];
    let rest = total - base * parts;
    for i in 0..rest as usize { out[i] += 1; }
    out
}

/// Same as split_minor, but refuses zero parts.
pub fn try_split_minor(total: i64, parts: i64) -> Option<Vec<i64>> {
    if parts <= 0 { return None; }
    Some(split_minor(total, parts))
}
