use caligo_core::daemon::{Daemon, DaemonConfig};
use caligo_model::capability::{FileUploadError, MAX_FILE_UPLOADS};
use std::fs;
use std::path::Path;

fn temp_root(label: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!(
        "caligo-file-lab-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&root).unwrap();
    root
}

#[test]
fn daemon_file_upload_spools_validates_and_cleans_up_resources() {
    let root = temp_root("lifecycle");
    let unique = format!("{}-{}", std::process::id(), root.file_name().unwrap().to_string_lossy());
    let daemon = Daemon::start(DaemonConfig {
        pipe_prefix: format!("caligo-file-lab-{unique}"),
        journal_path: root.join("journal.log"),
        module_baseline: "lab-baseline".into(),
        account: "10001".into(),
        core_build: caligo_core::CORE_BUILD.into(),
        expect_client_pid: 0,
        runtime: caligo_core::runtime::RuntimeConfig::default(),
        test_fault_break_bridge_after_hello: false,
        test_fault_break_bridge_after_result: false,
    })
    .unwrap();
    let bytes = b"hello".to_vec();
    let upload = daemon.upload_file("probe.txt".into(), bytes.clone()).unwrap();
    assert!(upload.upload_id.starts_with("caligo-file-upload:10001:"));
    assert_eq!(upload.name, "probe.txt");
    assert_eq!(upload.size, 5);
    assert_eq!(
        upload.sha256,
        "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
    );
    let resource = daemon.resolve_file_upload(&upload.upload_id).unwrap();
    assert_eq!(resource.info, upload);
    assert_eq!(fs::read(&resource.file_path).unwrap(), bytes);
    daemon.delete_file_upload(&upload.upload_id).unwrap();
    assert!(daemon.resolve_file_upload(&upload.upload_id).is_err());
    assert!(!Path::new(&resource.file_path).exists());

    for (name, data, expected) in [
        ("../probe.txt", b"hello".to_vec(), FileUploadError::Invalid),
        ("setup.exe", b"hello".to_vec(), FileUploadError::Invalid),
        ("probe.txt", Vec::new(), FileUploadError::Invalid),
        (
            "probe.txt",
            vec![0u8; caligo_model::file::MAX_SEND_BYTES + 1],
            FileUploadError::TooLarge,
        ),
    ] {
        assert_eq!(daemon.upload_file(name.into(), data).unwrap_err(), expected);
    }

    for index in 0..MAX_FILE_UPLOADS {
        daemon
            .upload_file(format!("probe-{index}.txt"), b"hello".to_vec())
            .unwrap();
    }
    assert_eq!(
        daemon
            .upload_file("probe-full.txt".into(), b"hello".to_vec())
            .unwrap_err(),
        FileUploadError::Capacity
    );
    let _ = fs::remove_dir_all(root);
}
