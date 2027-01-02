use caligo_core::media_tool::{
    os_process_runner, ContainerFormat, LicenseDeclaration, MediaError, MediaProcessRunner,
    MediaTool, MediaToolConfig, ProcessResult, StopToken, ThumbnailFormat, ToolDeclaration,
};
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

fn temp_root(tag: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("caligo-media-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    path
}

fn declaration(path: &Path, bytes: &[u8]) -> ToolDeclaration {
    fs::write(path, bytes).unwrap();
    let mut hash = Sha256::new();
    hash.update(bytes);
    ToolDeclaration {
        executable: path.to_path_buf(),
        sha256: caligo_model::hex::hex_lower(hash.finalize()),
        version: "fake-1".into(),
        license: LicenseDeclaration {
            name: "test-license".into(),
            source: "local test fixture".into(),
            path: None,
        },
    }
}

fn config(root: &Path) -> MediaToolConfig {
    MediaToolConfig {
        ffmpeg: declaration(&root.join("fake-ffmpeg.exe"), b"fake ffmpeg executable"),
        ffprobe: declaration(&root.join("fake-ffprobe.exe"), b"fake ffprobe executable"),
        silk_decoder: None,
        silk_encoder: None,
        work_root: root.join("jobs"),
        timeout_ms: 100,
        max_stdout_stderr_bytes: 1024,
        max_input_bytes: 1024 * 1024,
        max_output_bytes: 1024 * 1024,
    }
}

struct FakeRunner {
    mode: FakeMode,
}

enum FakeMode {
    Normal,
    Video,
    Timeout,
    OutputLimit,
    ExitFailure,
    Stopped,
}

impl MediaProcessRunner for FakeRunner {
    fn run(
        &self,
        executable: &Path,
        args: &[OsString],
        cwd: &Path,
        _timeout: Duration,
        _output_limit: u64,
        _stop: &StopToken,
    ) -> Result<ProcessResult, MediaError> {
        assert!(executable.is_absolute());
        assert!(cwd.is_absolute());
        match self.mode {
            FakeMode::Timeout => return Err(MediaError::TimedOut),
            FakeMode::OutputLimit => return Err(MediaError::OutputLimit),
            FakeMode::ExitFailure => {
                return Ok(ProcessResult {
                    success: false,
                    code: Some(17),
                    stdout: Vec::new(),
                    stderr: b"fake failure".to_vec(),
                })
            }
            FakeMode::Stopped => return Err(MediaError::Stopped),
            FakeMode::Normal | FakeMode::Video => {}
        }
        let output = args.last().expect("operation has an output/path argument");
        if executable.file_name().and_then(|name| name.to_str()) == Some("fake-ffprobe.exe") {
            assert_eq!(args.first().map(|arg| arg.to_str()), Some(Some("-protocol_whitelist")));
            assert!(!args.iter().any(|arg| arg == "-nostdin"));
        }
        if args.first().is_some_and(|arg| arg == "decode") {
            assert_eq!(executable.file_name().unwrap(), "fake-silk.exe");
            assert_eq!(args[3], "--sample-rate");
            assert_eq!(args[4], "24000");
            assert!(fs::read(Path::new(&args[2]))
                .unwrap()
                .starts_with(b"\x02#!SILK_V3"));
        }
        if args.first().is_some_and(|arg| arg == "encode") {
            assert_eq!(executable.file_name().unwrap(), "fake-silk.exe");
            assert_eq!(args[3], "--sample-rate");
            assert_eq!(args[4], "24000");
            assert_eq!(args[5], "--tencent");
            assert_eq!(fs::read(Path::new(&args[2])).unwrap(), [0, 1, 2, 3]);
            fs::write(PathBuf::from(output), b"\x02#!SILK_V3\x02\x00\x11\x22").unwrap();
            return Ok(ProcessResult {
                success: true,
                code: Some(0),
                stdout: Vec::new(),
                stderr: Vec::new(),
            });
        }
        let output = PathBuf::from(output);
        if output.extension().and_then(|value| value.to_str()) == Some("pcm") {
            fs::write(output, [0x00, 0x01, 0x02, 0x03]).unwrap();
            return Ok(ProcessResult {
                success: true,
                code: Some(0),
                stdout: Vec::new(),
                stderr: Vec::new(),
            });
        }
        if output.extension().and_then(|value| value.to_str()) == Some("wav") {
            fs::write(output, b"RIFFfakeWAVE").unwrap();
        } else if output.extension().and_then(|value| value.to_str()) == Some("ogg") {
            fs::write(output, b"OggSfake").unwrap();
        } else if output.extension().and_then(|value| value.to_str()) == Some("png") {
            if matches!(self.mode, FakeMode::Video) {
                let hex = "89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d49444154789c63105432fe0f000214016604e0de7f0000000049454e44ae426082";
                let png: Vec<u8> = (0..hex.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                    .collect();
                fs::write(output, png).unwrap();
            } else {
                fs::write(output, b"\x89PNG\r\n\x1a\nfake").unwrap();
            }
        }
        let probe = if matches!(self.mode, FakeMode::Video) {
            br#"{"format":{"duration":"2.0"},"streams":[{"width":320,"height":240}]}"#.to_vec()
        } else {
            br#"{"format":{"duration":"2.5"},"streams":[{"width":640,"height":360}]}"#.to_vec()
        };
        Ok(ProcessResult {
            success: true,
            code: Some(0),
            stdout: probe,
            stderr: Vec::new(),
        })
    }
}

fn tool(root: &Path, mode: FakeMode) -> MediaTool {
    MediaTool::with_runner_for_tests(config(root), Arc::new(FakeRunner { mode })).unwrap()
}

#[test]
fn regular_operations_return_fixed_formats_and_cleanup_jobs() {
    let root = temp_root("formats");
    let input = root.join("input.local");
    fs::write(&input, b"regular local fixture").unwrap();
    let media = tool(&root, FakeMode::Normal);
    let stop = StopToken::default();

    let probe = media.probe(&input, &stop).unwrap();
    assert_eq!(probe.duration_seconds, 2.5);
    assert_eq!((probe.width, probe.height), (Some(640), Some(360)));

    let pcm = media.audio_to_pcm(&input, &stop).unwrap();
    assert_eq!(pcm.format, "s16le-24khz-mono");
    assert_eq!(pcm.bytes, vec![0, 1, 2, 3]);

    let wav = media
        .pcm_to_container(&pcm.bytes, ContainerFormat::Wav, &stop)
        .unwrap();
    assert_eq!(wav.format, "wav");
    assert_eq!(&wav.bytes[..4], b"RIFF");

    let ogg = media
        .pcm_to_container(&pcm.bytes, ContainerFormat::Ogg, &stop)
        .unwrap();
    assert_eq!(ogg.format, "ogg");
    assert_eq!(&ogg.bytes[..4], b"OggS");

    let thumbnail = media
        .thumbnail(&input, ThumbnailFormat::Png, &stop)
        .unwrap();
    assert_eq!(thumbnail.format, "png");
    assert_eq!(&thumbnail.bytes[..8], b"\x89PNG\r\n\x1a\n");
    assert!(fs::read_dir(root.join("jobs"))
        .map(|mut entries| entries.next().is_none())
        .unwrap_or(true));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn bad_hash_is_rejected_before_media_execution() {
    let root = temp_root("hash");
    let mut configuration = config(&root);
    configuration.ffmpeg.sha256 = "00".repeat(32);
    let error = match MediaTool::with_runner_for_tests(
        configuration,
        Arc::new(FakeRunner {
            mode: FakeMode::Normal,
        }),
    ) {
        Ok(_) => panic!("bad hash unexpectedly accepted"),
        Err(error) => error,
    };
    assert!(matches!(error, MediaError::ToolHashMismatch { .. }));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn silk_conversion_requires_a_configured_decoder_and_cleans_private_jobs() {
    let root = temp_root("silk");
    let mut configuration = config(&root);
    let runner = Arc::new(FakeRunner {
        mode: FakeMode::Normal,
    });
    let stop = StopToken::default();
    let voice = b"\x02#!SILK_V3\x02\x00\x11\x22";
    let media = MediaTool::with_runner_for_tests(configuration.clone(), runner.clone()).unwrap();
    assert!(matches!(
        media.silk_to_container(voice, ContainerFormat::Wav, &stop),
        Err(MediaError::ToolUnavailable(_))
    ));
    let decoder = root.join("fake-silk.exe");
    configuration.silk_decoder = Some(declaration(&decoder, b"fixture decoder"));
    let media = MediaTool::with_runner_for_tests(configuration, runner).unwrap();
    assert!(matches!(
        media.silk_to_container(b"#!SILK_V3", ContainerFormat::Wav, &stop),
        Err(MediaError::InvalidInput(_))
    ));
    for format in [ContainerFormat::Wav, ContainerFormat::Ogg] {
        let converted = media.silk_to_container(voice, format, &stop).unwrap();
        assert_eq!(
            &converted.bytes[..4],
            if format == ContainerFormat::Wav {
                b"RIFF"
            } else {
                b"OggS"
            }
        );
    }
    assert!(fs::read_dir(root.join("jobs")).unwrap().next().is_none());
    fs::write(&decoder, b"changed decoder").unwrap();
    assert!(matches!(
        media.silk_to_container(voice, ContainerFormat::Wav, &stop),
        Err(MediaError::ToolHashMismatch { .. })
    ));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn silk_encoder_converts_audio_and_requires_configuration() {
    let root = temp_root("silk-encoder");
    let input = root.join("input.wav");
    fs::write(&input, b"RIFFfakeWAVE").unwrap();
    let stop = StopToken::default();
    let mut configuration = config(&root);
    let runner = Arc::new(FakeRunner {
        mode: FakeMode::Normal,
    });
    let media = MediaTool::with_runner_for_tests(configuration.clone(), runner.clone()).unwrap();
    assert!(matches!(
        media.container_file_to_silk(&input, &stop),
        Err(MediaError::ToolUnavailable(_))
    ));
    let encoder = root.join("fake-silk.exe");
    configuration.silk_encoder = Some(declaration(&encoder, b"fixture encoder"));
    let media = MediaTool::with_runner_for_tests(configuration, runner).unwrap();
    let encoded = media.container_file_to_silk(&input, &stop).unwrap();
    assert_eq!(encoded.format, "silk");
    assert!(encoded.bytes.starts_with(b"\x02#!SILK_V3"));
    assert!(fs::read_dir(root.join("jobs")).unwrap().next().is_none());
    fs::write(&encoder, b"changed encoder").unwrap();
    assert!(matches!(
        media.container_file_to_silk(&input, &stop),
        Err(MediaError::ToolHashMismatch { .. })
    ));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn silk_encoder_accepts_bounded_wav_and_ogg_bytes() {
    let root = temp_root("silk-encoder-bytes");
    let stop = StopToken::default();
    let runner = Arc::new(FakeRunner {
        mode: FakeMode::Normal,
    });
    let configuration = config(&root);
    let media = MediaTool::with_runner_for_tests(configuration.clone(), runner.clone()).unwrap();
    assert!(matches!(
        media.container_bytes_to_silk(b"RIFFfakeWAVE", &stop),
        Err(MediaError::ToolUnavailable(_))
    ));
    let encoder = root.join("fake-silk.exe");
    let mut configuration = configuration;
    configuration.silk_encoder = Some(declaration(&encoder, b"fixture encoder"));
    let media = MediaTool::with_runner_for_tests(configuration.clone(), runner).unwrap();
    for bytes in [&b"RIFFfakeWAVE"[..], &b"OggSfixture"[..]] {
        let encoded = media.container_bytes_to_silk(bytes, &stop).unwrap();
        assert_eq!(encoded.format, "silk");
        assert!(encoded.bytes.starts_with(b"\x02#!SILK_V3"));
    }
    for bad in [&b""[..], &b"RIFFxxxxNOPE"[..], &b"Ogg"[..], &b"not audio"[..]] {
        assert!(matches!(
            media.container_bytes_to_silk(bad, &stop),
            Err(MediaError::InvalidInput(_))
        ));
    }
    let stopped = StopToken::default();
    stopped.stop();
    assert!(matches!(
        media.container_bytes_to_silk(b"RIFFfakeWAVE", &stopped),
        Err(MediaError::Stopped)
    ));
    let mut limited_config = configuration;
    limited_config.max_input_bytes = 8;
    let limited =
        MediaTool::with_runner_for_tests(limited_config, Arc::new(FakeRunner { mode: FakeMode::Normal }))
            .unwrap();
    assert!(matches!(
        limited.container_bytes_to_silk(b"RIFFfakeWAVE", &stop),
        Err(MediaError::FileTooLarge { .. })
    ));
    assert!(fs::read_dir(root.join("jobs")).unwrap().next().is_none());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn timeout_output_limit_and_exit_failure_are_preserved() {
    let root = temp_root("failures");
    let input = root.join("input.local");
    fs::write(&input, b"regular local fixture").unwrap();
    let stop = StopToken::default();

    let timeout = tool(&root, FakeMode::Timeout)
        .probe(&input, &stop)
        .unwrap_err();
    assert!(matches!(timeout, MediaError::TimedOut));
    let output = tool(&root, FakeMode::OutputLimit)
        .probe(&input, &stop)
        .unwrap_err();
    assert!(matches!(output, MediaError::OutputLimit));
    let failed = tool(&root, FakeMode::ExitFailure)
        .probe(&input, &stop)
        .unwrap_err();
    assert!(matches!(
        failed,
        MediaError::ProcessFailed { code: Some(17), .. }
    ));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn input_must_be_absolute_regular_file_and_pcm_is_bounded() {
    let root = temp_root("input");
    let media = tool(&root, FakeMode::Normal);
    let stop = StopToken::default();
    let relative = Path::new("relative.input");
    assert!(matches!(
        media.probe(relative, &stop),
        Err(MediaError::InvalidConfig(_))
    ));
    let directory = root.join("directory");
    fs::create_dir(&directory).unwrap();
    assert!(matches!(
        media.probe(&directory, &stop),
        Err(MediaError::InvalidInput(_))
    ));
    assert!(matches!(
        media.pcm_to_container(&[1], ContainerFormat::Wav, &stop),
        Err(MediaError::InvalidInput(_))
    ));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn stop_token_is_observable_and_does_not_create_an_output() {
    let root = temp_root("stop");
    let input = root.join("input.local");
    fs::write(&input, b"regular local fixture").unwrap();
    let stop = StopToken::default();
    stop.stop();
    assert!(stop.is_stopped());
    let error = tool(&root, FakeMode::Stopped)
        .probe(&input, &stop)
        .unwrap_err();
    assert!(matches!(error, MediaError::Stopped));
    let _ = fs::remove_dir_all(root);
}

#[test]
#[ignore = "runs the current test executable as a child fixture"]
fn process_child_fixture() {
    match std::env::args().find(|arg| arg == "--media-child-timeout") {
        Some(_) => std::thread::sleep(Duration::from_secs(30)),
        None => {
            let count = std::env::args()
                .find_map(|arg| {
                    arg.strip_prefix("--media-child-output=")
                        .and_then(|v| v.parse::<usize>().ok())
                })
                .unwrap_or(0);
            if count > 0 {
                print!("{}", "x".repeat(count));
            }
        }
    }
}

#[test]
fn daemon_video_upload_probes_thumbnails_and_cleans_up_resources() {
    let root = temp_root("video-upload");
    let mut video_bytes = Vec::new();
    video_bytes.extend_from_slice(&24u32.to_be_bytes());
    video_bytes.extend_from_slice(b"ftyp");
    video_bytes.extend_from_slice(b"isom\0\0\0\0isommp41");
    video_bytes.extend_from_slice(&8u32.to_be_bytes());
    video_bytes.extend_from_slice(b"moov");
    video_bytes.extend_from_slice(&9u32.to_be_bytes());
    video_bytes.extend_from_slice(b"mdat\0");
    let mut config = config(&root);
    config.work_root = root.join("video-jobs");
    let media = MediaTool::with_runner_for_tests(
        config,
        Arc::new(FakeRunner {
            mode: FakeMode::Video,
        }),
    )
    .unwrap();
    let unique = format!("{}-{}", std::process::id(), root.file_name().unwrap().to_string_lossy());
    let daemon_config = caligo_core::daemon::DaemonConfig {
        pipe_prefix: format!("caligo-video-lab-{unique}"),
        journal_path: root.join("journal.log"),
        module_baseline: "lab-baseline".into(),
        account: "10001".into(),
        core_build: caligo_core::CORE_BUILD.into(),
        expect_client_pid: 0,
        runtime: caligo_core::runtime::RuntimeConfig::default(),
        test_fault_break_bridge_after_hello: false,
        test_fault_break_bridge_after_result: false,
    };
    assert!(caligo_model::video::validate_mp4(&video_bytes));
    let stop = StopToken::default();
    let probe = media.probe_bytes(&video_bytes, &stop).unwrap();
    assert_eq!((probe.duration_seconds, probe.width, probe.height), (2.0, Some(320), Some(240)));
    let thumb = media
        .thumbnail_bytes(&video_bytes, ThumbnailFormat::Png, &stop)
        .unwrap();
    assert_eq!(thumb.bytes.len(), 70);
    assert!(caligo_model::png::dimensions(&thumb.bytes).is_some());
    let daemon = caligo_core::daemon::Daemon::start_with_media(
        daemon_config,
        None,
        Some(media),
    )
    .unwrap();
    let upload = daemon.upload_video(video_bytes.clone()).unwrap();
    assert!(upload.upload_id.starts_with("caligo-video-upload:10001:"));
    assert_eq!(upload.size, 41);
    assert_eq!((upload.width, upload.height, upload.duration_ms), (320, 240, 2000));
    assert_eq!(
        upload.sha256,
        "aeb75f1b4e23a4c22ddae6eea659368c14132eaacb7e1e646ff3099aa716584e"
    );
    let resource = daemon.resolve_video_upload(&upload.upload_id).unwrap();
    assert_eq!(resource.thumb_size, 70);
    assert_eq!(fs::read(&resource.video_path).unwrap(), video_bytes);
    assert_eq!(fs::read(&resource.thumb_path).unwrap().len(), 70);
    daemon.delete_video_upload(&upload.upload_id).unwrap();
    assert!(daemon.resolve_video_upload(&upload.upload_id).is_err());
    assert!(!Path::new(&resource.video_path).exists());
    assert_eq!(
        daemon.upload_video(b"not mp4".to_vec()).unwrap_err(),
        caligo_model::capability::VideoUploadError::Invalid
    );

    let no_media = caligo_core::daemon::Daemon::start(caligo_core::daemon::DaemonConfig {
        pipe_prefix: format!("caligo-video-lab-none-{unique}"),
        journal_path: root.join("journal-none.log"),
        module_baseline: "lab-baseline".into(),
        account: "10001".into(),
        core_build: caligo_core::CORE_BUILD.into(),
        expect_client_pid: 0,
        runtime: caligo_core::runtime::RuntimeConfig::default(),
        test_fault_break_bridge_after_hello: false,
        test_fault_break_bridge_after_result: false,
    })
    .unwrap();
    assert_eq!(
        no_media.upload_video(video_bytes).unwrap_err(),
        caligo_model::capability::VideoUploadError::Unsupported
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn real_runner_kills_timed_out_child_and_caps_combined_output() {
    let executable = std::env::current_exe().unwrap();
    let runner = os_process_runner();
    let stop = StopToken::default();
    let cwd = temp_root("child-cwd");
    let timeout = runner
        .run(
            &executable,
            &[
                OsString::from("--ignored"),
                OsString::from("--exact"),
                OsString::from("process_child_fixture"),
                OsString::from("--nocapture"),
                OsString::from("--"),
                OsString::from("--media-child-timeout"),
            ],
            &cwd,
            Duration::from_millis(100),
            1024,
            &stop,
        )
        .unwrap_err();
    assert!(matches!(timeout, MediaError::TimedOut));

    let output = runner
        .run(
            &executable,
            &[
                OsString::from("--ignored"),
                OsString::from("--exact"),
                OsString::from("process_child_fixture"),
                OsString::from("--nocapture"),
                OsString::from("--"),
                OsString::from("--media-child-output=4096"),
            ],
            &cwd,
            Duration::from_secs(2),
            512,
            &stop,
        )
        .unwrap_err();
    assert!(matches!(output, MediaError::OutputLimit));
    let _ = fs::remove_dir_all(cwd);
}
