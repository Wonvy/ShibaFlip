//! 配对码。远程能操作整台电脑，所以只认软件生成的长配对码。
use sha2::{Digest, Sha256};

/// 去掉容易看错的 0 O 1 I L。
const ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
const LENGTH: usize = 20;
/// 只用来联动切换时，自己编的配对码至少要这么长。
pub const MIN_LENGTH: usize = 6;

pub fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("系统无法提供随机数");
    bytes
}

/// 20 个随机字符，约 99 位强度。
pub fn generate() -> String {
    let limit = (256 / ALPHABET.len() * ALPHABET.len()) as u8; // 丢掉多余的，保证每个字符机会相同
    let mut text = String::new();
    while text.len() < LENGTH {
        let [byte] = random::<1>();
        if byte < limit {
            text.push(ALPHABET[byte as usize % ALPHABET.len()] as char);
        }
    }
    group(&text)
}

/// 把双方算出的钥匙写成配对码的样子。
pub fn from_secret(secret: &[u8]) -> String {
    let mut text = String::new();
    for round in 0u32.. {
        let block = Sha256::new().chain_update("ShibaFlip pair").chain_update(secret).chain_update(round.to_be_bytes()).finalize();
        // 只取低 5 位里落在范围内的，保证每个字符机会相同
        text.extend(block.iter().filter_map(|b| ALPHABET.get((b & 31) as usize)).map(|c| *c as char));
        if text.len() >= LENGTH && is_strong(&text[text.len() - LENGTH..]) {
            break;
        }
    }
    group(&text[text.len() - LENGTH..])
}

fn group(text: &str) -> String {
    text.as_bytes().chunks(4).map(|c| std::str::from_utf8(c).unwrap()).collect::<Vec<_>>().join("-")
}

fn plain(code: &str) -> Option<String> {
    let text: String =
        code.chars().filter(|c| !c.is_whitespace() && *c != '-').map(|c| c.to_ascii_uppercase()).collect();
    (text.len() == LENGTH && text.bytes().all(|b| ALPHABET.contains(&b))).then_some(text)
}

/// 手抄时大小写和横线写错也认；不是生成的内容原样返回。
pub fn tidy(code: &str) -> String {
    plain(code).map_or_else(|| code.trim().to_string(), |text| group(&text))
}

pub fn is_strong(code: &str) -> bool {
    plain(code).is_some_and(|text| text.bytes().collect::<std::collections::HashSet<_>>().len() >= 7)
}

pub fn key(purpose: &str, code: &str) -> [u8; 32] {
    Sha256::new().chain_update(purpose).chain_update(tidy(code)).finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes() {
        let code = generate();
        assert!(is_strong(&code));
        assert_ne!(code, generate());
        assert_eq!(tidy(&format!(" {} ", code.to_lowercase().replace('-', " "))), code);
        assert_eq!(tidy(" 我的 code "), "我的 code");
        assert_eq!(from_secret(b"x"), from_secret(b"x"));
        assert_ne!(from_secret(b"x"), from_secret(b"y"));
        assert!((0..500u32).all(|n| is_strong(&from_secret(&n.to_be_bytes()))));
        for weak in ["", "123456", "AAAAAAAAAAAAAAAAAAAA", "ABABABABABABABABABAB", &code[1..]] {
            assert!(!is_strong(weak), "{weak}");
        }
    }
}
