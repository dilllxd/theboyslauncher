use super::*;
use crate::tests::{
    generated_forge_version_json_fixture, http_response, serve_http_responses, write_zip_archive,
};
use md5::Md5;
use sha2::Sha512;
use std::fs;
use std::sync::atomic::Ordering;

fn fixture(destination: &Path) -> DownloadItem {
    DownloadItem {
        id: "fixture".into(),
        kind: DownloadKind::ClientJar,
        url: "https://example.invalid/client.jar".into(),
        sha1: None,
        sha256: None,
        sha512: None,
        md5: None,
        murmur2: None,
        size: None,
        destination: display_path(destination),
    }
}

#[tokio::test]
async fn download_item_rejects_non_http_urls_before_requesting() {
    let root = tempfile::tempdir().unwrap();
    let item = DownloadItem {
        url: "file:///C:/temp/client.jar".into(),
        ..fixture(&root.path().join("client.jar"))
    };
    let error = download_item(&item).await.unwrap_err();
    assert!(!error.to_string().contains(&item.url));
    assert!(!Path::new(&item.destination).exists());
}

#[tokio::test]
async fn download_item_retries_transient_status_and_interrupted_body() {
    let root = tempfile::tempdir().unwrap();
    let bytes = b"hello retry";
    let (url, requests) = serve_http_responses(vec![
        http_response("503 Service Unavailable", ""),
        "HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\nhello".into(),
        http_response("200 OK", "hello retry"),
    ]);
    let item = DownloadItem {
        url,
        sha1: Some(sha1_hex(bytes)),
        size: Some(bytes.len() as u64),
        ..fixture(&root.path().join("client.jar"))
    };
    assert_eq!(
        download_item(&item).await.unwrap(),
        DownloadOutcome::Downloaded
    );
    assert_eq!(requests.load(Ordering::SeqCst), 3);
    assert_eq!(fs::read(&item.destination).unwrap(), bytes);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    // The fixture server is already closed, so this must be a cache hit.
    assert_eq!(
        download_item(&item).await.unwrap(),
        DownloadOutcome::AlreadyPresent
    );
}

#[tokio::test]
async fn failed_transfers_keep_the_previous_file_and_remove_staging() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("client.jar");
    fs::write(&path, b"old").unwrap();
    for (response, attempts, reason) in [
        (
            http_response("404 Not Found", "missing"),
            1,
            "HTTP status 404",
        ),
        (
            http_response("206 Partial Content", "valid"),
            1,
            "HTTP status 206",
        ),
        (http_response("200 OK", "wrong"), 1, "sha1 mismatch"),
        (http_response("200 OK", "longer"), 1, "size mismatch"),
        (
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nlonger".into(),
            1,
            "size mismatch",
        ),
        (
            "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nabc".into(),
            3,
            "after 3 attempt(s)",
        ),
    ] {
        let (url, requests) = serve_http_responses(vec![response; attempts]);
        let item = DownloadItem {
            url,
            sha1: Some(sha1_hex(b"valid")),
            size: Some(5),
            ..fixture(&path)
        };
        let error = download_item(&item).await.unwrap_err();
        assert!(error.to_string().contains(reason), "{error}");
        assert!(!error.to_string().contains(&item.url));
        assert_eq!(requests.load(Ordering::SeqCst), attempts as u64);
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }
}

#[tokio::test]
async fn cancelled_download_discards_a_partly_written_file() {
    use tokio::io::AsyncReadExt;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("client.jar");
    fs::write(&path, b"old").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let item = DownloadItem {
        url: format!("http://{}/client", listener.local_addr().unwrap()),
        size: Some(4 * BUFFER_SIZE as u64),
        ..fixture(&path)
    };
    let task = tokio::spawn(download_owned(item));
    let _socket = tokio::time::timeout(Duration::from_secs(10), async {
        let (mut socket, _) = listener.accept().await.unwrap();
        socket.read_exact(&mut [0; 4]).await.unwrap();
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
            4 * BUFFER_SIZE
        );
        socket.write_all(header.as_bytes()).await.unwrap();
        socket.write_all(&vec![1; 2 * BUFFER_SIZE]).await.unwrap();
        while !fs::read_dir(root.path()).unwrap().flatten().any(|entry| {
            entry.path() != path && entry.metadata().is_ok_and(|metadata| metadata.len() > 0)
        }) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        socket
    })
    .await
    .expect("must stream to staging before the body ends");
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert_eq!(fs::read(&path).unwrap(), b"old");
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[tokio::test]
async fn destination_is_a_directory_does_not_retry_or_leave_staging() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("client.jar");
    fs::create_dir(&path).unwrap();
    let (url, requests) = serve_http_responses(vec![http_response("200 OK", "valid")]);
    let item = DownloadItem {
        url,
        ..fixture(&path)
    };
    assert!(download_item(&item).await.is_err());
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    assert!(path.is_dir());
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[test]
fn preserve_user_file_created_during_transfer() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("options.txt");
    let item = DownloadItem {
        kind: DownloadKind::PreservedPackFile,
        ..fixture(&path)
    };
    let mut staged = stage(&path).unwrap();
    staged.write_all(b"default").unwrap();
    fs::write(&path, b"user").unwrap();
    assert_eq!(
        persist(staged.into_temp_path(), &item).unwrap(),
        DownloadOutcome::AlreadyPresent
    );
    assert_eq!(fs::read(&path).unwrap(), b"user");
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[test]
fn download_retry_status_classification_is_conservative() {
    assert!(is_retryable_download_status(
        reqwest::StatusCode::SERVICE_UNAVAILABLE
    ));
    assert!(is_retryable_download_status(
        reqwest::StatusCode::TOO_MANY_REQUESTS
    ));
    assert!(!is_retryable_download_status(reqwest::StatusCode::OK));
    assert!(!is_retryable_download_status(
        reqwest::StatusCode::NOT_FOUND
    ));
}

#[test]
fn download_item_writer_persists_valid_bytes() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let bytes = b"hello launcher";
    let item = DownloadItem {
        id: "fixture".to_owned(),
        kind: DownloadKind::ClientJar,
        url: "https://example.invalid/client.jar".to_owned(),
        sha1: Some(sha1_hex(bytes)),
        sha256: None,
        sha512: None,
        md5: None,
        murmur2: None,
        size: Some(bytes.len() as u64),
        destination: display_path(&root.path().join("versions/fixture/client.jar")),
    };

    let outcome = write_download_item_bytes(&item, bytes).expect("bytes should write");

    assert_eq!(outcome, DownloadOutcome::Downloaded);
    assert!(download_item_matches(Path::new(&item.destination), &item).expect("match checks"));
}

#[test]
fn download_item_writer_replaces_existing_stale_pack_file() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let bytes = b"fresh pack config";
    let destination = root
        .path()
        .join("config/alexscaves_biome_generation/magnetic_caves.json");
    fs::create_dir_all(destination.parent().expect("destination has parent"))
        .expect("parent should create");
    fs::write(&destination, b"old config").expect("stale pack file should write");
    let item = DownloadItem {
        id: "winterpack-file-config-alexscaves-biome-generation-magnetic-caves-json".to_owned(),
        kind: DownloadKind::PackFile,
        url: "https://example.invalid/magnetic_caves.json".to_owned(),
        sha1: Some(sha1_hex(bytes)),
        sha256: None,
        sha512: None,
        md5: None,
        murmur2: None,
        size: Some(bytes.len() as u64),
        destination: display_path(&destination),
    };

    let neighbor = destination.with_extension("download");
    fs::write(&neighbor, b"unrelated").unwrap();
    let outcome = write_download_item_bytes(&item, bytes).expect("stale file should replace");

    assert_eq!(fs::read(neighbor).unwrap(), b"unrelated");
    assert_eq!(outcome, DownloadOutcome::Downloaded);
    assert_eq!(
        fs::read(&destination).expect("destination should read"),
        bytes
    );
    assert!(download_item_matches(&destination, &item).expect("match checks"));
}

#[test]
fn damaged_installer_can_be_repaired_without_accepting_bad_downloads() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("installer.jar");
    let item = DownloadItem {
        id: "forge-installer".into(),
        kind: DownloadKind::ModLoaderInstaller,
        url: "https://example.invalid/installer.jar".into(),
        destination: display_path(&path),
        sha1: None,
        sha256: None,
        sha512: None,
        md5: None,
        murmur2: None,
        size: None,
    };
    fs::write(&path, b"interrupted").unwrap();
    assert!(!download_item_matches(&path, &item).unwrap());
    assert!(write_download_item_bytes(&item, b"not a jar").is_err());
    assert_eq!(fs::read(&path).unwrap(), b"interrupted");
    let valid = dir.path().join("valid.jar");
    write_zip_archive(
        &valid,
        &[(
            "version.json",
            generated_forge_version_json_fixture().as_bytes(),
        )],
    );
    assert_eq!(
        write_download_item_bytes(&item, &fs::read(valid).unwrap()).unwrap(),
        DownloadOutcome::Downloaded
    );
    assert!(download_item_matches(&path, &item).unwrap());
}

#[test]
fn download_item_writer_skips_existing_valid_file() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let bytes = b"already here";
    let destination = root.path().join("libraries/example.jar");
    fs::create_dir_all(destination.parent().expect("destination has parent"))
        .expect("parent should create");
    fs::write(&destination, bytes).expect("fixture should write");
    let item = DownloadItem {
        id: "fixture".to_owned(),
        kind: DownloadKind::Library,
        url: "https://example.invalid/example.jar".to_owned(),
        sha1: Some(sha1_hex(bytes)),
        sha256: None,
        sha512: None,
        md5: None,
        murmur2: None,
        size: Some(bytes.len() as u64),
        destination: display_path(&destination),
    };

    let outcome = write_download_item_bytes(&item, bytes).expect("bytes should be accepted");

    assert_eq!(outcome, DownloadOutcome::AlreadyPresent);
}

#[test]
fn download_item_writer_rejects_sha1_mismatch() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let item = DownloadItem {
        id: "fixture".to_owned(),
        kind: DownloadKind::ClientJar,
        url: "https://example.invalid/client.jar".to_owned(),
        sha1: Some("0000000000000000000000000000000000000000".to_owned()),
        sha256: None,
        sha512: None,
        md5: None,
        murmur2: None,
        size: Some(5),
        destination: display_path(&root.path().join("client.jar")),
    };

    assert!(write_download_item_bytes(&item, b"hello").is_err());
    assert!(!Path::new(&item.destination).exists());
}

#[test]
fn download_item_writer_rejects_sha256_mismatch() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let item = DownloadItem {
        id: "fixture".to_owned(),
        kind: DownloadKind::PackFile,
        url: "https://example.invalid/config/example.toml".to_owned(),
        sha1: None,
        sha256: Some("0000000000000000000000000000000000000000000000000000000000000000".to_owned()),
        sha512: None,
        md5: None,
        murmur2: None,
        size: Some(5),
        destination: display_path(&root.path().join("config/example.toml")),
    };

    assert!(write_download_item_bytes(&item, b"hello").is_err());
    assert!(!Path::new(&item.destination).exists());
}

#[test]
fn download_item_writer_validates_sha512_and_md5() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let bytes = b"extra digest coverage";
    let item = DownloadItem {
        id: "fixture".to_owned(),
        kind: DownloadKind::PackFile,
        url: "https://example.invalid/config/example.toml".to_owned(),
        sha1: None,
        sha256: None,
        sha512: Some(format!("{:x}", Sha512::digest(bytes))),
        md5: Some(format!("{:x}", Md5::digest(bytes))),
        murmur2: None,
        size: Some(bytes.len() as u64),
        destination: display_path(&root.path().join("config/example.toml")),
    };

    let outcome = write_download_item_bytes(&item, bytes).expect("bytes should write");

    assert_eq!(outcome, DownloadOutcome::Downloaded);
    assert!(download_item_matches(Path::new(&item.destination), &item).expect("match checks"));
}

#[test]
fn download_item_writer_rejects_sha512_and_md5_mismatch() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let sha512_item = DownloadItem {
        id: "sha512-fixture".to_owned(),
        kind: DownloadKind::PackFile,
        url: "https://example.invalid/config/sha512.toml".to_owned(),
        sha1: None,
        sha256: None,
        sha512: Some("0".repeat(128)),
        md5: None,
        murmur2: None,
        size: Some(5),
        destination: display_path(&root.path().join("config/sha512.toml")),
    };
    let md5_item = DownloadItem {
        id: "md5-fixture".to_owned(),
        kind: DownloadKind::PackFile,
        url: "https://example.invalid/config/md5.toml".to_owned(),
        sha1: None,
        sha256: None,
        sha512: None,
        md5: Some("0".repeat(32)),
        murmur2: None,
        size: Some(5),
        destination: display_path(&root.path().join("config/md5.toml")),
    };

    assert!(write_download_item_bytes(&sha512_item, b"hello").is_err());
    assert!(write_download_item_bytes(&md5_item, b"hello").is_err());
    assert!(!Path::new(&sha512_item.destination).exists());
    assert!(!Path::new(&md5_item.destination).exists());
}

#[test]
fn download_item_writer_validates_murmur2() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let bytes = b"curseforge fingerprint coverage";
    let item = DownloadItem {
        id: "murmur2-fixture".to_owned(),
        kind: DownloadKind::PackFile,
        url: "https://example.invalid/mods/example.jar".to_owned(),
        sha1: None,
        sha256: None,
        sha512: None,
        md5: None,
        murmur2: Some("1066292213".into()),
        size: Some(bytes.len() as u64),
        destination: display_path(&root.path().join("mods/example.jar")),
    };

    let outcome = write_download_item_bytes(&item, bytes).expect("bytes should write");

    assert_eq!(outcome, DownloadOutcome::Downloaded);
    assert!(download_item_matches(Path::new(&item.destination), &item).expect("match checks"));
}

#[test]
fn download_item_writer_rejects_murmur2_mismatch() {
    let root = tempfile::tempdir().expect("tempdir should be available");
    let item = DownloadItem {
        id: "murmur2-fixture".to_owned(),
        kind: DownloadKind::PackFile,
        url: "https://example.invalid/mods/example.jar".to_owned(),
        sha1: None,
        sha256: None,
        sha512: None,
        md5: None,
        murmur2: Some("0".to_owned()),
        size: Some(5),
        destination: display_path(&root.path().join("mods/example.jar")),
    };

    assert!(write_download_item_bytes(&item, b"hello").is_err());
    assert!(!Path::new(&item.destination).exists());
}

#[test]
fn murmur2_fingerprint_ignores_whitespace_across_buffer_boundaries() {
    for (bytes, expected) in [
        (Vec::new(), "1540447798"),
        (b"a".to_vec(), "626045324"),
        (b"a b".to_vec(), "1692487918"),
        (b"a b\r\n\tc".to_vec(), "1621425345"),
        (b"ab\tcd".repeat(16001), "3805376273"),
    ] {
        let item = DownloadItem {
            id: "fingerprint".into(),
            kind: DownloadKind::PackFile,
            url: String::new(),
            destination: String::new(),
            sha1: None,
            sha256: None,
            sha512: None,
            md5: None,
            murmur2: Some(expected.into()),
            size: None,
        };
        validate_download_bytes(&item, &bytes).unwrap();
    }
}
