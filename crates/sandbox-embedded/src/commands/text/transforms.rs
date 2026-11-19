//! Tests for the text transforms added after the first pass: `tr`, `cut`,
//! `sed`, `printf` and `awk`.
//!
//! A sibling of `text.rs` rather than part of it: the implementation had grown
//! past its file cap, and the behaviours here are the ones most likely to
//! regress silently — a `sed` that matches nothing looks exactly like one that
//! matched and replaced with the same text.

#[cfg(test)]
mod tests {
    use super::super::*;

    #[test]
    fn tr_translates_a_character_range() {
        assert_eq!(tr("hello", "a-z", Some("A-Z")), "HELLO");
    }

    #[test]
    fn tr_deletes_members_of_the_set() {
        assert_eq!(tr("a1b2c3", "0-9", None), "abc");
    }

    #[test]
    fn tr_leaves_a_character_with_no_target_alone() {
        // Three source characters, two targets: the third maps to itself.
        assert_eq!(tr("abc", "abc", Some("xy")), "xyc");
    }

    #[test]
    fn cut_selects_fields_by_delimiter() {
        assert_eq!(cut("a,b,c\nd,e,f\n", ',', &[1, 3], None), "a,c\nd,f\n");
    }

    #[test]
    fn cut_selects_a_character_range() {
        assert_eq!(cut("abcdef\n", ',', &[1], Some((2, 4))), "bcd\n");
    }

    #[test]
    fn cut_skips_a_field_a_line_does_not_have() {
        assert_eq!(cut("a\nb,c\n", ',', &[2], None), "\nc\n");
    }

    #[test]
    fn sed_substitutes_the_first_match_per_line() {
        assert_eq!(sed("aaa\n", "s/a/b/", false).expect("sed"), "baa\n");
    }

    #[test]
    fn sed_substitutes_every_match_with_the_global_flag() {
        assert_eq!(sed("aaa\n", "s/a/b/g", false).expect("sed"), "bbb\n");
    }

    #[test]
    fn sed_quiet_prints_only_changed_lines() {
        assert_eq!(sed("keep\ndrop\n", "s/drop/x/", true).expect("sed"), "x\n");
    }

    #[test]
    fn sed_refuses_a_script_it_does_not_implement() {
        let message = sed("a\n", "1d", false)
            .expect_err("a range command must be refused, not silently ignored")
            .to_string();
        assert!(message.contains("only s/"), "{message}");
    }

    #[test]
    fn printf_expands_escapes_and_substitutions() {
        assert_eq!(
            printf("a\\tb %s %d%%\n", &["x".to_owned(), "7".to_owned()]),
            "a\tb x 7%\n"
        );
    }

    #[test]
    fn awk_prints_selected_fields() {
        assert_eq!(
            awk("a b c\nd e f\n", "{print $1, $3}", None).expect("awk"),
            "a c\nd f\n"
        );
    }

    #[test]
    fn awk_prints_the_whole_line_for_a_bare_print() {
        assert_eq!(awk("keep me\n", "{print}", None).expect("awk"), "keep me\n");
    }

    #[test]
    fn awk_honours_a_field_separator() {
        assert_eq!(
            awk("a,b\nc,d\n", "{print $2}", Some(',')).expect("awk"),
            "b\nd\n"
        );
    }

    #[test]
    fn awk_guards_by_regex() {
        assert_eq!(
            awk("apple\nbanana\n", "/an/ {print $1}", None).expect("awk"),
            "banana\n"
        );
    }

    #[test]
    fn awk_guards_by_field_value() {
        assert_eq!(
            awk("a 1\nb 2\n", "$2 == \"2\" {print $1}", None).expect("awk"),
            "b\n"
        );
    }

    #[test]
    fn awk_refuses_a_program_it_cannot_execute() {
        assert!(
            awk("a\n", "{x += 1}", None).is_err(),
            "an unsupported action must be refused rather than printing nothing"
        );
    }
}
