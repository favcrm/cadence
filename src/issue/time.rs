//! Minimal UTC clock helpers — re-exported from [`crate::store::time`].

pub use crate::store::time::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_to_iso() {
        assert_eq!(iso(0), "1970-01-01T00:00:00Z");
        // 2026-09-17T17:24:00Z == epoch 1789665840
        assert_eq!(iso(1_789_665_840), "2026-09-17T17:24:00Z");
        assert_eq!(basic(1_789_665_840), "20260917T172400Z");
        // Leap year boundary: 2024-02-29T23:59:59Z == 1709251199
        assert_eq!(iso(1_709_251_199), "2024-02-29T23:59:59Z");
        assert_eq!(iso(1_709_251_200), "2024-03-01T00:00:00Z");
    }

    #[test]
    fn parse_iso_round_trip() {
        // `iso`'s exact inverse, including leap-year boundaries.
        assert_eq!(parse_iso("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_iso("2026-09-17T17:24:00Z"), Some(1_789_665_840));
        assert_eq!(parse_iso("2024-02-29T23:59:59Z"), Some(1_709_251_199));
        // Malformed shapes.
        for bad in [
            "",
            "2026-09-17",
            "2026-09-17T17:24:00",  // no Z
            "2026-09-17 17:24:00Z", // space not T
            "2026-9-17T17:24:00Z",  // not zero-padded
            "2026-13-01T00:00:00Z", // month 13
            "2026-02-31T00:00:00Z", // non-existent date
            "2026-09-17T24:00:00Z", // hour 24
            "2026-09-17T17:24:60Z", // leap second rejected
            "abcd-09-17T17:24:00Z",
        ] {
            assert_eq!(parse_iso(bad), None, "{bad}");
        }
    }

    #[test]
    fn note_name_parse() {
        assert_eq!(
            note_name_to_iso("20260917-172400-60747-cadence-board-i1-kickoff.md"),
            Some("2026-09-17T17:24:00Z".to_string())
        );
        assert_eq!(note_name_to_iso("random.md"), None);
        assert_eq!(note_name_to_iso("2026-09-17-x.md"), None);
    }
}
