//! The verdicts on growth approvals.
use paddock_approvals::{
    Approver, Claim, GatesApprovals, GrowthRecord, Verdict, growth_digest, growth_line,
    judge_growth, parse_gates,
};

fn two() -> Vec<String> {
    vec![
        "tools/x.json skip b::".to_string(),
        "tools/x.json skip a::".to_string(),
    ]
}

fn records(check: &str, count: i64, digest: &str, by: &str) -> Vec<GrowthRecord> {
    let text = format!(
        "version = 1\n[[register_growth]]\ncheck = \"{check}\"\nby = \"{by}\"\ndate = \"2026-11-27\"\ncount = {count}\ndigest = \"{digest}\"\n"
    );
    parse_gates(&text).expect("a well-formed register").growth
}

fn mismatch(v: Verdict) -> String {
    match v {
        Verdict::Mismatch { why } => why,
        other => panic!("expected a mismatch, got {other:?}"),
    }
}

#[test]
fn a_matching_approval_of_the_user_is_approved_whatever_the_order_of_the_additions() {
    let r = records("CX", 2, &growth_digest(&two()), "user");
    assert_eq!(judge_growth(&r, "CX", &two()), Verdict::Approved);
}

#[test]
fn growth_without_a_record_of_its_check_is_missing_and_names_the_line_to_add() {
    let digest = growth_digest(&two());
    // Another check's record clears nothing.
    let other = records("CY", 2, &digest, "user");
    for r in [&[][..], &other[..]] {
        match judge_growth(r, "CX", &two()) {
            Verdict::Missing { line_to_add } => {
                assert!(
                    line_to_add.contains("check = \"CX\"")
                        && line_to_add.contains("count = 2")
                        && line_to_add.contains(&digest),
                    "{line_to_add}"
                );
                assert_eq!(line_to_add, growth_line("CX", &two()));
            }
            v => panic!("{v:?}"),
        }
    }
}

#[test]
fn a_record_that_does_not_match_the_additions_is_a_mismatch_that_says_why() {
    let digest = growth_digest(&two());
    // One more addition than the user saw: the count and the digest differ.
    let mut more = two();
    more.push("tools/x.json skip c::".into());
    assert!(
        mismatch(judge_growth(
            &records("CX", 2, &digest, "user"),
            "CX",
            &more
        ))
        .contains("`count` is not 3")
    );
    // A wrong count with the right digest.
    assert!(
        mismatch(judge_growth(
            &records("CX", 3, &digest, "user"),
            "CX",
            &two()
        ))
        .contains("`count` is not 2")
    );
    // The same count with other content.
    let mut other = two();
    other[0] = "tools/x.json skip z::".into();
    assert!(
        mismatch(judge_growth(
            &records("CX", 2, &digest, "user"),
            "CX",
            &other
        ))
        .contains("`digest` is not")
    );
    // Not the user's.
    assert!(
        mismatch(judge_growth(
            &records("CX", 2, &digest, "coordinator"),
            "CX",
            &two()
        ))
        .contains("`by = \"user\"`")
    );
    // No date.
    let undated = vec![GrowthRecord {
        date: None,
        ..records("CX", 2, &digest, "user").remove(0)
    }];
    assert!(mismatch(judge_growth(&undated, "CX", &two())).contains("no `date`"));
}

#[test]
fn a_record_whose_additions_are_already_on_the_target_branch_is_stale() {
    let r = records("CX", 2, &growth_digest(&two()), "user");
    assert!(matches!(judge_growth(&r, "CX", &[]), Verdict::Stale { .. }));
    // Nothing added and no record: nothing to approve.
    assert_eq!(judge_growth(&[], "CX", &[]), Verdict::Approved);
    // Another check's record is not this check's to call stale.
    assert_eq!(judge_growth(&r, "CY", &[]), Verdict::Approved);
}

#[test]
fn the_digest_is_sha256_of_the_sorted_keys_joined_by_a_newline() {
    // The oracle is a known SHA-256 (of "a\nb"), not this crate's code.
    assert_eq!(
        growth_digest(&["b".to_string(), "a".to_string()]),
        "7e18f737311b2dc3b2f269dd78396b0351f14fb66efa879f768cb23181883c78"
    );
}

#[test]
fn a_record_is_read_as_written_and_a_broken_register_approves_nothing() {
    let r = records("CX", 2, "d", "user");
    assert_eq!(r[0].by, Claim::By(Approver::User));
    assert_eq!((r[0].count, r[0].digest.as_deref()), (Some(2), Some("d")));
    // A record without a check names nothing.
    assert!(
        parse_gates("[[register_growth]]\nby = \"user\"\n")
            .unwrap()
            .growth
            .is_empty()
    );
    let broken: Result<GatesApprovals, _> = parse_gates("not toml [");
    assert!(broken.is_err());
    assert_eq!(
        judge_growth(&[], "CX", &two()),
        Verdict::Missing {
            line_to_add: growth_line("CX", &two())
        }
    );
}

const REGISTER: &str = "version = 1\n\n[[ratchet]]\nid = \"C1\"\napproved = \"user\"\n";

fn register_with(records: &[(&str, &str)]) -> String {
    let mut text = REGISTER.to_string();
    for (check, digest) in records {
        text.push_str(&format!(
            "\n[[register_growth]]\ncheck = \"{check}\"\nby = \"user\"\ndate = \"2026-12-19\"\ncount = 1\ndigest = \"{digest}\"\n"
        ));
    }
    text
}

/// Decision 811: a record the target branch carries as well is used up (its growth landed with it); a record only the branch has
/// is the branch's own, and one only main has is not the branch's to touch.
#[test]
fn a_record_main_carries_as_well_is_used_up_and_a_new_one_is_not() {
    let main = parse_gates(&register_with(&[("C173", "aa")]))
        .unwrap()
        .growth;
    let merged = parse_gates(&register_with(&[("C173", "aa"), ("C139", "bb")]))
        .unwrap()
        .growth;
    let gone = paddock_approvals::used_up(&main, &merged);
    assert_eq!(gone.len(), 1);
    assert_eq!(
        (gone[0].check.as_str(), gone[0].digest.as_deref()),
        ("C173", Some("aa"))
    );
    // A record of main's with another digest is another approval.
    let other = parse_gates(&register_with(&[("C173", "cc")]))
        .unwrap()
        .growth;
    assert!(paddock_approvals::used_up(&other, &merged).is_empty());
}

/// Removal takes exactly the named records out of the text, leaves every other byte alone, and only removes.
#[test]
fn removing_used_up_records_leaves_the_rest_of_the_register_byte_for_byte() {
    let text = register_with(&[("C173", "aa"), ("C139", "bb")]);
    let gone = parse_gates(&register_with(&[("C173", "aa")]))
        .unwrap()
        .growth;
    let after = paddock_approvals::remove_records(&text, &gone).unwrap();
    assert_eq!(after, register_with(&[("C139", "bb")]));
    // The last record at the end of the file leaves no stray blank line: the register the user wrote before it is restored.
    let all =
        paddock_approvals::remove_records(&text, &parse_gates(&text).unwrap().growth).unwrap();
    assert_eq!(all, REGISTER);
    // Nothing named, nothing removed.
    assert_eq!(paddock_approvals::remove_records(&text, &[]).unwrap(), text);
    // A broken register is an error, never a rewrite.
    assert!(paddock_approvals::remove_records("not toml [", &gone).is_err());
}

/// A named record the text does not hold is an error: the caller named something other than what the register has.
#[test]
fn naming_a_record_the_text_lacks_is_an_error() {
    let gone = parse_gates(&register_with(&[("C173", "aa")]))
        .unwrap()
        .growth;
    assert!(paddock_approvals::remove_records(REGISTER, &gone).is_err());
}

/// A copy counts once: main holding one of two equal records uses up one, never both; the records the branch carries are what is left.
#[test]
fn main_using_up_one_of_two_equal_records_leaves_the_other_and_the_text_keeps_one() {
    let one = parse_gates(&register_with(&[("C173", "aa")]))
        .unwrap()
        .growth;
    let two = parse_gates(&register_with(&[("C173", "aa"), ("C173", "aa")]))
        .unwrap()
        .growth;
    assert_eq!(paddock_approvals::used_up(&one, &two).len(), 1);
    assert_eq!(paddock_approvals::not_used_up(&one, &two).len(), 1);
    assert_eq!(paddock_approvals::used_up(&two, &two).len(), 2);
    assert!(paddock_approvals::not_used_up(&two, &two).is_empty());
    let text = register_with(&[("C173", "aa"), ("C173", "aa")]);
    let gone = paddock_approvals::used_up(&one, &two);
    assert_eq!(
        paddock_approvals::remove_records(&text, &gone).unwrap(),
        register_with(&[("C173", "aa")])
    );
}

/// A comment that belongs to the entry after a record stays with it, and a header that has a comment after it is still a record.
#[test]
fn a_record_ends_at_its_last_key_and_its_header_may_carry_a_comment() {
    let gone = parse_gates(&register_with(&[("C173", "aa")]))
        .unwrap()
        .growth;
    let record = "[[register_growth]]\ncheck = \"C173\"\nby = \"user\"\ndate = \"2026-12-19\"\ncount = 1\ndigest = \"aa\"\n";
    let next =
        "# The next entry: why it is here.\n[[report_only]]\nid = \"C2\"\napproved = \"user\"\n";
    let text = format!("{REGISTER}\n{record}\n{next}");
    assert_eq!(
        paddock_approvals::remove_records(&text, &gone).unwrap(),
        format!("{REGISTER}\n{next}"),
        "the next entry's comment is not deleted"
    );
    // The same with a comment after the header and one between two keys.
    let commented = record.replacen(
        "[[register_growth]]",
        "[[register_growth]] # used by the C173 growth",
        1,
    );
    let commented = commented.replacen("by = \"user\"\n", "# who\nby = \"user\"\n", 1);
    let text = format!("{REGISTER}\n{commented}\n{next}");
    assert_eq!(
        paddock_approvals::remove_records(&text, &gone).unwrap(),
        format!("{REGISTER}\n{next}")
    );
    // A trailing comment at the end of the file is kept, with the record gone.
    let tail = format!("{REGISTER}\n{record}\n# end of the register\n");
    assert_eq!(
        paddock_approvals::remove_records(&tail, &gone).unwrap(),
        format!("{REGISTER}\n# end of the register\n")
    );
}
