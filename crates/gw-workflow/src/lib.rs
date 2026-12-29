//! `Thin Kanban` SQLite state machine, SHA-256 `Card Lease` lifecycle, and heterogeneous
//! `review` model family routing (Milestone 2 Wave 0 stub).

/// Returns the crate identifier for smoke verification.
#[must_use]
pub const fn crate_name() -> &'static str {
    "gw-workflow"
}

#[cfg(test)]
mod tests {
    use super::crate_name;

    #[test]
    fn stub_identifies_crate() {
        assert_eq!(crate_name(), "gw-workflow");
    }
}
