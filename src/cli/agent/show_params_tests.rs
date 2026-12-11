use super::*;

#[test]
fn cad879_show_is_bounded_unless_all() {
    assert_eq!(
        show_params("w", None, None, false),
        json!({"alias": "w", "limit": 20})
    );
    assert_eq!(
        show_params("w", Some(5), None, false),
        json!({"alias": "w", "limit": 5})
    );
    assert_eq!(
        show_params("w", None, Some("m1".into()), false),
        json!({"alias": "w", "since": "m1"})
    );
    assert_eq!(
        show_params("w", Some(3), Some("m1".into()), false),
        json!({"alias": "w", "limit": 3, "since": "m1"})
    );
    assert_eq!(show_params("w", None, None, true), json!({"alias": "w"}));
}
