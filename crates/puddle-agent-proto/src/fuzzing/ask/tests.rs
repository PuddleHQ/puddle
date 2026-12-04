// SPDX-License-Identifier: AGPL-3.0-or-later
use std::collections::BTreeSet;
use std::mem::discriminant;

use super::*;

/// Inputs for the grammar: a fixed pseudo-random byte stream per seed, so the test sees the same
/// exchanges on every run.
fn exchanges() -> Vec<AskExchange> {
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    (0..6000)
        .filter_map(|_| {
            let input: Vec<u8> = (0..400)
                .map(|_| {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    state.to_le_bytes()[3]
                })
                .collect();
            AskExchange::from_input(&input)
        })
        .collect()
}

#[test]
fn the_grammar_builds_every_kind_of_answer() {
    let mut kinds = Vec::new();
    let mut reasons = BTreeSet::new();
    for answer in exchanges().iter().filter_map(|e| e.intended.as_ref()) {
        if !kinds.iter().any(|k| *k == discriminant(answer)) {
            kinds.push(discriminant(answer));
        }
        if let ResolveAnswer::StandIn { why, .. } = answer {
            reasons.insert(format!("{why:?}"));
        }
    }
    assert_eq!(
        kinds.len(),
        5,
        "StandIn, NoSuchName, NoData, Unavailable and Records"
    );
    assert_eq!(reasons.len(), 4);
}

#[test]
fn each_answer_kind_has_its_own_fields() {
    let all = exchanges();
    let answers: Vec<_> = all.iter().filter_map(|e| e.intended.as_ref()).collect();
    assert!(
        answers
            .iter()
            .any(|a| matches!(a, ResolveAnswer::Unavailable))
    );
    assert!(answers.iter().any(|a| matches!(
        a,
        ResolveAnswer::Records { records, .. } if matches!(records.as_slice(), [Record::Mx { .. }])
    )));
    // A text answer fills (up to) a whole line, an Mx answer is short.
    let longest_text = answers
        .iter()
        .filter_map(|a| match a {
            ResolveAnswer::Records { records, .. } => match records.as_slice() {
                [Record::Txt { strings }] => strings.first().map(String::len),
                _ => None,
            },
            _ => None,
        })
        .max();
    assert!(
        longest_text.is_some_and(|n| n > MAX_ANSWER_LINE - 400),
        "{longest_text:?}"
    );
}

#[test]
fn replies_are_built_for_their_shape() {
    let all = exchanges();
    let shapes: BTreeSet<_> = all.iter().map(AskExchange::shape).collect();
    assert_eq!(shapes, BTreeSet::from(["answer", "cut", "junk"]));
    for e in &all {
        match e.shape() {
            "answer" => {
                assert!(e.intended.is_some());
                assert_eq!(e.reply.last(), Some(&b'\n'));
            }
            "junk" => {
                assert!(e.intended.is_none());
                let newlines = e.reply.split(|b| *b == b'\n').count() - 1;
                assert_eq!(newlines, 1, "junk is one line");
                assert_eq!(e.reply.last(), Some(&b'\n'));
            }
            _ => assert!(e.intended.is_none()),
        }
    }
    // The cut shapes: an empty reply, a valid answer without its newline, and a run of bytes
    // around the limit with no newline.
    let cut: Vec<_> = all.iter().filter(|e| e.shape() == "cut").collect();
    // An empty reply is a shape of its own (one input in ten); a valid answer cut down to nothing
    // is far rarer.
    let empty = cut.iter().filter(|e| e.reply.is_empty()).count();
    assert!(empty > all.len() / 50, "{empty} of {}", all.len());
    assert!(
        cut.iter()
            .any(|e| e.reply.first() == Some(&b'{') && !e.reply.contains(&b'\n'))
    );
    assert!(cut.iter().any(|e| e.reply.first() == Some(&b'x')));
    let runs: BTreeSet<_> = cut
        .iter()
        .filter(|e| e.reply.first() == Some(&b'x'))
        .map(|e| e.reply.len())
        .collect();
    assert_eq!(
        runs,
        (MAX_ANSWER_LINE - 2..=MAX_ANSWER_LINE + 2).collect::<BTreeSet<_>>()
    );
}

#[test]
fn answer_lines_land_on_both_sides_of_the_limit() {
    let lengths: BTreeSet<_> = exchanges()
        .iter()
        .filter(|e| e.intended.is_some())
        .filter_map(|e| e.reply.iter().position(|b| *b == b'\n').map(|end| end + 1))
        .collect();
    for want in [
        MAX_ANSWER_LINE - 1,
        MAX_ANSWER_LINE,
        MAX_ANSWER_LINE + 1,
        MAX_ANSWER_LINE + 2,
    ] {
        assert!(lengths.contains(&want), "no first line of {want} bytes");
    }
}

#[test]
fn queries_pieces_and_capacities_cover_their_choices() {
    let all = exchanges();
    let capacities: BTreeSet<_> = all.iter().map(|e| e.capacity).collect();
    assert_eq!(
        capacities,
        BTreeSet::from([16, 64, 1024, 8 * 1024, 64 * 1024])
    );
    assert!(all.iter().any(|e| e.quiet));
    assert!(all.iter().any(|e| !e.quiet));
    assert!(all.iter().any(|e| e.pieces.is_empty()));
    assert!(all.iter().any(|e| !e.pieces.is_empty()));
    assert!(
        all.iter()
            .flat_map(|e| &e.pieces)
            .all(|p| (1..=MAX_ANSWER_LINE).contains(p))
    );
    let rtypes: BTreeSet<_> = all.iter().map(|e| format!("{:?}", e.query.rtype)).collect();
    assert_eq!(rtypes.len(), 4);
    // A long name sits just under the query line limit, now and then.
    assert!(
        all.iter()
            .any(|e| (470..=500).contains(&e.query.name.len()))
    );
}

#[test]
fn a_reply_without_a_newline_is_too_long_only_past_the_limit() {
    let at_limit = vec![b'x'; MAX_ANSWER_LINE];
    assert_eq!(outcome(&at_limit, false), Outcome::Cut);
    let past = vec![b'x'; MAX_ANSWER_LINE + 1];
    assert_eq!(outcome(&past, false), Outcome::TooLong);
    assert_eq!(outcome(&[], false), Outcome::Empty);
    assert_eq!(outcome(b"x", true), Outcome::Quiet);
}

fn exchange(reply: Vec<u8>, intended: Option<ResolveAnswer>) -> AskExchange {
    AskExchange {
        query: ResolveQuery::new("a.example", RecordType::A),
        reply,
        intended,
        shape: "answer",
        quiet: false,
        capacity: 1024,
        pieces: Vec::new(),
    }
}

#[test]
fn an_exchange_that_the_agent_reads_as_built_passes_the_check() {
    let answer = ResolveAnswer::NoSuchName { ttl: 5 };
    resolve_ask(&exchange(answer.to_line().unwrap(), Some(answer)));
}

#[test]
#[should_panic(expected = "the answer the host wrote")]
fn an_answer_that_is_not_the_one_the_host_wrote_fails_the_check() {
    let written = ResolveAnswer::NoSuchName { ttl: 5 };
    let believed = ResolveAnswer::NoData { ttl: 5 };
    resolve_ask(&exchange(written.to_line().unwrap(), Some(believed)));
}

#[test]
fn only_a_host_that_goes_quiet_is_given_the_short_patience() {
    assert_eq!(patience(&Outcome::Quiet), SHORT);
    for other in [
        Outcome::Line(b"x\n".to_vec()),
        Outcome::TooLong,
        Outcome::Empty,
        Outcome::Cut,
    ] {
        assert_eq!(patience(&other), LONG, "{other:?}");
    }
}

#[test]
fn a_host_that_goes_quiet_mid_line_ends_in_a_timeout_the_check_accepts() {
    resolve_ask(&AskExchange {
        quiet: true,
        ..exchange(b"half a line".to_vec(), None)
    });
}
