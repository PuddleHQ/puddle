// SPDX-License-Identifier: AGPL-3.0-or-later
//! One test binary for every area below, so the shared support code compiles and links once.

mod fuzz_corpus;
mod hostile_input;
mod hostile_slowloris;
mod pki;
mod plain_keepalive;
mod pull;
mod route;
mod rules_during_a_build;
mod ssh;
mod upstream;
