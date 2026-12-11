use cmvs_core::TextEncoding;
use cmvs_desktop::font::FontRenderer;
use std::{error::Error, path::Path};

pub fn load(
    override_path: Option<&Path>,
    override_face: u32,
    encoding: TextEncoding,
) -> Result<Option<FontRenderer>, Box<dyn Error + Send + Sync>> {
    if let Some(path) = override_path {
        return FontRenderer::read(path, override_face)
            .map(|font| Some(font.with_text_encoding(encoding)));
    }

    let directories = cmvs_native::font_directories();
    for &(name, face) in candidates(encoding) {
        for directory in &directories {
            let path = directory.join(name);
            if let Ok(font) = FontRenderer::read(&path, face) {
                tracing::debug!(path = %path.display(), face, "Selected the CMVS system font");
                return Ok(Some(font.with_text_encoding(encoding)));
            }
        }
    }

    tracing::warn!(
        ?encoding,
        "No supported system CJK font was found; set the CMVS OpenType font in core settings"
    );
    Ok(None)
}

fn candidates(encoding: TextEncoding) -> &'static [(&'static str, u32)] {
    let simplified_chinese = encoding == TextEncoding::Gbk;

    #[cfg(target_os = "windows")]
    {
        if simplified_chinese {
            &[("msyh.ttc", 0), ("simsun.ttc", 0)]
        } else {
            &[("msgothic.ttc", 0), ("meiryo.ttc", 0), ("YuGothR.ttc", 0)]
        }
    }
    #[cfg(target_os = "macos")]
    {
        if simplified_chinese {
            &[("PingFang.ttc", 0), ("STHeiti Medium.ttc", 0)]
        } else {
            &[
                ("ヒラギノ角ゴシック W3.ttc", 0),
                ("Hiragino Sans GB.ttc", 0),
            ]
        }
    }
    #[cfg(target_os = "linux")]
    {
        if simplified_chinese {
            &[
                ("NotoSansCJKsc-Regular.otf", 0),
                ("NotoSansCJK-Regular.ttc", 2),
                ("wqy-zenhei.ttc", 0),
            ]
        } else {
            &[
                ("NotoSansCJKjp-Regular.otf", 0),
                ("NotoSansCJK-Regular.ttc", 0),
                ("ipa-gothic.ttf", 0),
                ("ipag.ttf", 0),
            ]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_font_override_is_reported() {
        let missing = Path::new("missing-cmvs-font-for-test.ttf");
        assert!(load(Some(missing), 0, TextEncoding::ShiftJis).is_err());
    }
}
