#[must_use]
pub const fn redundant_boolean(value: bool) -> bool {
    if value {
        true
    } else {
        false
    }
}
