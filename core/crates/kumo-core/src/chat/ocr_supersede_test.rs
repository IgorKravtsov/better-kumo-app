/// Splits a total amount in minor units into `parts` shares that add up to the total.
pub fn split_minor(total: i64, parts: i64) -> Vec<i64> {
    let base = total / parts;
    let mut out = vec![base; parts as usize];
    let rest = total - base * parts;
    for i in 0..rest as usize { out[i] += 1; }
    out
}
