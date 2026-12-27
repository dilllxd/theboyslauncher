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
    // On high-memory hosts a quarter of installed RAM can exceed all the
    // memory still available. Bound the reserve independently of heap size.
    let reserve = (m.total / 4).clamp(3072, 8192);
    // Available already excludes active applications. Leave room for the OS, native
    // Minecraft allocations and the launcher, even when the recommendation cannot fit.
    let safe = m.available.min(m.total).saturating_sub(reserve);
    use launcher_core::{MAX_MEMORY_MB, MIN_MEMORY_MB};
    // Pack hints are in MiB. Rounding down can dip below a declared minimum.
    let auto = safe.min(recommended).clamp(MIN_MEMORY_MB, MAX_MEMORY_MB);
    let heap = p
        .manual_mb
        .map(|n| n.clamp(MIN_MEMORY_MB, MAX_MEMORY_MB))
        .unwrap_or(auto);
    let warning = if m.total == 0 {
        Some("Could not read system memory. Check your memory setting before playing.".into())
    } else if m.total < minimum || safe < minimum {
        Some(format!("This pack needs at least {} GB. Close other apps or use a PC with more memory. Only {} GB is safe right now.", gb(minimum), gb(safe)))
    } else if heap > safe {
        Some(
            "This manual setting leaves too little memory for your computer and other apps.".into(),
        )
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
        initial: heap.min(1024),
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
/// Optional launcher-specific packwiz hints, in MiB. Catalog policy wins.
pub fn with_manifest(root: &std::path::Path, mut policy: Policy) -> Policy {
    let read = || -> Option<toml::Value> {
        let path = crate::library::child(root, std::path::Path::new("pack.toml")).ok()?;
        if std::fs::metadata(&path).ok()?.len() > 65536 {
            return None;
        }
        std::fs::read_to_string(path).ok()?.parse().ok()
    };
    if let Some(doc) = read() {
        let value = |key: &str| {
            doc.get("options")
                .and_then(|v| v.get("theboys"))
                .and_then(|v| v.get(key))
                .or_else(|| doc.get(key))
                .and_then(toml::Value::as_integer)
                .and_then(|v| u32::try_from(v).ok())
                .filter(|v| (512..=131072).contains(v))
        };
        policy.min_mb = policy.min_mb.or_else(|| value("minRam"));
        policy.recommended_mb = policy.recommended_mb.or_else(|| value("recommendedRam"));
    }
    policy
}
pub fn load(id: &str) -> Policy {
    crate::library::profile_root(id)
        .map(|root| load_at(&root))
        .unwrap_or_default()
}
pub fn load_at(root: &std::path::Path) -> Policy {
    let policy = crate::library::child(root, std::path::Path::new(".memory.json"))
        .ok()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    with_manifest(root, policy)
}
pub fn policy_path(id: &str) -> anyhow::Result<std::path::PathBuf> {
    let root = crate::library::profile_root(id)?;
    crate::library::child(&root, std::path::Path::new(".memory.json"))
}
pub fn save(id: &str, p: Policy) -> anyhow::Result<()> {
    crate::store::atomic_json(&policy_path(id)?, &p)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn manifest_hints_are_optional_bounded_and_catalog_has_priority() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("pack.toml");
        std::fs::write(&path, "[options.theboys]\nminRam=4096\nrecommendedRam=6144").unwrap();
        let p = with_manifest(root.path(), Policy::default());
        assert_eq!(p.min_mb, Some(4096));
        assert_eq!(p.recommended_mb, Some(6144));
        let p = with_manifest(
            root.path(),
            Policy {
                min_mb: Some(2048),
                manual_mb: Some(5120),
                ..Policy::default()
            },
        );
        assert_eq!(p.min_mb, Some(2048));
        assert_eq!(p.recommended_mb, Some(6144));
        assert_eq!(p.manual_mb, Some(5120));
        std::fs::write(&path, "minRam=-1\nrecommendedRam=9999999").unwrap();
        let p = with_manifest(root.path(), Policy::default());
        assert!(p.min_mb.is_none() && p.recommended_mb.is_none());
        std::fs::write(&path, "not [toml").unwrap();
        assert!(with_manifest(root.path(), Policy::default())
            .min_mb
            .is_none());
    }
    #[test]
    fn large_memory_requests_stay_within_profile_limits() {
        for manual_mb in [None, Some(65536)] {
            let c = pick(
                Machine {
                    total: 131072,
                    available: 120000,
                },
                Policy {
                    manual_mb,
                    min_mb: Some(65536),
                    ..Policy::default()
                },
            );
            assert_eq!(c.heap, 32768);
            assert!(c.warning.is_some());
        }
    }
    #[test]
    fn automatic_memory_honors_unaligned_pack_hints_without_rounding_past_headroom() {
        let policy = Policy {
            min_mb: Some(5100),
            recommended_mb: Some(6100),
            ..Default::default()
        };
        for (available, heap) in [(11000, 6100), (9196, 5100), (9000, 4904)] {
            let choice = pick(
                Machine {
                    total: 16_384,
                    available,
                },
                policy,
            );
            assert_eq!(choice.heap, heap);
            assert_eq!(choice.warning.is_some(), heap < 5100);
        }
    }

    #[test]
    fn large_machines_leave_room_for_the_game_even_when_other_apps_are_busy() {
        let m = Machine {
            total: 65536,
            available: 12288,
        };
        assert_eq!(pick(m, Policy::default()).heap, 4096);
    }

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
            (16384, 6000, 1904),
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
