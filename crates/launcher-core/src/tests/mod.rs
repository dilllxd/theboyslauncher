mod archives;
mod catalog;
mod launch;
mod live;
mod loaders;
mod migration;
mod minecraft;
mod packwiz;
mod providers;
mod runtime;
mod versions;

use super::*;
use crate::{
    accounts::minecraft_session_path,
    java::JAVA_RUNTIME_DISCOVERY_OVERRIDE,
    processes::{classpath_entries, launch_plan_argument_value},
    profiles::{create_profile_at_path, profiles_path, save_profiles_to_path},
};
use shared::{
    CreateProfileRequest, DeleteProfileRequest, JavaRuntimeSource, JavaRuntimeSummary, PackStatus,
    ProfileResolution,
};
use std::{
    ffi::OsString,
    io::Write,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex as TestMutex, MutexGuard as TestMutexGuard,
    },
    thread,
    time::Duration,
};

static ENV_LOCK: TestMutex<()> = TestMutex::new(());
static JAVA_RUNTIME_OVERRIDE_LOCK: TestMutex<()> = TestMutex::new(());
const LAUNCHER_DIR_ENV_KEYS: [&str; 5] = [
    "THEBOYS_LAUNCHER_ROOT_DIR",
    "THEBOYS_LAUNCHER_DATA_DIR",
    "THEBOYS_LAUNCHER_CONFIG_DIR",
    "THEBOYS_LAUNCHER_CACHE_DIR",
    "THEBOYS_LAUNCHER_LOG_DIR",
];

pub(super) struct LauncherDirEnvGuard {
    _lock: TestMutexGuard<'static, ()>,
    previous: Vec<(&'static str, Option<OsString>)>,
}

impl LauncherDirEnvGuard {
    pub(super) fn isolated() -> Self {
        let lock = ENV_LOCK.lock().expect("env lock should be available");
        let previous = LAUNCHER_DIR_ENV_KEYS
            .iter()
            .map(|key| (*key, env::var_os(key)))
            .collect::<Vec<_>>();
        for key in LAUNCHER_DIR_ENV_KEYS {
            env::remove_var(key);
        }
        Self {
            _lock: lock,
            previous,
        }
    }
}

impl Drop for LauncherDirEnvGuard {
    fn drop(&mut self) {
        for key in LAUNCHER_DIR_ENV_KEYS {
            env::remove_var(key);
        }
        for (key, value) in &self.previous {
            if let Some(value) = value {
                env::set_var(key, value);
            }
        }
    }
}

pub(super) fn winterpack_profile_fixture() -> ProfileSummary {
    ProfileSummary {
        id: "winterpack".to_owned(),
        name: "WinterPack".to_owned(),
        loader: ModLoader::Forge,
        game_version: "1.20.1".to_owned(),
        installed_pack_version: Some("2.3.7".to_owned()),
        last_played: None,
        memory_mb: 6144,
        jvm_args: Vec::new(),
        resolution: None,
        default_server: None,
        java_runtime_override_path: None,
    }
}

pub(super) fn seed_profiles_for_current_env(profiles: &[ProfileSummary]) {
    let path = profiles_path().expect("profiles path should resolve");
    save_profiles_to_path(&path, profiles).expect("profiles should save");
}

struct LiveSmokeRoot {
    _env: LauncherDirEnvGuard,
    _temp: Option<tempfile::TempDir>,
}

impl LiveSmokeRoot {
    fn new() -> Self {
        let requested_root = env::var_os("THEBOYS_LAUNCHER_LIVE_TEST_ROOT").map(PathBuf::from);
        let requested_cache = env::var_os("THEBOYS_LAUNCHER_LIVE_TEST_CACHE").map(PathBuf::from);
        let env = LauncherDirEnvGuard::isolated();
        let (root, temp) = if let Some(root) = requested_root {
            fs::create_dir_all(&root).expect("live smoke root should create");
            (root, None)
        } else {
            let temp = tempfile::tempdir().expect("tempdir should be available");
            (temp.path().to_path_buf(), Some(temp))
        };
        env::set_var("THEBOYS_LAUNCHER_ROOT_DIR", &root);
        if let Some(cache) = requested_cache {
            fs::create_dir_all(&cache).expect("live smoke cache should create");
            env::set_var("THEBOYS_LAUNCHER_CACHE_DIR", cache);
        }
        Self {
            _env: env,
            _temp: temp,
        }
    }
}

struct JavaRuntimeDiscoveryGuard {
    _lock: TestMutexGuard<'static, ()>,
    previous: Option<Vec<JavaRuntimeSummary>>,
}

impl JavaRuntimeDiscoveryGuard {
    fn java_8() -> Self {
        Self::with_runtime(8, "1.8.0_402")
    }

    fn java_21() -> Self {
        Self::with_runtime(21, "21.0.4")
    }

    fn with_runtime(major_version: u32, version: &str) -> Self {
        let lock = JAVA_RUNTIME_OVERRIDE_LOCK
            .lock()
            .expect("Java runtime test override lock should be available");
        let mut override_slot = JAVA_RUNTIME_DISCOVERY_OVERRIDE
            .lock()
            .expect("Java runtime override lock should be available");
        let previous = override_slot.clone();
        *override_slot = Some(vec![JavaRuntimeSummary {
            id: format!("java-{major_version}-test"),
            path: format!("C:/TheBoysLauncher/runtimes/java-{major_version}/bin/java.exe"),
            version: version.to_owned(),
            major_version,
            source: JavaRuntimeSource::Bundled,
        }]);
        Self {
            _lock: lock,
            previous,
        }
    }
}

impl Drop for JavaRuntimeDiscoveryGuard {
    fn drop(&mut self) {
        let mut override_slot = JAVA_RUNTIME_DISCOVERY_OVERRIDE
            .lock()
            .expect("Java runtime override lock should be available");
        *override_slot = self.previous.clone();
    }
}

pub(super) fn write_zip_archive(path: &Path, entries: &[(&str, &[u8])]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("zip parent should create");
    }
    let file = fs::File::create(path).expect("zip fixture should create");
    let mut zip = zip::ZipWriter::new(file);
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, contents) in entries {
        zip.start_file(*name, options)
            .expect("zip entry should start");
        zip.write_all(contents).expect("zip entry should write");
    }
    zip.finish().expect("zip fixture should finish");
}

fn write_jar_with_main_class(path: &Path, main_class: &str) {
    let manifest = format!("Manifest-Version: 1.0\r\nMain-Class: {main_class}\r\n\r\n");
    write_zip_archive(path, &[("META-INF/MANIFEST.MF", manifest.as_bytes())]);
}

fn write_tar_gz_archive(path: &Path, entries: &[(&str, &[u8])]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("tar.gz parent should create");
    }
    let file = fs::File::create(path).expect("tar.gz fixture should create");
    let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
    let mut archive = tar::Builder::new(encoder);
    for (name, contents) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(contents.len() as u64);
        header.set_mode(if *name == "bin/java" { 0o755 } else { 0o644 });
        header.set_cksum();
        archive
            .append_data(&mut header, *name, *contents)
            .expect("tar.gz entry should append");
    }
    archive.finish().expect("tar.gz fixture should finish");
}

fn write_raw_tar_gz_archive(path: &Path, entries: &[(&str, &[u8])]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("raw tar.gz parent should create");
    }
    let file = fs::File::create(path).expect("raw tar.gz fixture should create");
    let mut encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
    for (name, contents) in entries {
        let mut header = [0u8; 512];
        let name_bytes = name.as_bytes();
        header[..name_bytes.len().min(100)]
            .copy_from_slice(&name_bytes[..name_bytes.len().min(100)]);
        write_tar_octal(&mut header[100..108], 0o644);
        write_tar_octal(&mut header[108..116], 0);
        write_tar_octal(&mut header[116..124], 0);
        write_tar_octal(&mut header[124..136], contents.len() as u64);
        write_tar_octal(&mut header[136..148], 0);
        header[148..156].fill(b' ');
        header[156] = b'0';
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        let checksum = header.iter().map(|byte| *byte as u32).sum::<u32>();
        write_tar_checksum(&mut header[148..156], checksum);
        encoder
            .write_all(&header)
            .expect("raw tar header should write");
        encoder
            .write_all(contents)
            .expect("raw tar contents should write");
        let padding = (512 - (contents.len() % 512)) % 512;
        if padding > 0 {
            encoder
                .write_all(&vec![0u8; padding])
                .expect("raw tar padding should write");
        }
    }
    encoder
        .write_all(&[0u8; 1024])
        .expect("raw tar terminator should write");
    encoder.finish().expect("raw tar.gz should finish");
}

fn write_tar_octal(field: &mut [u8], value: u64) {
    field.fill(0);
    let value = format!("{value:0width$o}", width = field.len() - 1);
    field[..value.len()].copy_from_slice(value.as_bytes());
}

fn write_tar_checksum(field: &mut [u8], value: u32) {
    field.fill(b' ');
    let value = format!("{value:06o}\0 ");
    field[..value.len()].copy_from_slice(value.as_bytes());
}

pub(super) fn serve_http_responses(responses: Vec<String>) -> (String, Arc<AtomicU64>) {
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").expect("test server should bind");
    let address = listener
        .local_addr()
        .expect("test server should expose local address");
    let request_count = Arc::new(AtomicU64::new(0));
    let server_request_count = Arc::clone(&request_count);

    thread::spawn(move || {
        for response in responses {
            let (mut stream, _) = listener.accept().expect("test server should accept");
            server_request_count.fetch_add(1, Ordering::SeqCst);
            let mut buffer = [0_u8; 1024];
            let _ = stream.read(&mut buffer);
            stream
                .write_all(response.as_bytes())
                .expect("test response should write");
        }
    });

    (format!("http://{address}/artifact"), request_count)
}

pub(super) fn http_response(status: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn minecraft_manifest_fixture() -> MinecraftVersionManifest {
    serde_json::from_str(
        r#"{
              "latest": {
                "release": "1.21.8",
                "snapshot": "25w31a"
              },
              "versions": [
                {
                  "id": "1.21.8",
                  "type": "release",
                  "url": "https://example.invalid/1.21.8.json",
                  "sha1": "version-sha",
                  "time": "2025-07-17T12:00:00+00:00",
                  "releaseTime": "2025-07-17T12:00:00+00:00"
                },
                {
                  "id": "25w31a",
                  "type": "snapshot",
                  "url": "https://example.invalid/25w31a.json",
                  "time": "2025-07-30T12:00:00+00:00",
                  "releaseTime": "2025-07-30T12:00:00+00:00"
                }
              ]
            }"#,
    )
    .expect("fixture should deserialize")
}

fn minecraft_details_fixture() -> MinecraftVersionDetails {
    serde_json::from_str(
        r#"{
              "id": "1.21.8",
              "arguments": {
                "game": [
                  "--username",
                  "${auth_player_name}",
                  "--version",
                  "${version_name}",
                  "--gameDir",
                  "${game_directory}",
                  "--assetsDir",
                  "${assets_root}",
                  "--assetIndex",
                  "${assets_index_name}",
                  "--uuid",
                  "${auth_uuid}",
                  "--accessToken",
                  "${auth_access_token}",
                  {
                    "rules": [
                      {
                        "action": "allow",
                        "features": {
                          "has_custom_resolution": true
                        }
                      }
                    ],
                    "value": [
                      "--width",
                      "${resolution_width}",
                      "--height",
                      "${resolution_height}"
                    ]
                  }
                ],
                "jvm": [
                  {
                    "rules": [
                      {
                        "action": "allow",
                        "os": { "name": "windows" }
                      }
                    ],
                    "value": "-Djava.library.path=${natives_directory}"
                  },
                  "-cp",
                  "${classpath}"
                ]
              },
              "assetIndex": {
                "id": "17",
                "sha1": "asset-sha",
                "size": 123,
                "url": "https://example.invalid/assets.json"
              },
              "downloads": {
                "client": {
                  "sha1": "client-sha",
                  "size": 456,
                  "url": "https://example.invalid/client.jar"
                }
              },
              "libraries": [
                {
                  "name": "com.example:core:1.0.0",
                  "downloads": {
                    "artifact": {
                      "path": "com/example/core/1.0.0/core-1.0.0.jar",
                      "sha1": "core-sha",
                      "size": 789,
                      "url": "https://example.invalid/core.jar"
                    }
                  }
                },
                {
                  "name": "com.example:windows-only:1.0.0",
                  "rules": [
                    {
                      "action": "allow",
                      "os": { "name": "windows" }
                    }
                  ],
                  "downloads": {
                    "artifact": {
                      "path": "com/example/windows-only/1.0.0/windows-only-1.0.0.jar",
                      "sha1": "windows-sha",
                      "size": 111,
                      "url": "https://example.invalid/windows.jar"
                    }
                  }
                },
                {
                  "name": "com.example:native:1.0.0",
                  "natives": {
                    "windows": "natives-windows"
                  },
                  "downloads": {
                    "classifiers": {
                      "natives-windows": {
                        "path": "com/example/native/1.0.0/native-1.0.0-natives-windows.jar",
                        "sha1": "native-sha",
                        "size": 222,
                        "url": "https://example.invalid/native-windows.jar"
                      }
                    }
                  }
                },
                {
                  "name": "org.lwjgl:lwjgl-glfw:3.3.1:natives-windows",
                  "rules": [
                    {
                      "action": "allow",
                      "os": { "name": "windows" }
                    }
                  ],
                  "downloads": {
                    "artifact": {
                      "path": "org/lwjgl/lwjgl-glfw/3.3.1/lwjgl-glfw-3.3.1-natives-windows.jar",
                      "sha1": "lwjgl-native-sha",
                      "size": 333,
                      "url": "https://example.invalid/lwjgl-glfw-natives-windows.jar"
                    }
                  }
                }
              ],
              "mainClass": "com.example.minecraft.Main"
            }"#,
    )
    .expect("fixture should deserialize")
}

fn minecraft_asset_index_fixture() -> MinecraftAssetIndexObjects {
    serde_json::from_str(
        r#"{
              "objects": {
                "minecraft/sounds/random/pop.ogg": {
                  "hash": "abcdef1234567890",
                  "size": 20
                },
                "minecraft/lang/en_us.json": {
                  "hash": "1234567890abcdef",
                  "size": 10
                }
              }
            }"#,
    )
    .expect("fixture should deserialize")
}

fn fabric_loader_metadata_fixture() -> &'static str {
    r#"[
          {
            "loader": {
              "maven": "net.fabricmc:fabric-loader:0.19.3",
              "version": "0.19.3"
            },
            "intermediary": {
              "maven": "net.fabricmc:intermediary:1.21.8",
              "version": "1.21.8"
            },
            "launcherMeta": {
              "libraries": {
                "client": [],
                "common": [
                  {
                    "name": "org.ow2.asm:asm:9.10.1",
                    "url": "https://maven.fabricmc.net/",
                    "sha1": "ada2141c0cc52ee8f5c48cd5fa4ce0e794f22236",
                    "sha256": "ed825d10ab1399c8c0cb669e688cf0c8c82629b4c8399b58352b68e92ca10fcb",
                    "size": 126151
                  }
                ]
              },
              "mainClass": {
                "client": "net.fabricmc.loader.impl.launch.knot.KnotClient",
                "server": "net.fabricmc.loader.impl.launch.knot.KnotServer"
              }
            }
          }
        ]"#
}

pub(super) fn generated_forge_version_json_fixture() -> &'static str {
    r#"{
          "id": "1.21.8-forge-52.0.1",
          "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
            "arguments": {
              "jvm": [
              "-Dforge.logging.console.level=info",
              "-DlibraryDirectory=${library_directory}",
              "-DlegacyClassPath=${library_directory}/example/example.jar${classpath_separator}${library_directory}/other/other.jar"
            ],
            "game": [
              "--launchTarget",
              "forgeclient",
              "--fml.mcVersion",
              "${version_name}"
            ]
          },
          "libraries": [
            {
              "name": "net.minecraftforge:forge:1.21.8-52.0.1",
              "downloads": {
                "artifact": {
                  "path": "net/minecraftforge/forge/1.21.8-52.0.1/forge-1.21.8-52.0.1.jar",
                  "sha1": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                  "size": 1234,
                  "url": "https://maven.minecraftforge.net/net/minecraftforge/forge/1.21.8-52.0.1/forge-1.21.8-52.0.1.jar"
                }
              }
            },
            {
              "name": "cpw.mods:bootstraplauncher:2.0.0",
              "downloads": {
                "artifact": {
                  "path": "cpw/mods/bootstraplauncher/2.0.0/bootstraplauncher-2.0.0.jar",
                  "sha1": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                  "size": 2345,
                  "url": "https://maven.minecraftforge.net/cpw/mods/bootstraplauncher/2.0.0/bootstraplauncher-2.0.0.jar"
                }
              }
            }
          ]
        }"#
}

fn generated_forge_install_profile_json_fixture() -> &'static str {
    r#"{
          "versionInfo": {
            "id": "1.21.8-forge-52.0.1",
            "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
            "arguments": {
              "jvm": [
                "-Dforge.logging.console.level=info"
              ],
              "game": [
                "--launchTarget",
                "forgeclient",
                "--fml.mcVersion",
                "${version_name}"
              ]
            },
            "libraries": [
              {
                "name": "net.minecraftforge:forge:1.21.8-52.0.1",
                "downloads": {
                  "artifact": {
                    "path": "net/minecraftforge/forge/1.21.8-52.0.1/forge-1.21.8-52.0.1.jar",
                    "sha1": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "size": 1234,
                    "url": "https://maven.minecraftforge.net/net/minecraftforge/forge/1.21.8-52.0.1/forge-1.21.8-52.0.1.jar"
                  }
                }
              },
              {
                "name": "cpw.mods:bootstraplauncher:2.0.0",
                "downloads": {
                  "artifact": {
                    "path": "cpw/mods/bootstraplauncher/2.0.0/bootstraplauncher-2.0.0.jar",
                    "sha1": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                    "size": 2345,
                    "url": "https://maven.minecraftforge.net/cpw/mods/bootstraplauncher/2.0.0/bootstraplauncher-2.0.0.jar"
                  }
                }
              }
            ]
          },
          "processors": [
            {
              "jar": "net.minecraftforge:installertools:1.4.0",
              "classpath": ["net.minecraftforge:installertools:1.4.0"],
              "args": ["--task", "extract", "--input", "{MINECRAFT_JAR}"]
            },
            {
              "sides": ["client"],
              "jar": "net.minecraftforge:binarypatcher:1.1.1",
              "classpath": ["net.minecraftforge:binarypatcher:1.1.1"],
              "args": ["--clean", "{MINECRAFT_JAR}", "--output", "{BINPATCHED}"],
              "outputs": {
                "{BINPATCHED}": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
              }
            },
            {
              "sides": ["server"],
              "jar": "net.minecraftforge:server-only:1.0.0",
              "args": ["--server-only"]
            }
          ]
        }"#
}

fn generated_neoforge_version_json_fixture() -> &'static str {
    r#"{
          "id": "neoforge-21.1.1",
          "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
          "arguments": {
            "jvm": [
              "-DlibraryDirectory=${library_directory}"
            ],
            "game": [
              "--fml.neoForgeVersion",
              "21.1.1",
              "--launchTarget",
              "forgeclient"
            ]
          },
          "libraries": [
            {
              "name": "cpw.mods:bootstraplauncher:2.0.2",
              "downloads": {
                "artifact": {
                  "path": "cpw/mods/bootstraplauncher/2.0.2/bootstraplauncher-2.0.2.jar",
                  "sha1": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                  "size": 2345,
                  "url": "https://maven.neoforged.net/releases/cpw/mods/bootstraplauncher/2.0.2/bootstraplauncher-2.0.2.jar"
                }
              }
            }
          ]
        }"#
}

fn generated_neoforge_install_profile_with_top_level_libraries_fixture() -> &'static str {
    r#"{
          "data": {},
          "processors": [],
          "libraries": [
            {
              "name": "net.neoforged:neoforge:21.1.1:universal",
              "downloads": {
                "artifact": {
                  "path": "net/neoforged/neoforge/21.1.1/neoforge-21.1.1-universal.jar",
                  "sha1": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                  "size": 2873474,
                  "url": "https://maven.neoforged.net/releases/net/neoforged/neoforge/21.1.1/neoforge-21.1.1-universal.jar"
                }
              }
            }
          ]
        }"#
}
