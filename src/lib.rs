#![forbid(unsafe_code)]
//! SigmaOS-dynamic-user — user account lifecycle management.
//!
//! Parses /etc/passwd, /etc/group, /etc/shadow formats and wraps
//! shadow-utils (useradd/usermod/userdel/chage) for lifecycle
//! operations with dry-run planning.

use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasswdEntry {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub gecos: String,
    pub home: String,
    pub shell: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShadowEntry {
    pub name: String,
    pub hash: String,
    pub last_change: i64,
    pub min_days: i64,
    pub max_days: i64,
    pub warn_days: i64,
    pub inactive_days: i64,
    pub expire_date: i64,
}

impl ShadowEntry {
    /// Days until password expiry; negative = already expired;
    /// None = non-expiring (max_days <= 0).
    pub fn days_to_expiry(&self, today: i64) -> Option<i64> {
        if self.max_days <= 0 {
            return None;
        }
        Some(self.last_change + self.max_days - today)
    }
    pub fn is_locked(&self) -> bool {
        self.hash.starts_with('!') || self.hash.starts_with('*')
    }
    pub fn is_expired(&self, today: i64) -> bool {
        self.expire_date > 0 && today >= self.expire_date
    }
}

/// Parse /etc/passwd content.
pub fn parse_passwd(text: &str) -> Vec<PasswdEntry> {
    text.lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            if f.len() < 7 {
                return None;
            }
            Some(PasswdEntry {
                name: f[0].to_string(),
                uid: f[2].parse().unwrap_or(0),
                gid: f[3].parse().unwrap_or(0),
                gecos: f[4].to_string(),
                home: f[5].to_string(),
                shell: f[6].to_string(),
            })
        })
        .collect()
}

/// Parse /etc/shadow content (colon-separated, 9 fields).
pub fn parse_shadow(text: &str) -> Vec<ShadowEntry> {
    text.lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            if f.len() < 9 {
                return None;
            }
            let num = |i: usize| f.get(i).and_then(|s| s.parse().ok()).unwrap_or(0);
            Some(ShadowEntry {
                name: f[0].to_string(),
                hash: f[1].to_string(),
                last_change: num(2),
                min_days: num(3),
                max_days: num(4),
                warn_days: num(5),
                inactive_days: num(6),
                expire_date: num(7),
            })
        })
        .collect()
}

/// Load passwd/shadow from disk; shadow may be unreadable → empty.
pub fn load(root: &Path) -> (Vec<PasswdEntry>, Vec<ShadowEntry>) {
    let pw = std::fs::read_to_string(root.join("etc/passwd"))
        .map(|t| parse_passwd(&t))
        .unwrap_or_default();
    let sh = std::fs::read_to_string(root.join("etc/shadow"))
        .map(|t| parse_shadow(&t))
        .unwrap_or_default();
    (pw, sh)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Add,
    Modify,
    Remove,
}

impl Plan {
    pub fn op_name(&self) -> &'static str {
        match self.op {
            Op::Add => "add",
            Op::Modify => "modify",
            Op::Remove => "remove",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub user: String,
    pub op: Op,
    pub argv: Vec<String>,
    pub reason: String,
}

/// Build an add-user plan (does not execute).
pub fn plan_add(user: &str, shell: &str, home: &str, create_home: bool) -> Plan {
    let mut argv = vec![
        "useradd".to_string(),
        "-m".to_string(),
        "-s".to_string(),
        shell.to_string(),
        "-d".to_string(),
        home.to_string(),
        user.to_string(),
    ];
    if !create_home {
        argv.retain(|a| a != "-m");
    }
    Plan {
        user: user.to_string(),
        op: Op::Add,
        argv,
        reason: "create account".into(),
    }
}

/// Build a lock/expire plan.
pub fn plan_lock(user: &str) -> Plan {
    Plan {
        user: user.to_string(),
        op: Op::Modify,
        argv: vec!["usermod".into(), "-L".into(), user.into()],
        reason: "lock password".into(),
    }
}

/// Build a remove plan (no -r unless asked).
pub fn plan_remove(user: &str, remove_home: bool) -> Plan {
    let mut argv = vec!["userdel".to_string()];
    if remove_home {
        argv.push("-r".into());
    }
    argv.push(user.to_string());
    Plan {
        user: user.to_string(),
        op: Op::Remove,
        argv,
        reason: if remove_home {
            "remove account + home".into()
        } else {
            "remove account".into()
        },
    }
}

/// Audit: users with expiring/expired passwords or locked accounts.
pub fn audit(shadow: &[ShadowEntry], today: i64, warn_days: i64) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for s in shadow {
        if s.is_locked() {
            out.push((s.name.clone(), "locked or passwordless".into()));
        }
        if let Some(d) = s.days_to_expiry(today) {
            if d < 0 {
                out.push((s.name.clone(), "password expired".into()));
            } else if d <= warn_days {
                out.push((s.name.clone(), format!("password expires in {d}d")));
            }
        }
        if s.is_expired(today) {
            out.push((s.name.clone(), "account expired".into()));
        }
    }
    out
}

/// uid→name map for reporting.
pub fn uid_map(pw: &[PasswdEntry]) -> BTreeMap<u32, String> {
    pw.iter().map(|p| (p.uid, p.name.clone())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_passwd_roundtrip() {
        let t =
            "root:x:0:0:root:/root:/bin/bash\ndaemon:x:1:1:daemon:/usr/sbin:/usr/sbin/nologin\n";
        let v = parse_passwd(t);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].name, "root");
        assert_eq!(v[0].uid, 0);
        assert_eq!(v[1].shell, "/usr/sbin/nologin");
    }

    #[test]
    fn shadow_expiry_math() {
        let s = ShadowEntry {
            name: "u".into(),
            hash: "$6$x".into(),
            last_change: 19000,
            min_days: 0,
            max_days: 90,
            warn_days: 7,
            inactive_days: 0,
            expire_date: 0,
        };
        assert_eq!(s.days_to_expiry(19000), Some(90));
        assert_eq!(s.days_to_expiry(19080), Some(10));
        assert_eq!(s.days_to_expiry(19095), Some(-5));
    }

    #[test]
    fn locked_and_expired_detection() {
        let s = ShadowEntry {
            name: "x".into(),
            hash: "!locked".into(),
            last_change: 0,
            min_days: 0,
            max_days: 0,
            warn_days: 0,
            inactive_days: 0,
            expire_date: 100,
        };
        assert!(s.is_locked());
        assert!(s.is_expired(150));
        assert!(!s.is_expired(50));
        assert_eq!(s.days_to_expiry(0), None); // max_days=0
    }

    #[test]
    fn plan_add_remove() {
        let p = plan_add("alice", "/bin/bash", "/home/alice", true);
        assert_eq!(p.op, Op::Add);
        assert!(p.argv.contains(&"-m".to_string()));
        let r = plan_remove("alice", true);
        assert!(r.argv.contains(&"-r".to_string()));
        assert_eq!(r.argv.last().unwrap(), "alice");
    }
}
