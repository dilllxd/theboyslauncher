use super::*;
use crate::build_repair_operation_plan;
use shared::{LaunchPlan, LauncherEventKind};
use uuid::Uuid;

#[test]
fn launcher_event_log_records_plan_events_in_order() {
    let launch_plan = LaunchPlan {
        profile_id: "winterpack".to_owned(),
        profile_name: "WinterPack".to_owned(),
        java_executable: "java".to_owned(),
        working_dir: "C:/data/profiles/winterpack".to_owned(),
        arguments: Vec::new(),
        memory_mb: 4096,
        offline_username: "Builder".to_owned(),
    };
    let plan = build_repair_operation_plan("winterpack", &launch_plan);
    let log = LauncherEventLog::new();

    log.record_plan(&plan).expect("plan should record");
    let events = log.list(None).expect("events should list");

    assert_eq!(events.len(), plan.events.len());
    assert!(events
        .iter()
        .all(|event| event.occurred_at_unix_seconds > 0));
    assert!(events
        .iter()
        .all(|event| event.operation == Some(LauncherOperation::RepairProfile)));
    assert!(events
        .iter()
        .all(|event| event.subject_id.as_deref() == Some("winterpack")));
    assert_eq!(
        events.first().map(|event| &event.kind),
        Some(&LauncherEventKind::Queued)
    );
    assert_eq!(
        events.last().map(|event| &event.kind),
        Some(&LauncherEventKind::Completed)
    );
}

#[test]
fn launcher_event_log_notifies_subscribers() {
    let launch_plan = LaunchPlan {
        profile_id: "winterpack".to_owned(),
        profile_name: "WinterPack".to_owned(),
        java_executable: "java".to_owned(),
        working_dir: "C:/data/profiles/winterpack".to_owned(),
        arguments: Vec::new(),
        memory_mb: 4096,
        offline_username: "Builder".to_owned(),
    };
    let plan = build_repair_operation_plan("winterpack", &launch_plan);
    let log = LauncherEventLog::new();
    let subscriber = log.subscribe().expect("subscriber should register");

    log.record_plan(&plan).expect("plan should record");

    let received = (0..plan.events.len())
        .map(|_| {
            subscriber
                .recv_timeout(std::time::Duration::from_millis(100))
                .expect("event should be broadcast")
        })
        .collect::<Vec<_>>();
    assert_eq!(received.len(), plan.events.len());
    assert!(received
        .iter()
        .zip(plan.events.iter())
        .all(|(received, planned)| {
            received.id == planned.id
                && received.operation_id == planned.operation_id
                && received.kind == planned.kind
                && received.message == planned.message
                && received.progress_percent == planned.progress_percent
                && received.operation == Some(plan.operation.clone())
                && received.subject_id.as_deref() == Some(plan.subject_id.as_str())
                && received.occurred_at_unix_seconds > 0
        }));
}

#[test]
fn launcher_event_log_records_single_live_event() {
    let log = LauncherEventLog::with_capacity(1);
    let subscriber = log.subscribe().expect("subscriber should register");
    let operation_id = Uuid::new_v4();
    let event = LauncherEvent {
        id: Uuid::new_v4(),
        operation_id,
        operation: Some(LauncherOperation::DownloadArtifacts),
        subject_id: Some("winterpack".to_owned()),
        kind: LauncherEventKind::Downloading,
        message: "Downloaded file: client.jar (client jar, 45.2 MB)".to_owned(),
        progress_percent: Some(50),
        occurred_at_unix_seconds: 0,
    };

    let snapshot = log
        .record_event(event.clone())
        .expect("event should record");
    let received = subscriber
        .recv_timeout(std::time::Duration::from_millis(100))
        .expect("event should broadcast");

    assert_eq!(snapshot.len(), 1);
    assert_eq!(snapshot[0].operation_id, operation_id);
    assert_eq!(
        snapshot[0].operation,
        Some(LauncherOperation::DownloadArtifacts)
    );
    assert_eq!(snapshot[0].subject_id.as_deref(), Some("winterpack"));
    assert!(snapshot[0].occurred_at_unix_seconds > 0);
    assert_eq!(received.id, event.id);
    assert_eq!(
        received.operation,
        Some(LauncherOperation::DownloadArtifacts)
    );
    assert_eq!(received.subject_id.as_deref(), Some("winterpack"));
    assert!(received.occurred_at_unix_seconds > 0);
}

#[test]
fn launcher_event_log_ignores_dropped_subscribers() {
    let launch_plan = LaunchPlan {
        profile_id: "winterpack".to_owned(),
        profile_name: "WinterPack".to_owned(),
        java_executable: "java".to_owned(),
        working_dir: "C:/data/profiles/winterpack".to_owned(),
        arguments: Vec::new(),
        memory_mb: 4096,
        offline_username: "Builder".to_owned(),
    };
    let plan = build_repair_operation_plan("winterpack", &launch_plan);
    let log = LauncherEventLog::new();
    let dropped = log.subscribe().expect("subscriber should register");
    drop(dropped);
    let live = log.subscribe().expect("subscriber should register");

    log.record_plan(&plan).expect("plan should record");

    let event = live
        .recv_timeout(std::time::Duration::from_millis(100))
        .expect("live subscriber should receive event");
    assert_eq!(event.id, plan.events[0].id);
    assert_eq!(event.kind, plan.events[0].kind);
    assert!(event.occurred_at_unix_seconds > 0);
}

#[test]
fn launcher_event_log_keeps_newest_events_within_capacity() {
    let launch_plan = LaunchPlan {
        profile_id: "winterpack".to_owned(),
        profile_name: "WinterPack".to_owned(),
        java_executable: "java".to_owned(),
        working_dir: "C:/data/profiles/winterpack".to_owned(),
        arguments: Vec::new(),
        memory_mb: 4096,
        offline_username: "Builder".to_owned(),
    };
    let plan = build_repair_operation_plan("winterpack", &launch_plan);
    let log = LauncherEventLog::with_capacity(3);

    log.record_plan(&plan).expect("plan should record");
    let events = log.list(None).expect("events should list");

    assert_eq!(events.len(), 3);
    assert_eq!(
        events.first().map(|event| &event.kind),
        Some(&LauncherEventKind::Downloading)
    );
    assert_eq!(
        events.last().map(|event| &event.kind),
        Some(&LauncherEventKind::Completed)
    );
}
