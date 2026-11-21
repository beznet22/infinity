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
        assert_eq!(tr("hello", "a-z", Some("A-Z")).expect("tr"), "HELLO");
    }

    #[test]
    fn tr_deletes_members_of_the_set() {
        assert_eq!(tr("a1b2c3", "0-9", None).expect("tr"), "abc");
    }

    #[test]
    fn tr_leaves_a_character_with_no_target_alone() {
        // Three source characters, two targets: the third maps to itself.
        assert_eq!(tr("abc", "abc", Some("xy")).expect("tr"), "xyc");
    }

    #[test]
    fn tr_refuses_classes_and_supports_escapes() {
        assert!(
            tr("abc", "[:alpha:]", None)
                .expect_err("classes must be refused")
                .to_string()
                .contains("character classes")
        );
        assert_eq!(
            tr("a\nb\t", "\\n\\t", Some("  ")).expect("escaped sets"),
            "a b "
        );
        assert!(tr("abc", "a-z", Some("z-a")).is_err());
    }

    #[test]
    fn sed_supports_case_insensitive_and_rejects_unknown_flags() {
        assert_eq!(
            sed("Apple\n", "s/apple/pear/i", false).expect("sed i"),
            "pear\n"
        );
        assert_eq!(
            sed("Apple apple\n", "s/apple/pear/gi", false).expect("sed gi"),
            "pear pear\n"
        );
        let error = sed("a\n", "s/a/b/x", false).expect_err("unknown flag");
        assert!(error.to_string().contains("unsupported"), "{error}");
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
        assert!(awk("1 2\n", "{print $1+$2}", None).is_err());
        assert!(awk("a\n", "{print value}", None).is_err());
        assert!(awk("a\n", "{print $1", None).is_err());
        assert!(awk("a\n", "$0 == \"a\" {print}", None).is_err());
    }

    #[test]
    fn awk_prints_quoted_literals_and_rejects_unquoted_comparisons() {
        assert_eq!(
            awk("a\n", "{print \"fixed, value\"}", None).expect("awk literal"),
            "fixed, value\n"
        );
        assert!(awk("a\n", "$1 == a {print}", None).is_err());
    }
}
