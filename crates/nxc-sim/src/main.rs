//! Симулятор правил консенсуса.
//!
//! ```text
//! cargo run -p nxc-sim -- emission            # mainnet
//! cargo run -p nxc-sim -- emission testnet
//! ```
//! Результаты прогонов записываются в docs/JOURNAL.md.

mod blocks;
mod chainwork;
mod difficulty;
mod economy;
mod emission;
mod fallback;
mod fallback_attack;
mod fuzz;
mod light;
mod model;
mod network;
mod nodes;
mod selfish;
mod stage4;
mod state_growth;
mod supply;
mod timestamps;
mod verify_time;
mod voting;

use nxc_consensus::params::{MAINNET, REGTEST, TESTNET};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let net = match args.get(1).map(String::as_str) {
        None | Some("mainnet") => &MAINNET,
        Some("testnet") => &TESTNET,
        Some("regtest") => &REGTEST,
        Some(other) => {
            eprintln!("неизвестная сеть: {other}");
            return ExitCode::FAILURE;
        }
    };
    match args.first().map(String::as_str) {
        Some("emission") => {
            emission::run(net);
            ExitCode::SUCCESS
        }
        Some("chainwork") => {
            chainwork::run(net);
            ExitCode::SUCCESS
        }
        Some("difficulty") => {
            difficulty::run(net);
            ExitCode::SUCCESS
        }
        Some("fallback") => {
            fallback::run(net);
            ExitCode::SUCCESS
        }
        Some("fallback-attack") => {
            fallback_attack::run(net);
            ExitCode::SUCCESS
        }
        Some("supply") => {
            supply::run(net);
            ExitCode::SUCCESS
        }
        Some("timestamps") => {
            timestamps::run(net);
            ExitCode::SUCCESS
        }
        Some("selfish") => {
            selfish::run(net);
            ExitCode::SUCCESS
        }
        Some("voting") => {
            voting::run(net);
            ExitCode::SUCCESS
        }
        Some("nodes") => {
            nodes::run(net);
            ExitCode::SUCCESS
        }
        Some("blocks") => {
            blocks::run(net);
            ExitCode::SUCCESS
        }
        Some("state-growth") => {
            state_growth::run(net);
            ExitCode::SUCCESS
        }
        Some("verify-time") => {
            verify_time::run(net);
            ExitCode::SUCCESS
        }
        Some("propagation") => {
            network::propagation(net);
            ExitCode::SUCCESS
        }
        Some("partition") => {
            network::partition(net);
            ExitCode::SUCCESS
        }
        Some("sync") => {
            network::sync(net);
            ExitCode::SUCCESS
        }
        Some("eclipse") => {
            network::eclipse(net);
            ExitCode::SUCCESS
        }
        Some("storage-proof") => {
            network::storage_proof(net);
            ExitCode::SUCCESS
        }
        Some("load") => {
            network::load(net);
            ExitCode::SUCCESS
        }
        Some("spam-messages") => {
            network::spam_messages(net);
            ExitCode::SUCCESS
        }
        Some("testnet") => {
            stage4::testnet(net);
            ExitCode::SUCCESS
        }
        Some("upgrade") => {
            stage4::upgrade(net);
            ExitCode::SUCCESS
        }
        Some("economy") => {
            economy::run(net);
            ExitCode::SUCCESS
        }
        Some("light") => {
            light::run(net);
            ExitCode::SUCCESS
        }
        Some("fuzz") => {
            fuzz::run(net);
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("использование: nxc-sim <economy|light|emission|difficulty|chainwork|timestamps|fallback|fallback-attack|supply|selfish|voting|nodes|blocks|state-growth|verify-time|fuzz|propagation|partition|sync|eclipse|storage-proof|load|spam-messages|testnet|upgrade> [mainnet|testnet|regtest]");
            ExitCode::FAILURE
        }
    }
}
