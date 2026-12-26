//! 把根目录的 ShibaFlip.ico 编进 Windows 可执行文件图标，并提取一张 PNG 给窗口使用。
use std::path::PathBuf;
use std::{env, fs};

const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

struct Entry<'a> {
    header: &'a [u8],
    width: u16,
    data: &'a [u8],
}

fn parse_ico(ico: &[u8]) -> Vec<Entry<'_>> {
    assert!(ico.len() >= 6, "ShibaFlip.ico 文件过短");
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let kind = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    assert!(reserved == 0 && kind == 1 && count > 0, "ShibaFlip.ico 不是有效的 ICO 文件");
    assert!(ico.len() >= 6 + count * 16, "ShibaFlip.ico 目录不完整");

    (0..count)
        .map(|i| {
            let entry = &ico[6 + i * 16..6 + (i + 1) * 16];
            let width = if entry[0] == 0 { 256 } else { entry[0] as u16 };
            let size = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
            let offset = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
            let data = &ico[offset..offset + size];
            Entry { header: &entry[0..12], width, data }
        })
        .collect()
}

fn push_record(res: &mut Vec<u8>, res_type: u16, res_id: u16, flags: u16, data: &[u8]) {
    res.extend_from_slice(&(data.len() as u32).to_le_bytes()); // DataSize
    res.extend_from_slice(&32u32.to_le_bytes()); // HeaderSize
    res.extend_from_slice(&[0xFF, 0xFF]);
    res.extend_from_slice(&res_type.to_le_bytes()); // TYPE
    res.extend_from_slice(&[0xFF, 0xFF]);
    res.extend_from_slice(&res_id.to_le_bytes()); // NAME
    res.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    res.extend_from_slice(&flags.to_le_bytes()); // MemoryFlags
    res.extend_from_slice(&0x0409u16.to_le_bytes()); // LanguageId
    res.extend_from_slice(&0u32.to_le_bytes()); // Version
    res.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    res.extend_from_slice(data);
    while !res.len().is_multiple_of(4) {
        res.push(0);
    }
}

/// 生成标准 Win32 .res 图标资源（RT_ICON + RT_GROUP_ICON），无需依赖 rc.exe。
fn build_res(ico: &[u8], entries: &[Entry<'_>]) -> Vec<u8> {
    let mut res = Vec::with_capacity(ico.len() + entries.len() * 40 + 128);
    // 32 位 .res 文件头
    res.extend_from_slice(&[
        0, 0, 0, 0, 32, 0, 0, 0, 0xFF, 0xFF, 0, 0, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ]);
    let mut group = Vec::with_capacity(6 + entries.len() * 14);
    group.extend_from_slice(&ico[0..6]);
    for (i, entry) in entries.iter().enumerate() {
        let id = (i + 1) as u16;
        push_record(&mut res, 3, id, 0x1010, entry.data); // RT_ICON
        group.extend_from_slice(entry.header);
        group.extend_from_slice(&id.to_le_bytes());
    }
    push_record(&mut res, 14, 1, 0x1030, &group); // RT_GROUP_ICON
    res
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let ico_path = manifest_dir.join("..").join("ShibaFlip.ico");
    println!("cargo:rerun-if-changed=../ShibaFlip.ico");

    let ico = fs::read(&ico_path).expect("找不到 ../ShibaFlip.ico");
    let entries = parse_ico(&ico);
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());

    // 选最接近 128px 的 PNG 给窗口标题栏和任务栏用；如果没有内置 PNG，则退回 ../ShibaFlip.png
    let png = entries
        .iter()
        .filter(|e| e.data.starts_with(PNG_MAGIC))
        .min_by_key(|e| (e.width as i32 - 128).abs())
        .map(|e| e.data);
    if let Some(png) = png {
        fs::write(out.join("icon.png"), png).expect("无法写入 icon.png");
    } else {
        println!("cargo:rerun-if-changed=../ShibaFlip.png");
        fs::copy(manifest_dir.join("..").join("ShibaFlip.png"), out.join("icon.png")).expect("找不到 ../ShibaFlip.png");
    }

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        let res_path = out.join("icon.res");
        fs::write(&res_path, build_res(&ico, &entries)).expect("无法写入 icon.res");
        println!("cargo:rustc-link-arg-bin=shibaflip={}", res_path.display());
    }
}
