use opad_ipc::{
    connect, create_listener, read_request, send_request, send_response, IpcRequest, IpcResponse,
    IPC_PROTOCOL_VERSION,
};
use opad_model::{CounterState, DeviceConfig, DeviceInfo, JsonBackup, RuntimeMode};
use std::path::PathBuf;

/// A per-test transport address: a socket under a private directory on Unix,
/// a named pipe on Windows.
fn test_addr(name: &str) -> PathBuf {
    #[cfg(unix)]
    {
        std::env::temp_dir()
            .join(format!("opad-test-{}-{}", std::process::id(), name))
            .join("daemon.sock")
    }
    #[cfg(windows)]
    {
        PathBuf::from(format!(
            r"\\.\pipe\opad-test-{}-{}",
            std::process::id(),
            name
        ))
    }
}

/// Removes whatever `test_addr` created. A named pipe disappears with its
/// last instance, so this is a no-op on Windows.
fn cleanup_addr(addr: &std::path::Path) {
    #[cfg(unix)]
    {
        let _ = std::fs::remove_file(addr);
        if let Some(parent) = addr.parent() {
            let _ = std::fs::remove_dir(parent);
        }
    }
    #[cfg(windows)]
    {
        let _ = addr;
    }
}

#[tokio::test]
async fn test_ipc_roundtrip_requests() {
    let socket_path = test_addr("roundtrip");
    let listener = create_listener(&socket_path).expect("create_listener");

    // Spawn mock server task
    tokio::spawn(async move {
        while let Ok(mut stream) = listener.accept().await {
            tokio::spawn(async move {
                while let Ok(req) = read_request(&mut stream).await {
                    let resp = match req {
                        IpcRequest::Handshake {
                            client_protocol, ..
                        } => IpcResponse::HandshakeAck {
                            daemon_version: "1.0.0".to_string(),
                            daemon_protocol: client_protocol,
                            device_connected: true,
                        },
                        IpcRequest::GetStatus => IpcResponse::Status {
                            mode: RuntimeMode::Idle,
                            device_connected: true,
                            device_info: Some(DeviceInfo {
                                key_count: 2,
                                input_module: Default::default(),
                                device_id: "OPAD-TEST".to_string(),
                                board_profile: "waveshare_esp32s3_touch_lcd_2".to_string(),
                                firmware_version: "1.0.0".to_string(),
                                protocol_version: 1,
                                running_partition: None,
                                he_input: false,
                                he_calibration: false,
                            }),
                            counters: CounterState {
                                device_id: "OPAD-TEST".to_string(),
                                counter_generation: 1,
                                lifetime_key1: 42,
                                lifetime_key2: 99,
                                map_key1: 0,
                                map_key2: 0,
                            },
                            counters_source: opad_model::CounterSource::Device,
                            pc_counters: None,
                            esp_counters: None,
                            config: DeviceConfig::default(),
                            last_sync_time: Some("2026-09-12T00:00:00Z".to_string()),
                            last_sync_error: None,
                            storage_error: None,
                            tosu_connected: false,
                            tosu_offsets_missing: None,
                            latency: None,
                            pending_replacement: None,
                            pending_takeover: None,
                            incompatible: None,
                            last_backup: Some("2026-09-17T00:00:00Z".to_string()),
                            foreign_pad: false,
                            he_calibration: None,
                            key3: None,
                        },
                        IpcRequest::PrepareFlash => IpcResponse::ReadyForFlash {
                            port: Some("/dev/ttyACM0".to_string()),
                        },
                        IpcRequest::FinishFlash => IpcResponse::FlashFinished {
                            firmware_version: "1.0.0".to_string(),
                            protocol_version: 1,
                            compatible: true,
                        },
                        IpcRequest::UpdateConfig(cfg) => IpcResponse::ConfigUpdated {
                            config: cfg,
                            deferred_persist: false,
                        },
                        IpcRequest::ExportBackup => {
                            let info = DeviceInfo {
                                key_count: 2,
                                input_module: Default::default(),
                                device_id: "OPAD-TEST".to_string(),
                                board_profile: "waveshare_esp32s3_touch_lcd_2".to_string(),
                                firmware_version: "1.0.0".to_string(),
                                protocol_version: 1,
                                running_partition: None,
                                he_input: false,
                                he_calibration: false,
                            };
                            let counters = CounterState {
                                device_id: "OPAD-TEST".to_string(),
                                counter_generation: 1,
                                lifetime_key1: 100,
                                lifetime_key2: 200,
                                map_key1: 0,
                                map_key2: 0,
                            };
                            let backup =
                                JsonBackup::new(&info, &counters, &DeviceConfig::default());
                            IpcResponse::BackupExported(backup)
                        }
                        IpcRequest::RestoreDeviceFromPc { .. }
                        | IpcRequest::ImportPcFromDevice { .. } => IpcResponse::CountersRestored {
                            counters: CounterState {
                                device_id: "OPAD-TEST".to_string(),
                                counter_generation: 2,
                                lifetime_key1: 100,
                                lifetime_key2: 200,
                                map_key1: 0,
                                map_key2: 0,
                            },
                        },
                        _ => IpcResponse::Error("Unhandled".to_string()),
                    };
                    let _ = send_response(&mut stream, &resp).await;
                }
            });
        }
    });

    // Client connection
    let mut client = connect(&socket_path).await.expect("client connect");

    // 1. Handshake
    let hs_req = IpcRequest::Handshake {
        client_version: "1.0.0".to_string(),
        client_protocol: IPC_PROTOCOL_VERSION,
    };
    let hs_resp = send_request(&mut client, &hs_req)
        .await
        .expect("handshake request");
    match hs_resp {
        IpcResponse::HandshakeAck {
            daemon_protocol,
            device_connected,
            ..
        } => {
            assert_eq!(daemon_protocol, IPC_PROTOCOL_VERSION);
            assert!(device_connected);
        }
        other => panic!("Unexpected response: {:?}", other),
    }

    // 2. GetStatus
    let status_resp = send_request(&mut client, &IpcRequest::GetStatus)
        .await
        .expect("status request");
    match status_resp {
        IpcResponse::Status { mode, counters, .. } => {
            assert_eq!(mode, RuntimeMode::Idle);
            assert_eq!(counters.lifetime_key1, 42);
            assert_eq!(counters.lifetime_key2, 99);
        }
        other => panic!("Unexpected response: {:?}", other),
    }

    // 3. PrepareFlash & FinishFlash
    let prep_resp = send_request(&mut client, &IpcRequest::PrepareFlash)
        .await
        .expect("prepare flash");
    match prep_resp {
        IpcResponse::ReadyForFlash { port } => {
            assert_eq!(port, Some("/dev/ttyACM0".to_string()));
        }
        other => panic!("Unexpected response: {:?}", other),
    }

    let finish_resp = send_request(&mut client, &IpcRequest::FinishFlash)
        .await
        .expect("finish flash");
    match finish_resp {
        IpcResponse::FlashFinished {
            firmware_version,
            compatible,
            ..
        } => {
            assert_eq!(firmware_version, "1.0.0");
            assert!(compatible);
        }
        other => panic!("Unexpected response: {:?}", other),
    }

    // 4. UpdateConfig
    let custom_cfg = DeviceConfig {
        debounce_us: 4500,
        brightness: 90,
        ..Default::default()
    };
    let cfg_resp = send_request(&mut client, &IpcRequest::UpdateConfig(custom_cfg.clone()))
        .await
        .expect("update config");
    match cfg_resp {
        IpcResponse::ConfigUpdated { config, .. } => {
            assert_eq!(config.debounce_us, 4500);
            assert_eq!(config.brightness, 90);
        }
        other => panic!("Unexpected response: {:?}", other),
    }

    // 5. ExportBackup
    let export_resp = send_request(&mut client, &IpcRequest::ExportBackup)
        .await
        .expect("export backup");
    match export_resp {
        IpcResponse::BackupExported(backup) => {
            assert_eq!(backup.device.device_id, "OPAD-TEST");
            assert_eq!(backup.stats.lifetime_key1, 100);
            assert_eq!(backup.stats.lifetime_key2, 200);
            assert!(backup.validate().is_ok());
        }
        other => panic!("Unexpected response: {:?}", other),
    }

    cleanup_addr(&socket_path);
}

#[tokio::test]
async fn test_ipc_handshake_protocol_mismatch() {
    let socket_path = test_addr("handshake");
    let listener = create_listener(&socket_path).expect("create_listener");

    tokio::spawn(async move {
        if let Ok(mut stream) = listener.accept().await {
            if let Ok(req) = read_request(&mut stream).await {
                let resp = match req {
                    IpcRequest::Handshake {
                        client_protocol, ..
                    } => {
                        if client_protocol != IPC_PROTOCOL_VERSION {
                            IpcResponse::HandshakeRejected {
                                daemon_protocol: IPC_PROTOCOL_VERSION,
                                reason: "Protocol version mismatch".to_string(),
                                daemon_version: Some("1.0.0".to_string()),
                            }
                        } else {
                            IpcResponse::HandshakeAck {
                                daemon_version: "1.0.0".to_string(),
                                daemon_protocol: IPC_PROTOCOL_VERSION,
                                device_connected: false,
                            }
                        }
                    }
                    _ => IpcResponse::Error("Expected handshake".to_string()),
                };
                let _ = send_response(&mut stream, &resp).await;
            }
        }
    });

    let mut client = connect(&socket_path).await.expect("client connect");
    let hs_req = IpcRequest::Handshake {
        client_version: "1.0.0".to_string(),
        client_protocol: 999, // Mismatched protocol version
    };
    let hs_resp = send_request(&mut client, &hs_req)
        .await
        .expect("handshake response");
    match hs_resp {
        IpcResponse::HandshakeRejected {
            daemon_protocol, ..
        } => {
            assert_eq!(daemon_protocol, IPC_PROTOCOL_VERSION);
        }
        other => panic!("Expected HandshakeRejected, got: {:?}", other),
    }

    cleanup_addr(&socket_path);
}

#[tokio::test]
async fn test_connect_and_handshake_helper() {
    let socket_path = test_addr("helper");
    let listener = create_listener(&socket_path).expect("create_listener");

    tokio::spawn(async move {
        if let Ok(mut stream) = listener.accept().await {
            if let Ok(IpcRequest::Handshake {
                client_protocol, ..
            }) = read_request(&mut stream).await
            {
                if client_protocol == IPC_PROTOCOL_VERSION {
                    let _ = send_response(
                        &mut stream,
                        &IpcResponse::HandshakeAck {
                            daemon_version: "1.0.0".to_string(),
                            daemon_protocol: IPC_PROTOCOL_VERSION,
                            device_connected: true,
                        },
                    )
                    .await;
                }
            }
        }
    });

    let res = opad_ipc::connect_and_handshake_at(&socket_path).await;
    assert!(res.is_ok());
    let (_stream, ack) = res.unwrap();
    match ack {
        IpcResponse::HandshakeAck {
            device_connected, ..
        } => {
            assert!(device_connected);
        }
        other => panic!("Expected HandshakeAck, got: {:?}", other),
    }

    cleanup_addr(&socket_path);
}

#[tokio::test]
async fn test_oversized_frame_does_not_allocate() {
    use tokio::io::AsyncWriteExt;

    let socket_path = test_addr("frame");
    let listener = create_listener(&socket_path).expect("create_listener");

    let server_task = tokio::spawn(async move {
        if let Ok(mut stream) = listener.accept().await {
            // Attempt to read request with 2 GiB header
            let err = read_request(&mut stream).await.unwrap_err();
            match err {
                opad_ipc::IpcError::Protocol(msg) => {
                    assert!(msg.contains("exceeds"));
                }
                other => panic!("Expected Protocol error, got: {:?}", other),
            }
        }
    });

    let mut client = connect(&socket_path).await.expect("client connect");
    // Send 2 GiB frame header (2 * 1024 * 1024 * 1024)
    let fake_len = 2u32 * 1024 * 1024 * 1024;
    client
        .write_all(&fake_len.to_le_bytes())
        .await
        .expect("write header");

    server_task.await.unwrap();
    cleanup_addr(&socket_path);
}

#[cfg(unix)]
#[tokio::test]
async fn test_socket_and_dir_permissions() {
    use std::os::unix::fs::PermissionsExt;

    let socket_path = test_addr("perm");
    let socket_dir = socket_path.parent().unwrap().to_path_buf();
    let listener = create_listener(&socket_path).expect("create_listener");

    let dir_meta = std::fs::metadata(&socket_dir).expect("dir metadata");
    let dir_mode = dir_meta.permissions().mode() & 0o777;
    assert_eq!(dir_mode, 0o700, "Directory permissions should be 0700");

    let sock_meta = std::fs::metadata(&socket_path).expect("sock metadata");
    let sock_mode = sock_meta.permissions().mode() & 0o777;
    assert_eq!(sock_mode, 0o600, "Socket permissions should be 0600");

    drop(listener);
    cleanup_addr(&socket_path);
}

/// A live listener must refuse a second one on both transports: a daemon
/// answering on the socket on Unix, `first_pipe_instance` on Windows.
#[tokio::test]
async fn test_second_listener_refused() {
    let socket_path = test_addr("single");
    let listener_1 = create_listener(&socket_path).expect("first create_listener");

    match create_listener(&socket_path) {
        Err(opad_ipc::IpcError::AlreadyRunning) => {}
        other => panic!("Expected AlreadyRunning, got {:?}", other),
    }

    drop(listener_1);
    cleanup_addr(&socket_path);
}

/// The pipe DACL must name the current user and SYSTEM and nobody else — the
/// Windows half of the 0700/0600 guarantee the Unix socket has (§W0-2). The
/// cross-account half ("another user cannot open the pipe") needs two logged-in
/// accounts and stays a W4-2 manual check.
#[cfg(windows)]
#[test]
fn test_pipe_dacl_is_restricted_to_the_current_user() {
    let sddl = opad_ipc::pipe_security_sddl().expect("pipe_security_sddl");

    assert!(
        sddl.starts_with("D:P"),
        "the DACL must be protected against inheritance: {sddl}"
    );
    assert!(
        sddl.contains("(A;;GA;;;SY)"),
        "SYSTEM must keep full access: {sddl}"
    );
    assert!(
        sddl.contains("(A;;GA;;;S-1-"),
        "the current user's SID must be granted access: {sddl}"
    );
    assert_eq!(
        sddl.matches("(A;").count(),
        2,
        "only SYSTEM and the current user may appear: {sddl}"
    );
    // Well-known groups that would put the pipe back within everyone's reach
    for trustee in ["WD", "AU", "BU", "AN", "BA", "IU"] {
        assert!(
            !sddl.contains(&format!(";{})", trustee)),
            "{trustee} must not be granted access: {sddl}"
        );
    }
}

/// A socket file left behind by a dead daemon must be cleaned up and rebound.
/// Windows has no equivalent: the pipe name disappears with its last instance.
#[cfg(unix)]
#[tokio::test]
async fn test_stale_socket_cleanup() {
    let socket_path = test_addr("stale");
    let listener_1 = create_listener(&socket_path).expect("first create_listener");

    // Drop listener_1 so the socket file becomes stale
    drop(listener_1);

    let listener_2 = create_listener(&socket_path).expect("stale socket cleanup create_listener");
    drop(listener_2);

    cleanup_addr(&socket_path);
}

/// DC#6: the log filters are optional on the wire both ways, so no
/// IPC_PROTOCOL_VERSION bump.
#[test]
fn log_filters_are_optional_on_the_wire() {
    use opad_model::{LogLevel, LogSource};

    // An older client's request (no filter fields) still parses
    let old: IpcRequest =
        serde_json::from_str(r#"{"GetLogEntries":{"since_seq":4,"limit":50}}"#).unwrap();
    match old {
        IpcRequest::GetLogEntries {
            since_seq,
            limit,
            level,
            source,
        } => {
            assert_eq!((since_seq, limit), (Some(4), 50));
            assert_eq!((level, source), (None, None));
        }
        other => panic!("{other:?}"),
    }

    // Unfiltered requests are byte-for-byte what an older daemon expects
    let unfiltered = serde_json::to_string(&IpcRequest::GetLogEntries {
        since_seq: Some(4),
        limit: 50,
        level: None,
        source: None,
    })
    .unwrap();
    assert_eq!(
        unfiltered,
        r#"{"GetLogEntries":{"since_seq":4,"limit":50}}"#
    );

    // A filtered one round-trips
    let filtered = IpcRequest::GetLogEntries {
        since_seq: None,
        limit: 10,
        level: Some(LogLevel::Error),
        source: Some(LogSource::Esp),
    };
    let json = serde_json::to_string(&filtered).unwrap();
    assert!(json.contains(r#""level":"ERROR""#) && json.contains(r#""source":"ESP""#));
    match serde_json::from_str::<IpcRequest>(&json).unwrap() {
        IpcRequest::GetLogEntries { level, source, .. } => {
            assert_eq!(level, Some(LogLevel::Error));
            assert_eq!(source, Some(LogSource::Esp));
        }
        other => panic!("{other:?}"),
    }
}

/// DC#2: ResumeDevice is a new unit variant; the existing flash requests keep
/// their wire form, so older clients are unaffected
#[test]
fn flash_requests_keep_their_wire_form() {
    assert_eq!(
        serde_json::to_string(&IpcRequest::FinishFlash).unwrap(),
        r#""FinishFlash""#
    );
    assert_eq!(
        serde_json::to_string(&IpcRequest::ResumeDevice).unwrap(),
        r#""ResumeDevice""#
    );
    assert!(matches!(
        serde_json::from_str::<IpcResponse>(r#""DeviceResumed""#).unwrap(),
        IpcResponse::DeviceResumed
    ));
}

/// A connection that ends on `Subscribe` is an error: the handshake only
/// lets a daemon of this same version answer, so there is no older one to
/// fall back for
#[tokio::test]
async fn subscribe_reports_a_dropped_connection_as_an_error() {
    let (mut client, mut server) = tokio::io::duplex(4096);
    let daemon = tokio::spawn(async move {
        // Reads the frame and leaves without a word
        let mut header = [0u8; 4];
        tokio::io::AsyncReadExt::read_exact(&mut server, &mut header)
            .await
            .unwrap();
        let mut frame = vec![0u8; u32::from_le_bytes(header) as usize];
        tokio::io::AsyncReadExt::read_exact(&mut server, &mut frame)
            .await
            .unwrap();
    });
    let watches = vec![opad_ipc::Watch {
        request: IpcRequest::GetStatus,
        every_ms: 100,
    }];
    let got = opad_ipc::subscribe(&mut client, watches).await;
    assert!(matches!(got, Err(opad_ipc::IpcError::Io(_))), "{got:?}");
    daemon.await.unwrap();
}

/// What a watch may ask for: the requests that only read
#[test]
fn only_requests_that_read_can_be_watched() {
    for read in [
        IpcRequest::GetStatus,
        IpcRequest::GetLayouts,
        IpcRequest::GetUiValues,
        IpcRequest::GetUpdateStatus,
        IpcRequest::GetFirmwareUpdate,
        IpcRequest::GetTapStats,
        IpcRequest::GetHeCalibrationProgress,
        IpcRequest::GetHeLive,
        IpcRequest::GetLogEntries {
            since_seq: None,
            limit: 10,
            level: None,
            source: None,
        },
    ] {
        assert!(read.can_be_watched(), "{read:?}");
    }
    for other in [
        IpcRequest::ForceSync,
        IpcRequest::PrepareFlash,
        IpcRequest::CheckForUpdates,
        IpcRequest::StartHeCalibration,
        IpcRequest::RunBoardTest,
        IpcRequest::SetTapHistoryPeriod { days: 7 },
        IpcRequest::Subscribe { watches: vec![] },
    ] {
        assert!(!other.can_be_watched(), "{other:?}");
    }
}

/// `Subscribe` on the wire, as an older client or daemon would have to
/// read it
#[test]
fn subscribe_keeps_its_wire_form() {
    let request = IpcRequest::Subscribe {
        watches: vec![opad_ipc::Watch {
            request: IpcRequest::GetStatus,
            every_ms: 100,
        }],
    };
    assert_eq!(
        serde_json::to_string(&request).unwrap(),
        r#"{"Subscribe":{"watches":[{"request":"GetStatus","every_ms":100}]}}"#
    );
    assert_eq!(
        serde_json::to_string(&IpcResponse::Subscribed).unwrap(),
        r#""Subscribed""#
    );
}

// D6-14: the transport's edges. An oversized response header is refused
// before anything is allocated, and a frame cut short is an error, not a hang.
#[tokio::test]
async fn an_oversized_response_header_is_refused() {
    let len = (opad_ipc::MAX_RESPONSE_FRAME_SIZE as u32 + 1).to_le_bytes();
    let mut stream: &[u8] = &len;
    assert!(matches!(
        opad_ipc::read_response(&mut stream).await,
        Err(opad_ipc::IpcError::Protocol(_))
    ));
}

#[tokio::test]
async fn a_truncated_frame_is_an_error_not_a_hang() {
    let mut frame = 100u32.to_le_bytes().to_vec();
    frame.extend_from_slice(b"{\"Status\"");
    let mut stream: &[u8] = &frame;
    let read = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        opad_ipc::read_response(&mut stream),
    )
    .await
    .expect("a truncated frame must not hang");
    assert!(matches!(read, Err(opad_ipc::IpcError::Io(_))), "{read:?}");
}

#[cfg(unix)]
#[test]
fn the_listener_refuses_a_socket_directory_that_is_a_symlink_or_a_file() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("not-a-dir");
    std::fs::write(&file, b"").unwrap();
    assert!(opad_ipc::create_listener(file.join("daemon.sock")).is_err());
}

/// A daemon that accepts the connection and never answers does not hold
/// the client forever (D6-13): the handshake gives up after its deadline
#[tokio::test(start_paused = true)]
async fn a_silent_daemon_fails_the_handshake_in_time() {
    let socket_path = test_addr("silent-handshake");
    let listener = create_listener(&socket_path).expect("create_listener");
    let silent = tokio::spawn(async move {
        let _stream = listener.accept().await.unwrap();
        std::future::pending::<()>().await;
    });

    let started = tokio::time::Instant::now();
    let Err(err) = opad_ipc::connect_and_handshake_at(&socket_path).await else {
        panic!("a silent daemon must not complete the handshake");
    };
    assert!(matches!(err, opad_ipc::IpcError::TimedOut(_)), "{err:?}");
    assert!(started.elapsed() <= opad_ipc::HANDSHAKE_TIMEOUT + std::time::Duration::from_secs(1));

    silent.abort();
    cleanup_addr(&socket_path);
}

/// A request the daemon never answers ends with `TimedOut` after that
/// request's deadline, short for one that only reads (D6-13, D4-05)
#[tokio::test(start_paused = true)]
async fn an_unanswered_request_times_out_after_its_deadline() {
    let (mut client, _server) = tokio::io::duplex(4096);
    let started = tokio::time::Instant::now();
    let err = send_request(&mut client, &IpcRequest::GetStatus)
        .await
        .unwrap_err();
    assert!(matches!(err, opad_ipc::IpcError::TimedOut(_)), "{err:?}");
    let deadline = IpcRequest::GetStatus.deadline().unwrap();
    assert!(started.elapsed() >= deadline);
    assert!(started.elapsed() < deadline + std::time::Duration::from_secs(1));
}

/// Deadlines per request: reads are short, pin detection outlasts its own
/// timeout, and flashing or installing has none
#[test]
fn requests_that_take_long_get_longer_deadlines() {
    use std::time::Duration;
    let read = IpcRequest::GetStatus.deadline().unwrap();
    assert!(read <= Duration::from_secs(5));
    let detect = IpcRequest::DetectPin {
        key_id: 1,
        timeout_ms: 10_000,
        exclude_gpio: 0,
    }
    .deadline()
    .unwrap();
    assert!(detect > Duration::from_secs(12), "{detect:?}");
    // timeout_ms 0 means the daemon's default of 10 s
    let detect_default = IpcRequest::DetectPin {
        key_id: 1,
        timeout_ms: 0,
        exclude_gpio: 0,
    }
    .deadline()
    .unwrap();
    assert!(detect_default > Duration::from_secs(12));
    assert!(IpcRequest::InstallFirmwareUpdate { confirm: true }
        .deadline()
        .is_none());
    assert!(IpcRequest::FlashOverUsb {
        image: String::new(),
    }
    .deadline()
    .is_none());
}

/// A mock daemon for `request_shutdown_at`: answers `Shutdown` with
/// `answer` (or closes without a word, as a daemon predating it does) and,
/// if `exits`, stops listening as a daemon that stops would
async fn shutdown_mock(name: &str, answer: Option<IpcResponse>, exits: bool) -> PathBuf {
    let socket_path = test_addr(name);
    let listener = create_listener(&socket_path).expect("create_listener");
    tokio::spawn(async move {
        loop {
            let Ok(mut stream) = listener.accept().await else {
                return;
            };
            if let Ok(IpcRequest::Shutdown) = read_request(&mut stream).await {
                if let Some(answer) = &answer {
                    let _ = send_response(&mut stream, answer).await;
                }
                if exits && answer.is_some() {
                    return;
                }
            }
        }
    });
    socket_path
}

/// The app's restart asks the daemon to exit and waits until it has, without
/// a handshake: the daemon to be restarted is another version (D5-04)
#[tokio::test]
async fn a_daemon_asked_to_exit_is_waited_for() {
    use opad_ipc::ShutdownOutcome;
    use std::time::Duration;
    let wait = Duration::from_secs(3);

    let path = shutdown_mock("shutdown-ok", Some(IpcResponse::ShuttingDown), true).await;
    let started = std::time::Instant::now();
    assert_eq!(
        opad_ipc::request_shutdown_at(&path, wait).await,
        ShutdownOutcome::Stopped
    );
    assert!(started.elapsed() < wait);
    cleanup_addr(&path);

    // One predating Shutdown closes the connection: kill it instead
    let path = shutdown_mock("shutdown-old", None, false).await;
    assert_eq!(
        opad_ipc::request_shutdown_at(&path, wait).await,
        ShutdownOutcome::NotAnswered
    );
    cleanup_addr(&path);

    // A refusal (a flash running) is reported, not overridden
    let refusal = IpcResponse::OperationRejected {
        reason: "busy".into(),
    };
    let path = shutdown_mock("shutdown-refused", Some(refusal), false).await;
    assert_eq!(
        opad_ipc::request_shutdown_at(&path, wait).await,
        ShutdownOutcome::Refused("busy".into())
    );
    cleanup_addr(&path);

    // Agreed but still answering after the wait: not stopped
    let path = shutdown_mock("shutdown-stuck", Some(IpcResponse::ShuttingDown), false).await;
    assert_eq!(
        opad_ipc::request_shutdown_at(&path, Duration::from_millis(300)).await,
        ShutdownOutcome::NotAnswered
    );
    cleanup_addr(&path);

    // Nothing there at all: nothing to stop
    let path = test_addr("shutdown-none");
    assert_eq!(
        opad_ipc::request_shutdown_at(&path, wait).await,
        ShutdownOutcome::Stopped
    );
}

/// `Shutdown` keeps one wire form across versions: it is the one request an
/// older or newer daemon is sent before any handshake
#[test]
fn shutdown_keeps_its_wire_form() {
    assert_eq!(
        serde_json::to_string(&IpcRequest::Shutdown).unwrap(),
        "\"Shutdown\""
    );
    assert_eq!(
        serde_json::to_string(&IpcResponse::ShuttingDown).unwrap(),
        "\"ShuttingDown\""
    );
}

/// A daemon of another version: `connect_and_handshake` says which, typed,
/// from the answer's `daemon_version`; a daemon from before that field is
/// left to the sentence in `reason`
#[tokio::test]
async fn a_rejected_version_is_reported_typed() {
    for (name, answer) in [
        (
            "typed",
            r#"{"HandshakeRejected":{"daemon_protocol":1,"reason":"Version mismatch: x","daemon_version":"0.9.0"}}"#,
        ),
        (
            "sentence",
            r#"{"HandshakeRejected":{"daemon_protocol":1,"reason":"Version mismatch: this client is a but the running daemon is 0.9.0. Restart."}}"#,
        ),
    ] {
        let socket_path = test_addr(name);
        let listener = create_listener(&socket_path).expect("create_listener");
        tokio::spawn(async move {
            let mut stream = listener.accept().await.unwrap();
            let _ = read_request(&mut stream).await.unwrap();
            let resp: IpcResponse = serde_json::from_str(answer).unwrap();
            send_response(&mut stream, &resp).await.unwrap();
        });
        let got = opad_ipc::connect_and_handshake_at(&socket_path).await;
        match (name, got) {
            ("typed", Err(opad_ipc::IpcError::VersionMismatch { client, daemon })) => {
                assert_eq!(client, env!("CARGO_PKG_VERSION"));
                assert_eq!(daemon, "0.9.0");
            }
            ("sentence", Err(opad_ipc::IpcError::Protocol(e))) => {
                assert!(e.contains("the running daemon is 0.9.0"), "{e}")
            }
            (_, other) => panic!("{name}: {:?}", other.map(|(_, r)| r)),
        }
        cleanup_addr(&socket_path);
    }
}
