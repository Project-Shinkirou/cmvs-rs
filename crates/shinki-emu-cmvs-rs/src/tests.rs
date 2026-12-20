use super::*;

unsafe extern "C" fn emit(_: *mut c_void, _: *const abi::LogRecord) {}
unsafe extern "C" fn flush(_: *mut c_void) {}
unsafe extern "C" fn not_cancelled(_: *mut c_void, _: u64) -> u32 {
    0
}

#[test]
fn runtime_manifest_matches_native_descriptor() {
    let mut api = std::ptr::null();
    assert_eq!(
        unsafe { shinki_emu_query(abi::ABI_VERSION, &mut api) },
        abi::OK
    );
    let api = unsafe { api.as_ref() }.unwrap();
    let mut error = abi::Error::default();
    let diagnostics = abi::Diagnostics {
        header: abi::Header::of::<abi::Diagnostics>(),
        context: std::ptr::null_mut(),
        emit: Some(emit),
        flush: Some(flush),
    };
    assert_eq!(
        unsafe { api.table::<abi::DiagnosticsSinkV1>(abi::DIAGNOSTICS_EXTENSION, abi::DiagnosticsSinkV1::HEADER).unwrap().unwrap().initialize.unwrap()(&diagnostics, &mut error) },
        abi::OK
    );
    let mut descriptor = std::mem::MaybeUninit::uninit();
    assert_eq!(
        unsafe { api.describe.unwrap()(descriptor.as_mut_ptr(), &mut error) },
        abi::OK
    );
    let descriptor = unsafe { descriptor.assume_init() };
    unsafe { descriptor.validate() }.unwrap();
    let runtime: serde_json::Value =
        serde_json::from_str(include_str!("../../../.shinki/runtime.json")).unwrap();
    assert_eq!(
        runtime["display_name"],
        unsafe { descriptor.display_name.text(128) }.unwrap()
    );
    assert_eq!(
        runtime["implementations"],
        serde_json::json!([{
            "plugin_id": unsafe { descriptor.plugin_id.text(128) }.unwrap(),
            "family_id": unsafe { descriptor.family_id.text(128) }.unwrap(),
        }])
    );
}

struct Fixture(std::path::PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn unregistered_release_matches_format_but_open_rejects_without_writing() {
    let root = std::env::temp_dir().join(format!(
        "cmvs-rs-unknown-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&root).unwrap();
    let fixture = Fixture(root);
    let pack = fixture.0.join("data/pack");
    std::fs::create_dir_all(&pack).unwrap();
    std::fs::create_dir(fixture.0.join("save")).unwrap();
    let sentinel = b"original save must remain unchanged";
    std::fs::write(fixture.0.join("save/system.dat"), sentinel).unwrap();

    // Valid uncompressed PS2A container, following the upstream synthetic test convention.
    let mut script = b"PS2A".to_vec();
    for word in [48u32, 0, 0, 1, 2, 0, 0, 0, 0, 6, 0] {
        script.extend_from_slice(&word.to_le_bytes());
    }
    for byte in [0u8, 0, 0, 0, 0, 0x20] {
        script.push(byte.rotate_left(1).wrapping_add(124));
    }
    cmvs_core::format::ps3::Script::decode(&script).unwrap();
    std::fs::write(pack.join("start.ps3"), &script).unwrap();
    // Identification reads archive identity, not its contents; this deliberately has no registry record.
    let archive = b"CPZ6 synthetic unregistered archive identity";
    std::fs::write(pack.join("script.cpz"), archive).unwrap();
    assert!(matches!(
        cmvs_core::profile::Registry::builtin().identify_game(&fixture.0, None),
        Err(cmvs_core::profile::SelectionError::UnknownGame(_))
    ));

    let diagnostics = abi::Diagnostics {
        header: abi::Header::of::<abi::Diagnostics>(),
        context: std::ptr::null_mut(),
        emit: Some(emit),
        flush: Some(flush),
    };
    let mut error = abi::Error::default();
    assert_eq!(unsafe { initialize(&diagnostics, &mut error) }, abi::OK);
    let path = fixture.0.to_str().unwrap();
    let mut detected = std::mem::MaybeUninit::uninit();
    assert_eq!(
        unsafe {
            probe(
                abi::Bytes::new(path.as_bytes()),
                detected.as_mut_ptr(),
                &mut error,
            )
        },
        abi::OK
    );
    let mut request: abi::OpenRequest = unsafe { std::mem::zeroed() };
    request.header = abi::Header::of::<abi::OpenRequest>();
    request.game_path = abi::Bytes::new(path.as_bytes());
    request.session_epoch = 1;
    request.window = abi::WindowState {
        drawable_width: 1280,
        drawable_height: 720,
        scale_factor: 1.0,
        focused: 1,
        suspended: 0,
    };
    request.host.header = abi::Header::of::<abi::HostServices>();
    request.host.cancellation.is_cancelled = Some(not_cancelled);
    let mut opened: abi::OpenResult = unsafe { std::mem::zeroed() };
    for _ in 0..2 {
        assert_eq!(
            unsafe { open(&request, &mut opened, &mut error) },
            abi::NO_MATCH
        );
        assert!(opened.session.is_null());
        assert_eq!(std::fs::read(pack.join("start.ps3")).unwrap(), script);
        assert_eq!(std::fs::read(pack.join("script.cpz")).unwrap(), archive);
        assert_eq!(
            std::fs::read(fixture.0.join("save/system.dat")).unwrap(),
            sentinel
        );
        assert_eq!(
            std::fs::read_dir(fixture.0.join("save")).unwrap().count(),
            1
        );
        assert!(!fixture.0.join(".shinki").exists());
    }
    // Missing resources must not be swallowed as a normal registry non-match.
    std::fs::remove_file(pack.join("script.cpz")).unwrap();
    assert_eq!(
        unsafe { open(&request, &mut opened, &mut error) },
        abi::CORE_ERROR
    );
    assert!(opened.session.is_null());
}
