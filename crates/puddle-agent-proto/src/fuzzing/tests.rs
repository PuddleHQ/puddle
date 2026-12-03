// SPDX-License-Identifier: AGPL-3.0-or-later
//! The line grammar builds every shape it names, and the checks of the fuzz targets fire.

use super::*;

/// Grammar inputs: a fixed pseudo-random byte stream, so every run sees the same lines.
fn lines() -> Vec<LineGrammar> {
    let mut state = 0xD1B5_4A32_D192_ED03_u64;
    (0..8000)
        .filter_map(|_| {
            let input: Vec<u8> = (0..600)
                .map(|_| {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    state.to_le_bytes()[3]
                })
                .collect();
            LineGrammar::arbitrary(&mut Unstructured::new(&input)).ok()
        })
        .collect()
}

fn squeezed(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect()
}

#[test]
fn the_grammar_builds_every_answer_the_host_can_be_told() {
    let all = lines();
    let answers: Vec<&ResolveAnswer> = all
        .iter()
        .filter_map(|l| match &l.expect {
            Expect::Answer(a) => Some(a),
            _ => None,
        })
        .collect();
    let has = |f: fn(&ResolveAnswer) -> bool| answers.iter().any(|a| f(a));
    assert!(has(|a| matches!(a, ResolveAnswer::StandIn { .. })));
    assert!(has(|a| matches!(a, ResolveAnswer::NoSuchName { .. })));
    assert!(has(|a| matches!(a, ResolveAnswer::NoData { .. })));
    assert!(has(|a| matches!(a, ResolveAnswer::Unavailable)));
    assert!(has(|a| matches!(a, ResolveAnswer::Unknown)));
    assert!(has(|a| matches!(a, ResolveAnswer::Records { .. })));
    assert!(all.iter().any(|l| matches!(l.expect, Expect::NotAnAnswer)));
    // The ttl is zero, the most a ttl holds, or anything.
    let ttls: Vec<u32> = answers
        .iter()
        .filter_map(|a| match a {
            ResolveAnswer::NoSuchName { ttl } | ResolveAnswer::NoData { ttl } => Some(*ttl),
            _ => None,
        })
        .collect();
    assert!(ttls.contains(&0) && ttls.contains(&u32::MAX));
    assert!(ttls.iter().any(|t| *t != 0 && *t != u32::MAX));
    let records: Vec<&Record> = answers
        .iter()
        .filter_map(|a| match a {
            ResolveAnswer::Records { records, .. } => Some(records),
            _ => None,
        })
        .flatten()
        .collect();
    assert!(records.iter().any(|r| matches!(r, Record::Srv { .. })));
    assert!(records.iter().any(|r| matches!(r, Record::Txt { .. })));
    assert!(records.iter().any(|r| matches!(r, Record::Mx { .. })));
}

#[test]
fn the_grammar_breaks_a_query_in_each_way_it_names() {
    let broken: Vec<String> = lines()
        .iter()
        .filter(|l| matches!(l.expect, Expect::NotAQuery))
        .map(|l| squeezed(l.bytes()))
        .collect();
    let count = |s: &str, what: &str| s.matches(what).count();
    assert!(broken.iter().any(|s| count(s, "\"name\"") == 0), "no name");
    assert!(broken.iter().any(|s| count(s, "\"type\"") == 0), "no type");
    assert!(
        broken.iter().any(|s| count(s, "\"name\":\"") >= 2),
        "two names"
    );
    assert!(
        broken.iter().any(|s| s.contains("\"name\":7")),
        "a name that is a number"
    );
    assert!(lines().iter().any(|l| matches!(l.expect, Expect::Query(_))));
}

#[test]
fn grammar_names_use_every_kind_of_label_character() {
    let names: Vec<String> = lines()
        .iter()
        .filter_map(|l| match &l.expect {
            Expect::Query(q) => Some(q.name.clone()),
            _ => None,
        })
        .collect();
    let any = |f: &dyn Fn(&str) -> bool| names.iter().any(|n| f(n));
    assert!(any(&|n| n.bytes().any(|b| b.is_ascii_lowercase())));
    assert!(any(&|n| n.bytes().any(|b| b.is_ascii_digit())));
    assert!(any(&|n| n.contains('-')));
    assert!(any(&|n| n.contains('_')));
    assert!(any(&|n| n.contains('\0')
        || n.contains('\u{7f}')
        || n.contains('\\')));
    // Labels are joined by dots: a name starts with a label, not with a dot, and a name of
    // several plain labels carries one dot between each.
    assert!(any(&|n| n.starts_with(|c: char| c.is_ascii_lowercase())));
    let plain = |label: &str| {
        !label.is_empty()
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    };
    assert!(any(
        &|n| n.split('.').count() >= 4 && n.split('.').all(plain)
    ));
}

fn a_query() -> LineGrammar {
    LineGrammar {
        bytes: b"{\"name\":\"a\",\"type\":\"A\"}\n".to_vec(),
        expect: Expect::Query(ResolveQuery::new("a", RecordType::A)),
    }
}

#[test]
fn a_grammar_line_read_as_it_was_built_passes() {
    resolve_line_grammar(&a_query());
}

#[test]
fn every_grammar_line_keeps_the_grammar_invariants() {
    for line in lines() {
        resolve_line_grammar(&line);
    }
}

#[test]
#[should_panic(expected = "a broken query was accepted")]
fn a_good_query_that_the_grammar_called_broken_fails_the_check() {
    let mut line = a_query();
    line.expect = Expect::NotAQuery;
    resolve_line_grammar(&line);
}

#[test]
#[should_panic(expected = "a broken answer was accepted")]
fn a_good_answer_that_the_grammar_called_broken_fails_the_check() {
    let line = LineGrammar {
        bytes: b"{\"result\":\"unavailable\"}\n".to_vec(),
        expect: Expect::NotAnAnswer,
    };
    resolve_line_grammar(&line);
}

#[test]
#[should_panic(expected = "a well-formed answer was not read as itself")]
fn an_answer_read_as_another_fails_the_check() {
    let line = LineGrammar {
        bytes: b"{\"result\":\"unavailable\"}\n".to_vec(),
        expect: Expect::Answer(ResolveAnswer::NoData { ttl: 1 }),
    };
    resolve_line_grammar(&line);
}

#[test]
#[should_panic(expected = "a line over the limit was written")]
fn a_written_line_over_its_limit_fails_the_check() {
    let query = ResolveQuery::new("a", RecordType::A);
    let line = query.to_line().unwrap();
    assert_written_line(Ok(line.clone()), &query, line.len() - 1);
}

#[test]
#[should_panic(expected = "a value within the limit was not written")]
fn a_refusal_of_a_line_within_its_limit_fails_the_check() {
    let query = ResolveQuery::new("a", RecordType::A);
    assert_written_line(Err(ResolveError::TooLong), &query, MAX_QUERY_LINE);
}

#[test]
fn a_written_line_within_its_limit_passes() {
    let query = ResolveQuery::new("a", RecordType::A);
    assert_written_line(query.to_line(), &query, MAX_QUERY_LINE);
}
