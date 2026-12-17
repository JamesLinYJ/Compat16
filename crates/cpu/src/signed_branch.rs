//! x86 JLE predicate, also captured as a standalone scalar unit by Anneal.

pub fn less_or_equal(zero: bool, sign: bool, overflow: bool) -> bool {
    zero || sign != overflow
}
