use super::*;
use crate::tests::{
    generated_forge_version_json_fixture, http_response, serve_http_responses, write_zip_archive,
};
use md5::Md5;
use sha2::{Sha256, Sha512};
use std::fs;
use std::sync::atomic::Ordering;

pub(super) fn fixture(destination: &Path) -> DownloadItem {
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
        // Windows directory entries can report a stale length until the writer
        // closes. Verify actual staged bytes while the HTTP body is still open.
        while !fs::read_dir(root.path()).unwrap().flatten().any(|entry| {
            entry.path() != path
                && fs::read(entry.path()).is_ok_and(|data| data.first() == Some(&1))
        }) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        socket
    })
    .await
    .expect("must stream to staging before the body ends");
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    // An in-flight Tokio file write can briefly keep a delete-pending handle open.
    tokio::time::timeout(Duration::from_secs(2), async {
        while fs::read_dir(root.path()).unwrap().count() != 1 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("cancelled staging file should disappear");
    assert_eq!(fs::read(&path).unwrap(), b"old");
}

#[tokio::test]
async fn failed_rename_does_not_retry_or_leave_staging() {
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

#[tokio::test]
async fn streamed_download_and_cache_agree_on_all_digests_across_buffer_boundaries() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("versions/fixture/client.jar");
    let body = "ab\tcd".repeat(16001);
    let bytes = body.as_bytes();
    let (url, requests) = serve_http_responses(vec![http_response("200 OK", &body)]);
    let item = DownloadItem {
        url,
        sha1: Some(sha1_hex(bytes)),
        sha256: Some(format!("{:x}", Sha256::digest(bytes))),
        sha512: Some(format!("{:x}", Sha512::digest(bytes))),
        md5: Some(format!("{:x}", Md5::digest(bytes))),
        murmur2: Some("3805376273".into()),
        size: Some(bytes.len() as u64),
        ..fixture(&path)
    };
    assert_eq!(
        download_item(&item).await.unwrap(),
        DownloadOutcome::Downloaded
    );
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert!(download_item_matches(&path, &item).unwrap());
    assert_eq!(
        write_download_item_bytes(&item, b"irrelevant").unwrap(),
        DownloadOutcome::AlreadyPresent
    );
    fs::write(&path, vec![0; bytes.len()]).unwrap();
    assert!(!download_item_matches(&path, &item).unwrap());
    assert_eq!(
        write_download_item_bytes(&item, bytes).unwrap(),
        DownloadOutcome::Downloaded
    );
    assert_eq!(fs::read(&path).unwrap(), bytes);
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
        kind: DownloadKind::PackFile,
        sha1: Some(sha1_hex(bytes)),
        size: Some(bytes.len() as u64),
        ..fixture(&destination)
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
        kind: DownloadKind::ModLoaderInstaller,
        ..fixture(&path)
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
fn mismatching_digests_never_create_a_file() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("client.jar");
    for (digest, item) in [
        (
            "sha1",
            DownloadItem {
                sha1: Some("0".repeat(40)),
                ..fixture(&path)
            },
        ),
        (
            "sha256",
            DownloadItem {
                sha256: Some("0".repeat(64)),
                ..fixture(&path)
            },
        ),
        (
            "sha512",
            DownloadItem {
                sha512: Some("0".repeat(128)),
                ..fixture(&path)
            },
        ),
        (
            "md5",
            DownloadItem {
                md5: Some("0".repeat(32)),
                ..fixture(&path)
            },
        ),
        (
            "murmur2",
            DownloadItem {
                murmur2: Some("0".into()),
                ..fixture(&path)
            },
        ),
    ] {
        let error = write_download_item_bytes(&item, b"hello").unwrap_err();
        assert!(
            error.to_string().contains(&format!("{digest} mismatch")),
            "{error}"
        );
        assert!(!path.exists());
    }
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
            murmur2: Some(expected.into()),
            ..fixture(Path::new("unused"))
        };
        validate_download_bytes(&item, &bytes).unwrap();
    }
}

#[tokio::test]
async fn interrupted_verified_download_resumes_only_at_the_exact_offset() {
    use std::io::{BufRead, BufReader};
    let partial = |range, suffix| {
        format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {range}\r\nContent-Length: 6\r\nConnection: close\r\n\r\n{suffix}")
    };
    for (response, verified, success) in [
        (partial("5-10/11", " retry"), true, true),
        (partial("4-9/11", " retry"), true, false),
        (partial("5-10/11", " wrong"), true, false),
        (http_response("200 OK", "hello retry"), true, true),
        (http_response("200 OK", "hello retry"), false, true),
    ] {
        let root = tempfile::tempdir().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let item = DownloadItem {
            url: format!("http://{}/file", listener.local_addr().unwrap()),
            sha256: verified.then(|| format!("{:x}", Sha256::digest(b"hello retry"))),
            size: Some(11),
            ..fixture(&root.path().join("client.jar"))
        };
        let server = std::thread::spawn(move || {
            let first = "HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\nhello";
            for (index, body) in [first, response.as_str()].into_iter().enumerate() {
                let (mut socket, _) = listener.accept().unwrap();
                let headers = BufReader::new(&socket)
                    .lines()
                    .map(|line| line.unwrap())
                    .take_while(|line| !line.is_empty())
                    .collect::<Vec<_>>();
                socket.write_all(body.as_bytes()).unwrap();
                let range = headers
                    .iter()
                    .find(|line| line.to_ascii_lowercase().starts_with("range:"));
                if index == 1 && verified {
                    assert!(range.is_some_and(|line| line.eq_ignore_ascii_case("range: bytes=5-")));
                } else {
                    assert!(range.is_none());
                }
            }
        });
        let result = download_item(&item).await;
        assert_eq!(result.is_ok(), success, "{result:?}");
        server.join().unwrap();
        if success {
            assert_eq!(fs::read(&item.destination).unwrap(), b"hello retry");
        } else {
            assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
        }
    }
}

#[tokio::test]
async fn rejected_range_falls_back_to_a_clean_full_download() {
    for status in [
        "400 Bad Request",
        "416 Range Not Satisfiable",
        "501 Not Implemented",
    ] {
        let root = tempfile::tempdir().unwrap();
        let (url, requests) = serve_http_responses(vec![
            "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nst".into(),
            http_response(status, ""),
            http_response("200 OK", "valid"),
        ]);
        let item = DownloadItem {
            url,
            sha1: Some(sha1_hex(b"valid")),
            size: Some(5),
            ..fixture(&root.path().join("client.jar"))
        };
        download_item(&item).await.unwrap();
        assert_eq!(requests.load(Ordering::SeqCst), 3);
        assert_eq!(fs::read(&item.destination).unwrap(), b"valid");
    }
}

#[tokio::test]
async fn whole_file_ranges_require_exact_bounds_and_a_verified_digest() {
    for (range, verified, contents, accepted) in [
        ("0-4/5", true, "hello", true),
        ("0-4/5", false, "hello", false),
        ("0-4/5", true, "wrong", false),
        ("1-5/6", true, "hello", false),
        ("0-4/6", true, "hello", false),
    ] {
        let root = tempfile::tempdir().unwrap();
        let response = format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {range}\r\nContent-Length: 5\r\nConnection: close\r\n\r\n{contents}");
        let (url, _) = serve_http_responses(vec![response]);
        let item = DownloadItem {
            url,
            sha1: verified.then(|| sha1_hex(b"hello")),
            size: Some(5),
            ..fixture(&root.path().join("client.jar"))
        };
        assert_eq!(download_item(&item).await.is_ok(), accepted);
        assert_eq!(Path::new(&item.destination).exists(), accepted);
    }
}

#[tokio::test]
async fn metadata_retries_temporary_failures_and_logs_only_safe_fields() {
    let root = tempfile::tempdir().unwrap();
    let (url, calls) = serve_http_responses(vec![
        http_response("503 Service Unavailable", ""),
        http_response("200 OK", "42"),
    ]);
    let n: u32 = minecraft_json(
        &format!("{url}?private"),
        "Minecraft asset index",
        Some(root.path()),
    )
    .await
    .unwrap();
    assert_eq!(n, 42);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let (url, calls) = serve_http_responses(vec![http_response("404 Not Found", "")]);
    let e = minecraft_json::<u32>(
        &format!("{url}?private"),
        "Minecraft version details",
        Some(root.path()),
    )
    .await
    .unwrap_err();
    assert!(!e.to_string().contains("private"));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let log = fs::read_to_string(root.path().join("installation.log")).unwrap();
    assert!(log.contains("Minecraft asset index retry") && log.contains("issue=http-503"));
    assert!(log.contains("Minecraft version details failed") && log.contains("issue=http-404"));
    assert!(!log.contains("private") && !log.contains("127.0.0.1"));
}
