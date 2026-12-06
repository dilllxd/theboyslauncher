//! Memory-only snapshot, no process enumeration or idle polling.
use serde::{Deserialize, Serialize};
use shared::ProfileSummary;
#[derive(Clone, Copy, Debug)]
pub struct Machine {
    pub total: u32,
    pub available: u32,
}
impl Machine {
    pub fn detect() -> Self {
        let mut system = sysinfo::System::new();
        system.refresh_memory_specifics(sysinfo::MemoryRefreshKind::new().with_ram());
        Self {
            total: (system.total_memory() / 1048576).min(u32::MAX as u64) as u32,
            available: (system.available_memory() / 1048576).min(u32::MAX as u64) as u32,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Policy {
    pub manual_mb: Option<u32>,
    pub min_mb: Option<u32>,
    pub recommended_mb: Option<u32>,
}
#[derive(Clone, Debug)]
pub struct Choice {
    pub heap: u32,
    pub initial: u32,
    pub explanation: String,
    pub warning: Option<String>,
}
pub fn pick(m: Machine, p: Policy) -> Choice {
    let minimum = p.min_mb.unwrap_or(2048).clamp(512, 131072);
    let recommended = p.recommended_mb.unwrap_or(4096).max(minimum).min(131072);
    let reserve = 3072.max(m.total / 4);
    // Available already excludes active applications. Leave room for the OS, native
    // Minecraft allocations and the launcher, even when the recommendation cannot fit.
    let safe = m.available.min(m.total).saturating_sub(reserve);
    let cap = 12288.max(recommended.min(131072));
    let auto = (safe.min(recommended).min(cap) / 256 * 256).max(512);
    let heap = p.manual_mb.map(|n| n.clamp(512, 131072)).unwrap_or(auto);
    let warning = if m.total == 0 {
        Some("Could not read system memory. Check your memory setting before playing.".into())
    } else if m.total < minimum || safe < minimum {
        Some(format!("This pack needs at least {} GB. Close other apps or use a PC with more memory. Only {} GB is safe right now.", gb(minimum), gb(safe)))
    } else if heap > safe {
        Some("This manual setting leaves too little memory for Windows and other apps.".into())
    } else if heap < minimum {
        Some(format!(
            "Below this pack's minimum of {} GB. It may not start.",
            gb(minimum)
        ))
    } else {
        None
    };
    let reason = if p.manual_mb.is_some() {
        "your manual setting"
    } else if heap >= recommended {
        "recommended for this pack"
    } else {
        "leaving room for your PC"
    };
    Choice {
        heap,
        initial: 512.min(heap).max(heap.min(1024)),
        explanation: format!("Using {} GB, {reason}", gb(heap)),
        warning,
    }
}
pub fn gb(mb: u32) -> String {
    if mb.is_multiple_of(1024) {
        (mb / 1024).to_string()
    } else {
        format!("{:.1}", mb as f32 / 1024.)
    }
}
pub fn apply(profile: &mut ProfileSummary, choice: &Choice) {
    profile.memory_mb = choice.heap;
    // Memory flags are provided via per-launch LauncherSettings, never raw args.
    profile
        .jvm_args
        .retain(|a| !a.starts_with("-Xms") && !a.starts_with("-Xmx"));
    // G1 is supported on Java 8 and is the default on modern Java. Do not append
    // competing collectors, experimental flags, or outdated Aikar tuning.
    if !profile
        .jvm_args
        .iter()
        .any(|a| a.contains("Use") && a.contains("GC"))
    {
        profile.jvm_args.push("-XX:+UseG1GC".into());
    }
}
pub fn load(id: &str) -> Policy {
    crate::library::profile_root(id)
        .ok()
        .and_then(|r| crate::library::child(&r, std::path::Path::new(".memory.json")).ok())
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}
pub fn save(id: &str, p: Policy) -> anyhow::Result<()> {
    let root = crate::library::profile_root(id)?;
    crate::store::atomic_json(
        &crate::library::child(&root, std::path::Path::new(".memory.json"))?,
        &p,
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn machine_sizes_and_busy_pcs() {
        let p = Policy {
            min_mb: Some(4096),
            recommended_mb: Some(6144),
            ..Policy::default()
        };
        for (total, available, expected) in [
            (4096, 3072, 512),
            (8192, 7168, 4096),
            (16384, 14336, 6144),
            (32768, 20000, 6144),
            (65536, 60000, 6144),
            (16384, 6000, 1792),
        ] {
            let c = pick(Machine { total, available }, p);
            assert_eq!(c.heap, expected);
            assert!(c.initial <= c.heap && c.initial <= 1024);
        }
        assert!(pick(
            Machine {
                total: 4096,
                available: 3000
            },
            p
        )
        .warning
        .is_some());
    }
    #[test]
    fn manual_and_explicit_large_pack() {
        let m = Machine {
            total: 65536,
            available: 60000,
        };
        assert_eq!(pick(m, Policy::default()).heap, 4096);
        assert_eq!(
            pick(
                m,
                Policy {
                    recommended_mb: Some(20480),
                    ..Policy::default()
                }
            )
            .heap,
            20480
        );
        let c = pick(
            Machine {
                total: 8192,
                available: 6000,
            },
            Policy {
                manual_mb: Some(8192),
                ..Policy::default()
            },
        );
        assert!(c.warning.is_some());
    }
    #[test]
    fn jvm_flags_do_not_duplicate_collectors() {
        let mut p = crate::model::sample_profiles().remove(0);
        p.jvm_args = vec!["-XX:+UseZGC".into(), "-Xms6000M".into()];
        apply(
            &mut p,
            &pick(
                Machine {
                    total: 16384,
                    available: 14000,
                },
                Policy::default(),
            ),
        );
        assert!(!p.jvm_args.iter().any(|a| a.contains("G1")));
        assert_eq!(p.memory_mb, 4096);
    }
}
