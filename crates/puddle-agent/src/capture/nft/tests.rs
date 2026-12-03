// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;
use crate::capture::rules::{STAND_IN_NET, Settings};
use std::net::{IpAddr, Ipv4Addr};

fn plan() -> Plan {
    Plan::capture(&Settings {
        stub: Ipv4Addr::new(198, 18, 0, 1),
        stub_port: 53,
        stand_ins: STAND_IN_NET,
        listen_port: 3129,
        wan: "eth0".to_owned(),
        log_group: Some(17),
    })
}

/// A kernel whose table is deleted once the chain dump has been taken.
struct DeletedMidRead(std::cell::Cell<bool>);

impl Kernel for DeletedMidRead {
    fn table_exists(&self) -> io::Result<bool> {
        Ok(!self.0.get())
    }
    fn dump_tables(&self) -> io::Result<Vec<Vec<u8>>> {
        Ok(Vec::new())
    }
    fn dump_chains(&self) -> io::Result<Vec<Vec<u8>>> {
        self.0.set(true);
        Ok(Vec::new())
    }
    fn dump_rules(&self) -> io::Result<Vec<Vec<u8>>> {
        Ok(Vec::new())
    }
}

#[test]
fn only_enoent_means_the_table_is_missing() {
    assert!(found(Ok(())).unwrap());
    assert!(!found(Err(io::Error::from_raw_os_error(2))).unwrap());
    let other = found(Err(io::Error::from_raw_os_error(1))).unwrap_err();
    assert_eq!(other.raw_os_error(), Some(1));
}

#[test]
fn a_table_deleted_between_the_check_and_the_dumps_reads_as_missing() {
    let read = read_from(&DeletedMidRead(std::cell::Cell::new(false))).unwrap();
    assert_eq!(read, None);
}

#[test]
fn the_batch_is_framed_and_counts_one_acknowledgement_per_message() {
    let plan = plan();
    let (batch, acks) = encode(&plan);
    let all = messages(&batch);
    let rules: usize = plan.chains.iter().map(|c| c.rules.len()).sum();
    assert_eq!(all.len(), 2 + 3 + plan.chains.len() + rules);
    assert_eq!(acks, 3 + plan.chains.len() + rules);
    assert_eq!(all.first().unwrap().ty, BATCH_BEGIN);
    assert_eq!(all.last().unwrap().ty, BATCH_END);
    let types: Vec<u16> = all.iter().skip(1).take(3).map(|m| m.ty).collect();
    assert_eq!(types, vec![kind(NEWTABLE), kind(DELTABLE), kind(NEWTABLE)]);
    let seqs: Vec<u32> = all.iter().map(|m| m.seq).collect();
    assert!(seqs.windows(2).all(|w| w[1] == w[0] + 1), "{seqs:?}");
}

#[test]
fn a_chain_carries_its_hook_priority_and_type() {
    let (batch, _) = encode(&plan());
    let nat_out = messages(&batch)
        .into_iter()
        .find(|m| m.ty == kind(NEWCHAIN))
        .unwrap();
    let all = attrs(&nat_out.body[4..]);
    let name = all.iter().find(|(t, _)| *t == 3).unwrap().1;
    assert_eq!(string(name), "nat_out");
    let hook = attrs(all.iter().find(|(t, _)| *t == 4).unwrap().1);
    assert_eq!(hook[0], (1, &3u32.to_be_bytes()[..]));
    assert_eq!(hook[1], (2, &(-110i32).cast_unsigned().to_be_bytes()[..]));
    assert_eq!(string(all.iter().find(|(t, _)| *t == 7).unwrap().1), "nat");
}

#[test]
fn a_daddr_match_masks_only_below_a_host_prefix() {
    let mut net = Writer::default();
    encode_match(&mut net, &Match::Daddr(STAND_IN_NET));
    let mut host = Writer::default();
    encode_match(
        &mut host,
        &Match::Daddr(crate::capture::rules::Ipv4Net {
            addr: Ipv4Addr::new(1, 2, 3, 4),
            prefix: 32,
        }),
    );
    let (net, host) = (net.finish(), host.finish());
    let count = |bytes: &[u8]| {
        attrs(bytes)
            .iter()
            .filter(|(_, elem)| !string(attrs(elem).first().map_or(&[][..], |a| a.1)).is_empty())
            .count()
    };
    assert_eq!(count(&net), 3, "payload, bitwise, cmp");
    assert_eq!(count(&host), 2, "payload, cmp");
}

#[test]
fn interface_names_are_padded_and_cut_to_the_kernels_field() {
    assert_eq!(&ifname("eth0")[..5], b"eth0\0");
    assert_eq!(ifname("a-very-long-interface-name")[IFNAMSIZ - 1], 0);
    assert_eq!(ifname("a-very-long-interface-name")[0], b'a');
}

#[test]
fn a_logged_packet_gives_its_destination_for_both_ip_versions() {
    let mut v4 = vec![0u8; 28];
    v4[0] = 0x45;
    v4[9] = 17;
    v4[16..20].copy_from_slice(&[93, 184, 216, 34]);
    v4[22..24].copy_from_slice(&443u16.to_be_bytes());
    assert_eq!(
        destination(&v4),
        Some((IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)), 17, 443))
    );
    let mut v6 = vec![0u8; 48];
    v6[0] = 0x60;
    v6[6] = 17;
    v6[24..40].copy_from_slice(&std::net::Ipv6Addr::LOCALHOST.octets());
    v6[42..44].copy_from_slice(&53u16.to_be_bytes());
    assert_eq!(
        destination(&v6),
        Some((IpAddr::V6(std::net::Ipv6Addr::LOCALHOST), 17, 53))
    );
    assert_eq!(destination(&v4[..20]), None, "no room for the ports");
    assert_eq!(destination(&[]), None);
    assert_eq!(destination(&[0x10; 40]), None, "not IP");
}

/// A kernel that holds the given chain and rule bodies.
struct Fixed {
    tables: Vec<Vec<u8>>,
    chains: Vec<Vec<u8>>,
    rules: Vec<Vec<u8>>,
}

impl Kernel for Fixed {
    fn table_exists(&self) -> io::Result<bool> {
        Ok(true)
    }
    fn dump_tables(&self) -> io::Result<Vec<Vec<u8>>> {
        Ok(self.tables.clone())
    }
    fn dump_chains(&self) -> io::Result<Vec<Vec<u8>>> {
        Ok(self.chains.clone())
    }
    fn dump_rules(&self) -> io::Result<Vec<Vec<u8>>> {
        Ok(self.rules.clone())
    }
}

/// The body of a dumped chain: `inet`, table, name, and the policy when given.
fn chain_body(name: &str, policy: Option<u32>) -> Vec<u8> {
    let mut w = Writer::default();
    w.nfgen(INET, 0);
    w.string(1, TABLE);
    w.string(3, name);
    if let Some(policy) = policy {
        w.be32(5, policy);
    }
    w.finish()
}

/// The body of a dumped table: `inet`, name, and the flags when given.
fn table_body(name: &str, flags: Option<u32>) -> Vec<u8> {
    let mut w = Writer::default();
    w.nfgen(INET, 0);
    w.string(1, name);
    if let Some(flags) = flags {
        w.be32(2, flags);
    }
    w.finish()
}

#[test]
fn a_table_switched_dormant_reads_as_another_table() {
    let read = |flags| {
        read_from(&Fixed {
            tables: vec![table_body(TABLE, Some(flags))],
            chains: Vec::new(),
            rules: Vec::new(),
        })
        .unwrap()
    };
    assert_eq!(read(0), read(0));
    assert_ne!(read(0), read(1));
    assert_eq!(
        read(0),
        read_from(&Fixed {
            tables: vec![table_body(TABLE, None)],
            chains: Vec::new(),
            rules: Vec::new(),
        })
        .unwrap(),
        "a kernel that reports no flags reads as none"
    );
}

#[test]
fn a_chain_whose_policy_changed_reads_as_another_table() {
    let read = |policy| {
        read_from(&Fixed {
            tables: Vec::new(),
            chains: vec![chain_body("filter_out", Some(policy))],
            rules: Vec::new(),
        })
        .unwrap()
    };
    assert_eq!(read(NF_ACCEPT), read(NF_ACCEPT));
    assert_ne!(read(NF_ACCEPT), read(0));
}

#[test]
fn a_table_that_lacks_a_chain_of_the_plan_is_not_the_plan() {
    let plan = plan();
    let mut kernel = Fixed {
        tables: vec![table_body("filter_other", None), table_body(TABLE, Some(0))],
        chains: plan
            .chains
            .iter()
            .map(|c| chain_body(c.name, Some(NF_ACCEPT)))
            .collect(),
        rules: Vec::new(),
    };
    let rule_body = |chain: &str| {
        let mut w = Writer::default();
        w.nfgen(INET, 0);
        w.string(1, TABLE);
        w.string(2, chain);
        w.nested(4, |_| {});
        w.finish()
    };
    for c in &plan.chains {
        kernel
            .rules
            .extend(c.rules.iter().map(|_| rule_body(c.name)));
    }
    let whole = read_from(&kernel).unwrap().unwrap();
    assert!(whole.agrees_with(&plan));
    let mut dormant = kernel.tables.clone();
    dormant[1] = table_body(TABLE, Some(1));
    let dormant = Fixed {
        tables: dormant,
        chains: kernel.chains.clone(),
        rules: kernel.rules.clone(),
    };
    assert!(!read_from(&dormant).unwrap().unwrap().agrees_with(&plan));
    kernel.rules.pop();
    assert!(!read_from(&kernel).unwrap().unwrap().agrees_with(&plan));
    kernel.chains.pop();
    assert!(!read_from(&kernel).unwrap().unwrap().agrees_with(&plan));
}

#[test]
fn replies_to_inbound_flows_are_matched_on_the_established_and_related_bits() {
    let mut w = Writer::default();
    encode_match(&mut w, &Match::CtEstablished);
    let bytes = w.finish();
    assert!(
        bytes
            .windows(4)
            .any(|win| win == CT_STATE_ESTABLISHED_RELATED.to_ne_bytes()),
        "{bytes:?}"
    );
}
