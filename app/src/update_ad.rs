//! 更新弹窗 16:9 广告位配置（参考 ShibaFont 的 UpdateDialog 布局）。
//! 默认留空时显示极简「广告位招租 16:9」占位卡片与联系微信号；填入图片与链接后自动展示可点击 16:9 推广图。
use std::io::Read;
use std::time::Duration;
use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};

/// 广告位招租联系微信号。
pub const AD_CONTACT_WECHAT: &str = "ShibaPPT";

/// 广告图最大体积与分辨率上限，避免异常外链占用过多内存。
const MAX_BANNER_BYTES: u64 = 8 << 20;
const MAX_BANNER_SIDE: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpdateAdSlotConfig {
    /// 自定义 16:9 横幅图片链接（http:// 或 https://）。留空时展示「广告位招租」占位卡片。
    pub image_url: &'static str,
    /// 可选点击跳转链接（http:// 或 https://）。留空时不可点击跳转。
    pub link_url: &'static str,
    /// 悬停提示标题。
    pub title: &'static str,
}

/// 更新弹窗 16:9 广告位配置（默认留空）。
/// 填入 `image_url` 和/或 `link_url` 即可在更新弹窗顶部显示可点击的 16:9 横幅。
pub const UPDATE_DIALOG_AD: UpdateAdSlotConfig = UpdateAdSlotConfig {
    image_url: "",
    link_url: "",
    title: "",
};

impl UpdateAdSlotConfig {
    pub fn image_url(&self) -> Option<&str> {
        valid_http_url(self.image_url)
    }

    pub fn link_url(&self) -> Option<&str> {
        valid_http_url(self.link_url)
    }

    pub fn title(&self) -> Option<&str> {
        let trimmed = self.title.trim();
        (!trimmed.is_empty()).then_some(trimmed)
    }
}

pub fn valid_http_url(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://")).then_some(trimmed)
}

/// 解码后的 RGBA 像素数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BannerPixels {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

/// 后台拉取广告横幅原始字节（仅允许 http/https，限制超时与最大体积）。
pub fn fetch_banner_bytes(url: &str) -> Result<Vec<u8>, String> {
    let url = valid_http_url(url).ok_or_else(|| "invalid banner url".to_string())?;
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(Duration::from_secs(15)))
        .user_agent("ShibaFlip")
        .build()
        .into();
    let mut response = agent.get(url).call().map_err(|e| e.to_string())?;
    let mut reader = response.body_mut().with_config().limit(MAX_BANNER_BYTES).reader();
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.is_empty() {
        return Err("empty banner image".into());
    }
    Ok(bytes)
}

/// 尝试将 JPEG 字节流解码为 RGBA 像素。
pub fn decode_jpeg_rgba(bytes: &[u8]) -> Result<BannerPixels, String> {
    let options = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::RGBA)
        .set_max_width(MAX_BANNER_SIDE)
        .set_max_height(MAX_BANNER_SIDE);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    let rgba = decoder.decode().map_err(|e| format!("{e:?}"))?;
    let (width, height) = decoder.dimensions().ok_or_else(|| "missing jpeg dimensions".to_string())?;
    if width == 0 || height == 0 || rgba.len() != width * height * 4 {
        return Err("invalid jpeg dimensions".into());
    }
    Ok(BannerPixels { width, height, rgba })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_ad_slot_is_clean_placeholder() {
        assert_eq!(UPDATE_DIALOG_AD.image_url(), None);
        assert_eq!(UPDATE_DIALOG_AD.link_url(), None);
        assert_eq!(UPDATE_DIALOG_AD.title(), None);
        assert_eq!(AD_CONTACT_WECHAT, "ShibaPPT");
    }

    #[test]
    fn validates_http_and_https_urls_only() {
        assert_eq!(valid_http_url("  https://example.com/ad.png  "), Some("https://example.com/ad.png"));
        assert_eq!(valid_http_url("HTTP://example.com"), Some("HTTP://example.com"));
        assert_eq!(valid_http_url("javascript:alert(1)"), None);
        assert_eq!(valid_http_url("file:///C:/test.png"), None);
        assert_eq!(valid_http_url(""), None);
    }

    #[test]
    fn decodes_valid_jpeg_to_rgba() {
        let mut jpeg = Vec::new();
        let encoder = jpeg_encoder::Encoder::new(&mut jpeg, 90);
        encoder.encode(&[255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255], 2, 2, jpeg_encoder::ColorType::Rgb).unwrap();
        let pixels = decode_jpeg_rgba(&jpeg).unwrap();
        assert_eq!((pixels.width, pixels.height, pixels.rgba.len()), (2, 2, 16));
    }
}
