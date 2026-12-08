#![forbid(unsafe_code)]
// SPDX-License-Identifier: GPL-3.0-or-later
//! sigmaos-user — account lifecycle CLI.
//!
//! Usage:
//!   sigmaos-user list                      # passwd entries
//!   sigmaos-user shadow-audit [days]       # expiring/locked accounts
//!   sigmaos-user plan add|lock|remove <user> [opts]   # dry-run plan
//!
//! Env SIGMAOS_ROOT overrides / for chroot-style inspection.

use dynamic_user as lib;
use std::path::PathBuf;
use std::process::ExitCode;

fn today() -> i64 {
    // days since epoch via /proc/uptime-independent path:
    // use std::time → secs / 86400 (fine for audit granularity)
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| (d.as_secs() / 86400) as i64)
        .unwrap_or(0)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("usage: sigmaos-user <list|shadow-audit|plan> ...");
        return ExitCode::from(2);
    }
    let root = PathBuf::from(std::env::var("SIGMAOS_ROOT").unwrap_or_else(|_| "/".into()));
    match args[1].as_str() {
        "list" => {
            let (pw, _sh) = lib::load(&root);
            for p in &pw {
                println!("{:>6} {:<6} {:<16} {}", p.uid, p.gid, p.name, p.shell);
            }
            ExitCode::SUCCESS
        }
        "shadow-audit" => {
            let warn: i64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(14);
            let (_pw, sh) = lib::load(&root);
            let findings = lib::audit(&sh, today(), warn);
            if findings.is_empty() {
                println!("no account findings");
            }
            for (u, why) in &findings {
                println!("{u}: {why}");
            }
            if findings.iter().any(|(_, w)| w.contains("expired")) {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
        "plan" => {
            if args.len() < 4 {
                eprintln!("usage: sigmaos-user plan <add|lock|remove> <user> [opts]");
                return ExitCode::from(2);
            }
            let user = &args[3];
            let plan = match args[2].as_str() {
                "add" => lib::plan_add(user, "/bin/bash", &format!("/home/{user}"), true),
                "lock" => lib::plan_lock(user),
                "remove" => lib::plan_remove(user, args.iter().any(|a| a == "--remove-home")),
                other => {
                    eprintln!("unknown op {other}");
                    return ExitCode::from(2);
                }
            };
            println!("# {} {}: {}", plan.op_name(), plan.user, plan.reason);
            println!("{}", plan.argv.join(" "));
            println!("# dry-run — rerun with --yes via sigmaos-user apply to execute");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("usage: sigmaos-user <list|shadow-audit|plan> ...");
            ExitCode::from(2)
        }
    }
}
