use crate::{Failure, abi, invalid};
use shinki_emu_sdk::runtime::{ConfigEntry, ConfigValue};
use std::{path::PathBuf, sync::LazyLock};

struct Schema {
    fields: Vec<abi::ConfigField>,
    formats: [abi::Bytes; 1],
    _encodings: Box<[abi::Bytes; 4]>,
}
// All spans point to immutable literals; arrays live for the module lifetime.
unsafe impl Send for Schema {}
unsafe impl Sync for Schema {}
const fn b(s: &'static str) -> abi::Bytes {
    abi::Bytes::from_static(s.as_bytes())
}
fn field(
    id: &'static str,
    label: &'static str,
    text: &'static str,
    kind: u32,
    flags: u32,
) -> abi::ConfigField {
    abi::ConfigField {
        id: b(id),
        label: b(label),
        group: b("cmvs-rs"),
        default_value: abi::ConfigValue {
            kind,
            reserved: 0,
            integer: 0,
            number: 0.0,
            text: b(text),
        },
        integer_min: 0,
        integer_max: u32::MAX as i64,
        number_min: 0.0,
        number_max: 0.0,
        max_bytes: abi::MAX_CONFIG_TEXT as u32,
        flags,
        choices: std::ptr::null(),
        choice_count: 0,
        description: abi::Bytes::EMPTY,
        choice_labels: std::ptr::null(),
        step: if kind == abi::VALUE_INTEGER { 1.0 } else { 0.0 },
        unit: abi::Bytes::EMPTY,
    }
}
static SCHEMA: LazyLock<Schema> = LazyLock::new(|| {
    let mut encoding = field("encoding", "Text encoding", "auto", abi::VALUE_ENUM, 0);
    let encodings = Box::new([b("auto"), b("shift-jis"), b("gbk"), b("utf-8")]);
    encoding.choices = encodings.as_ptr();
    encoding.choice_count = encodings.len();
    encoding.choice_labels = encodings.as_ptr();
    Schema {
        fields: vec![
            encoding,
            field(
                "profile",
                "Upstream engine profile (empty: detect)",
                "",
                abi::VALUE_STRING,
                0,
            ),
            field(
                "font",
                "OpenType font (empty: system default)",
                "",
                abi::VALUE_STRING,
                abi::CONFIG_FLAG_FILE_PATH,
            ),
            field(
                "font-face",
                "Font collection face index (manual font)",
                "",
                abi::VALUE_INTEGER,
                0,
            ),
            field(
                "user-data-dir",
                "Upstream user data directory (optional, outside game)",
                "",
                abi::VALUE_STRING,
                abi::CONFIG_FLAG_DIRECTORY_PATH,
            ),
            field(
                "block-unreviewed",
                "Block unreviewed commands",
                "",
                abi::VALUE_BOOL,
                0,
            ),
            field(
                "block-presumed",
                "Block presumed commands",
                "",
                abi::VALUE_BOOL,
                0,
            ),
        ],
        formats: [b("cmvs.ps2a")],
        _encodings: encodings,
    }
});
pub fn descriptor() -> abi::Descriptor {
    abi::Descriptor {
        header: abi::Header::of::<abi::Descriptor>(),
        family_id: b("cmvs"),
        plugin_id: b("cmvs-rs"),
        version: b(env!("CARGO_PKG_VERSION")),
        behavior: Some(abi::behaviors!(abi::CAP_CPU_SURFACE => 1)),
        formats: SCHEMA.formats.as_ptr(),
        format_count: SCHEMA.formats.len(),
        configuration: SCHEMA.fields.as_ptr(),
        configuration_count: SCHEMA.fields.len(),
        display_name: b("cmvs-rs"),
        family_name: b("CMVS / CVNS"),
        render: abi::RenderExtentSupport::default(),
    }
}
#[derive(Default)]
pub struct Settings {
    pub profile: Option<String>,
    pub font: Option<PathBuf>,
    pub font_face: u32,
    pub user: Option<PathBuf>,
    pub block_unreviewed: bool,
    pub block_presumed: bool,
    pub encoding: Option<String>,
}
impl Settings {
    pub fn parse(entries: Vec<ConfigEntry>) -> Result<Self, Failure> {
        let mut result = Self::default();
        for entry in entries {
            match (entry.id.as_str(), entry.value) {
                ("encoding", ConfigValue::Enum(v)) => result.encoding = Some(v),
                ("profile", ConfigValue::String(v)) if !v.is_empty() => result.profile = Some(v),
                ("font", ConfigValue::String(v)) if !v.is_empty() => result.font = Some(v.into()),
                ("user-data-dir", ConfigValue::String(v)) if !v.is_empty() => {
                    result.user = Some(v.into())
                }
                ("profile" | "font" | "user-data-dir", ConfigValue::String(_)) => {}
                ("font-face", ConfigValue::Integer(v)) => {
                    result.font_face = v.try_into().map_err(|_| invalid(abi::INVALID_ARGUMENT))?
                }
                ("block-unreviewed", ConfigValue::Bool(v)) => result.block_unreviewed = v,
                ("block-presumed", ConfigValue::Bool(v)) => result.block_presumed = v,
                _ => return Err(invalid(abi::INVALID_ARGUMENT)),
            }
        }
        Ok(result)
    }
}
