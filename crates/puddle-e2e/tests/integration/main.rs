// SPDX-License-Identifier: AGPL-3.0-or-later
//! One test binary for every area below, so the shared support code compiles and links once.

mod rig;

mod api_unreachable;
mod corporate_lab;
mod corporate_lab_windows;
mod corporate_reroute;
mod flapping_link;
mod forgejo_lab;
mod forgejo_lab_program;
mod forward_unreachable;
mod front_unreachable;
mod git_inject;
mod git_lab;
mod hostile_flood_names;
mod hostile_listeners;
mod hostile_names;
mod image_pull_company_proxy;
mod image_pull_intercepting_proxy;
mod image_pull_layer_connections;
mod image_pull_resume;
mod ip_deny;
mod large_transfers;
mod lossy_links;
mod name_proxy;
mod network_failure_text;
mod node_fetch;
mod offline_clone;
mod offline_pull;
mod private_access;
mod proxy_agent_store;
mod pull_registry;
mod slow_download_isolation;
mod slow_link_tools;
mod squid_upstream;
mod stall_meter;
mod standing_lab;
mod stub_dns;
mod ui_cpu_limits;
mod ui_fixture;
mod web_host;
