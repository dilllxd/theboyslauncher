//! Read-only update metadata and pack-scoped process policy.
use anyhow::Result;
use shared::{ManagedProcessState, ManagedProcessSummary, ProfileSummary};

pub fn profile_of(process: &ManagedProcessSummary) -> Option<&str> {
    process
        .command
        .env
        .iter()
        .find(|e| e.key == "THEBOYSLAUNCHER_PROFILE_ID")
        .map(|e| e.value.as_str())
}

fn running_profile(process: &ManagedProcessSummary) -> Option<&str> {
    match process.state {
        ManagedProcessState::Running | ManagedProcessState::StopRequested => profile_of(process),
        ManagedProcessState::Exited => None,
    }
}

pub fn running_profiles(processes: &[ManagedProcessSummary]) -> Vec<String> {
    let mut ids: Vec<_> = processes
        .iter()
        .filter_map(running_profile)
        .map(str::to_owned)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

pub fn owns_running_process(process: &ManagedProcessSummary, pack_id: &str) -> bool {
    running_profile(process) == Some(pack_id)
}

pub fn stop_targets(processes: &[ManagedProcessSummary], pack_id: &str) -> Vec<String> {
    processes
        .iter()
        .filter(|p| owns_running_process(p, pack_id))
        .map(|p| p.id.to_string())
        .collect()
}

pub fn close_to_update(name: &str) -> String {
    format!("Close Minecraft to update {name}")
}

pub fn apply_blocked(
    processes: &[ManagedProcessSummary],
    pack_id: &str,
    name: &str,
) -> Option<String> {
    processes
        .iter()
        .any(|p| owns_running_process(p, pack_id))
        .then(|| close_to_update(name))
}

/// Fetch only pack.toml. No process guard, profile writes, resolution, or downloads.
pub async fn check(
    pack: &crate::store::Pack,
    installed: &ProfileSummary,
) -> Result<Option<String>> {
    let info = launcher_core::fetch_packwiz_pack_info(&pack.entry.pack_url).await?;
    if installed.installed_pack_version.as_deref() == Some(info.pack_version.as_str()) {
        return Ok(None);
    }

    let label = |s: &str| crate::model::clean(s).chars().take(48).collect::<String>();
    let offered = label(&info.pack_version);
    let mut summary = match installed.installed_pack_version.as_deref() {
        Some(old) => format!("Pack version {} → {offered}", label(old)),
        None => format!("Available version {offered}"),
    };
    if info.minecraft_version != installed.game_version {
        summary.push_str(&format!(
            "\nMinecraft {} → {}",
            label(&installed.game_version),
            label(&info.minecraft_version)
        ));
    }
    if info.loader != installed.loader {
        summary.push_str(&format!(
            "\n{} → {}",
            crate::model::loader(&installed.loader),
            crate::model::loader(&info.loader)
        ));
    }
    Ok(Some(summary))
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::{ProcessCommandSpec, ProcessEnvVar};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn process(pack_id: &str, state: ManagedProcessState) -> ManagedProcessSummary {
        ManagedProcessSummary {
            id: uuid::Uuid::new_v4(),
            process_id: 123,
            command: ProcessCommandSpec {
                executable: "fixture-only".into(),
                args: vec![],
                working_dir: ".".into(),
                env: vec![ProcessEnvVar {
                    key: "THEBOYSLAUNCHER_PROFILE_ID".into(),
                    value: pack_id.into(),
                }],
            },
            state,
            stop_requested: false,
            exit_code: None,
            started_at_unix_seconds: 0,
            exited_at_unix_seconds: None,
            runtime_seconds: 0,
            total_output_line_count: 0,
            dropped_output_line_count: 0,
            output: vec![],
        }
    }

    #[tokio::test]
    async fn check_reads_only_metadata_while_pack_is_running() {
        let running = process("winterpack", ManagedProcessState::Running);
        assert!(owns_running_process(&running, "winterpack"));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = [0; 4096];
                let size = stream.read(&mut request).await.unwrap();
                assert!(std::str::from_utf8(&request[..size])
                    .unwrap()
                    .starts_with("GET /pack.toml "));
                let body = "name = \"WinterPack\"\nversion = \"2.0\"\npack-format = \"packwiz:1.1.0\"\n[index]\nfile = \"index.toml\"\nhash-format = \"sha256\"\nhash = \"0000000000000000000000000000000000000000000000000000000000000000\"\n[versions]\nminecraft = \"1.21.1\"\n";
                stream
                    .write_all(
                        format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
            }
        });
        let mut pack: crate::store::Pack = serde_json::from_str(crate::store::BUNDLED)
            .map(|mut packs: Vec<crate::store::Pack>| packs.remove(0))
            .unwrap();
        pack.entry.pack_url = format!("http://{address}/pack.toml");
        let mut installed = crate::model::sample_profiles().remove(0);
        installed.id = "winterpack".into();
        installed.game_version = "1.20.1".into();
        installed.loader = shared::ModLoader::Fabric;
        installed.installed_pack_version = Some("1.0".into());
        let before = serde_json::to_value(&installed).unwrap();
        let summary = check(&pack, &installed).await.unwrap().unwrap();
        assert!(summary.contains("Pack version 1.0 → 2.0"));
        assert!(summary.contains("Minecraft 1.20.1 → 1.21.1"));
        assert!(summary.contains("Fabric → Vanilla"));
        assert_eq!(before, serde_json::to_value(&installed).unwrap());
        assert!(owns_running_process(&running, "winterpack"));
        installed.installed_pack_version = Some("2.0".into());
        assert!(check(&pack, &installed).await.unwrap().is_none());
        server.await.unwrap();
    }

    #[test]
    fn running_packs_stay_busy_until_exit_and_appear_only_once() {
        let mut unrelated = process("missing", ManagedProcessState::Running);
        unrelated.command.env.clear();
        let stopping = process("winter", ManagedProcessState::StopRequested);
        assert!(owns_running_process(&stopping, "winter"));
        let rows = [
            stopping,
            process("summer", ManagedProcessState::Running),
            process("summer", ManagedProcessState::Running),
            process("spring", ManagedProcessState::Exited),
            unrelated,
        ];
        assert_eq!(running_profiles(&rows), ["summer", "winter"]);
    }

    #[test]
    fn apply_block_copy_and_stop_only_target_own_pack() {
        let own = process("winterpack", ManagedProcessState::Running);
        let other = process("summerpack", ManagedProcessState::Running);
        let exited = process("winterpack", ManagedProcessState::Exited);
        let processes = [own.clone(), other, exited];
        assert_eq!(
            apply_blocked(&processes, "winterpack", "WinterPack"),
            Some("Close Minecraft to update WinterPack".into())
        );
        assert_eq!(
            apply_blocked(&processes, "personalpack", "Personal pack"),
            None
        );
        let ids = stop_targets(&processes, "winterpack");
        assert_eq!(ids, vec![own.id.to_string()]);
        assert_eq!(
            close_to_update("WinterPack"),
            "Close Minecraft to update WinterPack"
        );
    }
}
