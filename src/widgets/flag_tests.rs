use super::FLAGS;

#[test]
fn every_ui_language_has_a_flag() {
    for (code, _) in crate::i18n::languages() {
        assert!(
            FLAGS.iter().any(|(c, _)| *c == code),
            "language {code} has no drawn flag"
        );
    }
}
