//! 115 网盘 downurl 的 RSA-1024 加解密（牛二 bundle `NH` / `OH` 的 Rust 移植）。
//!
//! 算法（已用 Node 跑 bundle 原函数逐项核对，见单测）：
//! - 模数 `Cs0` 是 1024 bit RSA 模数（256 位十六进制），指数 `Rs0 = 65537`。
//! - `JDt`：117 字节明文块 → 128 字节 PKCS#1 v1.5 式块
//!   `[0x00][0x02 × (126-len)][0x00][数据]`，填充字节恒为 `0x02`（非随机），
//!   所以加密是确定性的——同一输入同一输出，可直接比对 Node 的结果。
//! - `NH`（加密，客户端 → 服务端）：明文 UTF-8 → `RH(明文, KEY1)` → 反转 →
//!   `RH(·, KEY2)` → 前面补 16 个零字节 → 每 117 字节一块 JDt + 模幂 → base64。
//! - `OH`（解密，服务端 → 客户端）：base64 解码 → 每 128 字节一块模幂 →
//!   `Ns0`（去前导零）→ 按第一个 `0x00` 剥 PKCS#1 填充 → 拼回 `c` →
//!   `KDt(c[0..16], 12)` 得 12 字节流密钥 → `RH(c[16..], 流密钥)` → 反转 →
//!   `RH(·, KEY1)` → UTF-8 解码。注意 NH 与 OH **不是互逆**：NH 用固定
//!   `KEY2`，OH 用 `KDt(IV)` 派生的流密钥——服务端回包用私钥签，客户端
//!   用公钥验；没有真实服务端回包就验不了 OH 全程，见 `oh_decrypt` 注释。
//! - `KDt` / `RH`：`Ts0` 字节表（144 字节，见下）+ XOR 流；`RH` 是自逆的。
//!   `Ts0` 越界下标在 JS 里是 `undefined`，算术里按 0 计——`ts0()` 如实复现。
//!
//! 引用：`docs/research/webhome-pan-drives-research.md` §三 1.3。

use crate::error::{PluginError, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use crypto_bigint::BoxedUint;
use rsa::{hazmat::rsa_encrypt, PublicKey};

fn invalid(msg: impl Into<String>) -> PluginError {
    PluginError::invalid(msg.into())
}

/// `Ts0`：115 加解密的 XOR 流字节表（144 字节，从牛二 bundle 原样抠出）。
const TS0: [u8; 144] = [
    240, 229, 105, 174, 191, 220, 191, 138, 26, 69, 232, 190,
    125, 166, 115, 184, 222, 143, 231, 196, 69, 218, 134, 196,
    155, 100, 139, 20, 106, 180, 241, 170, 56, 1, 53, 158,
    38, 105, 44, 134, 0, 107, 79, 165, 54, 52, 98, 166,
    42, 150, 104, 24, 242, 74, 253, 189, 107, 151, 143, 77,
    143, 137, 19, 183, 108, 142, 147, 237, 14, 13, 72, 62,
    215, 47, 136, 216, 254, 254, 126, 134, 80, 149, 79, 209,
    235, 131, 38, 52, 219, 102, 123, 156, 126, 157, 122, 129,
    50, 234, 182, 51, 222, 58, 169, 89, 52, 102, 59, 170,
    186, 129, 96, 72, 185, 213, 129, 156, 248, 108, 132, 119,
    255, 84, 120, 38, 95, 190, 232, 30, 54, 159, 52, 128,
    92, 69, 44, 155, 118, 213, 27, 143, 204, 195, 184, 245,
];

/// RSA 模数 `Cs0`（1024 bit，256 位十六进制，从牛二 bundle 原样抠出）。
const CS0_HEX: &str = "8686980c0f5a24c4b9d43020cd2c22703ff3f450756529058b1cf88f09b8602136477198a6e2683149659bd122c33592fdb5ad47944ad1ea4d36c6b172aad6338c3bb6ac6227502d010993ac967d1aef00f0c8e038de2e4d3bc2ec368af2e9f10a6f1eda4f7262f136420c07c331b871bf139f74f3010e3c4fe57df3afb71683";

/// NH 的第一层 XOR 密钥（4 字节，固定）。
const KEY1: [u8; 4] = [141, 165, 165, 141];

/// NH 的第二层 XOR 密钥（12 字节，固定）。
const KEY2: [u8; 12] = [120, 6, 173, 76, 51, 134, 93, 24, 76, 1, 63, 70];

/// RSA 块大小（字节）。
const RSA_BLOCK: usize = 128;
/// 每块明文最大长度（PKCS#1 v1.5 式，留 11 字节给填充头）。
const RSA_PLAIN_MAX: usize = 117;

/// `Ts0` 查表：下标越界时返回 0（JS `undefined` 在算术里按 0 计）。
fn ts0(idx: i64) -> u8 {
    if idx < 0 {
        return 0;
    }
    TS0.get(idx as usize).copied().unwrap_or(0)
}

/// `KDt`：由 `e` 派生 `t` 字节的流密钥。
/// `c[m] = Ts0[l] ^ ((e[m] + Ts0[d]) & 255)`，`l` 从 `t*(t-1)` 起每步减 `t`，
/// `d` 从 0 起每步加 `t`。`e[m]` 或 `Ts0[d]` 缺失时该项为 0。
fn kdt(e: &[u8], t: usize) -> Vec<u8> {
    let mut c = vec![0u8; t];
    let mut l: i64 = (t as i64) * (t as i64 - 1);
    let mut d: i64 = 0;
    for m in 0..t {
        let g = match (e.get(m).copied(), TS0.get(d as usize).copied()) {
            (Some(ev), Some(tv)) => ev.wrapping_add(tv),
            _ => 0,
        };
        c[m] = ts0(l) ^ g;
        l -= t as i64;
        d += t as i64;
    }
    c
}

/// `RH`：XOR。先处理前 `len & 3` 个字节（与密钥前同样多字节异或），
/// 其余按密钥长度分块、每块从密钥头重新异或。自逆：`RH(RH(x, k), k) == x`。
fn rh_xor(data: &[u8], key: &[u8]) -> Vec<u8> {
    if key.is_empty() {
        return data.to_vec();
    }
    let mut out = vec![0u8; data.len()];
    let head = data.len() & 3;
    for i in 0..head {
        out[i] = data[i] ^ key[i];
    }
    let mut pos = head;
    while pos < data.len() {
        let chunk = (data.len() - pos).min(key.len());
        for i in 0..chunk {
            out[pos + i] = data[pos + i] ^ key[i];
        }
        pos += chunk;
    }
    out
}

/// `JDt`：明文块（≤117 字节）→ 128 字节 PKCS#1 v1.5 式块。
fn jdt_pad(chunk: &[u8]) -> [u8; RSA_BLOCK] {
    debug_assert!(chunk.len() <= RSA_PLAIN_MAX);
    let mut block = [0u8; RSA_BLOCK];
    // block[0] = 0x00（默认）；block[1..128-len-1] 填 0x02；
    // block[128-len-1] = 0x00（分隔符，默认就是 0）；数据放最后 len 字节。
    for b in block.iter_mut().take(RSA_BLOCK - chunk.len() - 1).skip(1) {
        *b = 2;
    }
    block[RSA_BLOCK - chunk.len()..].copy_from_slice(chunk);
    block
}

/// 构造 115 的 RSA 公钥（模数 `Cs0`，指数 65537）。
fn public_key() -> Result<PublicKey> {
    let n_bytes = hex_to_bytes(CS0_HEX);
    let n = BoxedUint::from_be_slice(&n_bytes, 1024)
        .map_err(|_| invalid("115 RSA 模数无效"))?;
    // 指数 65537 = 0x10001（大端 3 字节）。
    let e = BoxedUint::from_be_slice(&[1, 0, 1], 17)
        .map_err(|_| invalid("115 RSA 指数无效"))?;
    PublicKey::new(n, e).map_err(|_| invalid("115 RSA 公钥无效"))
}

fn hex_to_bytes(hex: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(hex.len() / 2);
    let bytes = hex.as_bytes();
    let mut i = 0;
    while i + 1 < bytes.len() {
        let hi = (bytes[i] as char).to_digit(16).unwrap_or(0) as u8;
        let lo = (bytes[i + 1] as char).to_digit(16).unwrap_or(0) as u8;
        out.push((hi << 4) | lo);
        i += 2;
    }
    out
}

/// 裸 RSA 模幂：`msg ^ e mod n`（不套 padding），输入/输出均为 128 字节大端。
fn modexp(msg: &[u8; RSA_BLOCK]) -> Result<[u8; RSA_BLOCK]> {
    let key = public_key()?;
    let m = BoxedUint::from_be_slice(msg, 1024)
        .map_err(|_| invalid("115 RSA 消息无效"))?;
    let c = rsa_encrypt(&key, &m).map_err(|_| invalid("115 RSA 加密失败"))?;
    let bytes = c.to_be_bytes();
    let mut out = [0u8; RSA_BLOCK];
    let start = RSA_BLOCK - bytes.len().min(RSA_BLOCK);
    out[start..].copy_from_slice(&bytes[..bytes.len().min(RSA_BLOCK)]);
    Ok(out)
}

/// `Ns0`：大端字节 → BigInt（去前导零后的字节再转回，即 `Os0` 的逆操作在
/// 字节层面的等价：把 128 字节块当大整数读出来，去掉前导 0x00 后返回剩余字节）。
/// 这里直接对字节操作：去掉前导零，返回剩余部分（全零时返回空）。
fn strip_leading_zeros(bytes: &[u8]) -> &[u8] {
    let mut i = 0;
    while i < bytes.len() && bytes[i] == 0 {
        i += 1;
    }
    &bytes[i..]
}

/// `NH`：加密明文（JSON 字符串）→ base64。确定性输出，可直接比对。
pub fn nh_encrypt(plaintext: &str) -> Result<String> {
    let o = plaintext.as_bytes();
    // c = [0 × 16] + RH(reverse(RH(o, KEY1)), KEY2)
    let step1 = rh_xor(o, &KEY1);
    let mut step2 = step1;
    step2.reverse();
    let step3 = rh_xor(&step2, &KEY2);
    let mut c = vec![0u8; 16 + step3.len()];
    c[16..].copy_from_slice(&step3);
    // 每 117 字节一块 JDt + 模幂
    let nblocks = c.len().div_ceil(RSA_PLAIN_MAX);
    let mut out = vec![0u8; nblocks * RSA_BLOCK];
    for (i, chunk) in c.chunks(RSA_PLAIN_MAX).enumerate() {
        let block = jdt_pad(chunk);
        let enc = modexp(&block)?;
        out[i * RSA_BLOCK..(i + 1) * RSA_BLOCK].copy_from_slice(&enc);
    }
    Ok(B64.encode(out))
}

/// `OH`：解密服务端回包的 base64 `data` → JSON 字符串。
/// **未用真实服务端回包验过全程**（服务端用私钥签，客户端只凭公钥验；
/// 没有 115 账号的真实回包就造不出合法的测试向量）。结构已按 bundle 的
/// `OH` 逐行复现：模幂 → 去前导零 → 按第一个 `0x00` 剥填充 → `KDt` 派生
/// 流密钥 → `RH` → 反转 → `RH(KEY1)` → UTF-8 解码。真机测 115 分享链时
/// 若解密失败，优先怀疑这一层。
pub fn oh_decrypt(ciphertext_b64: &str) -> Result<String> {
    let raw = B64
        .decode(ciphertext_b64.trim())
        .map_err(|_| invalid("115 回包 base64 解码失败"))?;
    if raw.is_empty() || raw.len() % RSA_BLOCK != 0 {
        return Err(invalid("115 回包长度不是 128 的倍数"));
    }
    let mut c: Vec<u8> = Vec::new();
    for chunk in raw.chunks_exact(RSA_BLOCK) {
        let mut block = [0u8; RSA_BLOCK];
        block.copy_from_slice(chunk);
        let dec = modexp(&block)?;
        // Ns0：去前导零（JDt 块首的 0x00 被去掉），再按第一个 0x00 剥填充。
        let stripped = strip_leading_zeros(&dec);
        let sep = stripped
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| invalid("115 回包填充格式不对"))?;
        c.extend_from_slice(&stripped[sep + 1..]);
    }
    if c.len() < 16 {
        return Err(invalid("115 回包太短"));
    }
    let keystream = kdt(&c[..16], 12);
    let mut d = rh_xor(&c[16..], &keystream);
    d.reverse();
    let plain = rh_xor(&d, &KEY1);
    String::from_utf8(plain).map_err(|_| invalid("115 回包不是有效 UTF-8"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kdt_matches_bundle() {
    assert_eq!(kdt(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], 12), vec![172, 130, 33, 20, 193, 88, 88, 193, 20, 33, 130, 172]);
    assert_eq!(kdt(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], 4), vec![141, 165, 165, 141]);
    assert_eq!(kdt(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], 16), vec![240, 222, 56, 42, 108, 80, 50, 143, 143, 50, 80, 108, 42, 56, 222, 240]);
    assert_eq!(kdt(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16], 12), vec![173, 128, 36, 24, 196, 66, 81, 217, 29, 95, 119, 152]);
    assert_eq!(kdt(&[255, 255, 255, 255], 4), vec![146, 164, 166, 140]);
    }

    #[test]
    fn rh_matches_bundle() {
    assert_eq!(rh_xor(&[10, 20, 30, 40, 50], &[1, 2, 3]), vec![11, 21, 28, 43, 51]);
    assert_eq!(rh_xor(&[10, 20, 30, 40, 50], &[1, 2, 3, 4, 5]), vec![11, 21, 28, 43, 54]);
    assert_eq!(rh_xor(&[1, 2, 3, 4, 5, 6, 7, 8], &[255, 0, 128]), vec![254, 2, 131, 251, 5, 134, 248, 8]);
    assert_eq!(rh_xor(&[0, 0, 0, 0], &[1, 1, 1, 1]), vec![1, 1, 1, 1]);
    }

    #[test]
    fn nh_matches_bundle() {
        assert_eq!(nh_encrypt("{\"share_code\":\"abc123\",\"receive_code\":\"\",\"file_id\":12345}").unwrap(), "DE21iheNiDhd+/d0ZB2t/buWu6jd5OCLiYfcgMJiEbtciUCa1yF0gDL7pvVVGMVu8JnFfRcXsESbpMuzQhPT80yIwvoGbwPt2y7UFiPQGfnl3u/LW/Nf648ArG44P81hNEaMFInu9j/YnS0S6krbYVvBkwEEGHi0O9h+rFPOQ/U=");
        assert_eq!(nh_encrypt("{\"share_code\":\"xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\",\"receive_code\":\"pwd1\",\"file_id\":1}").unwrap(), "ei+fwl+bMeqvM0VXF9+GT5DqS2z/x6deZP7oTm5YsY34/tRnHPrCl4mwVoLZtjKku5fOyIspXoni+7oZtKXlobEEsv64FJ8yn6/dRwco5DHzkOa73dlhLmmuCc/jowwrFhOQozT852x7tYS2OmMSTT+YDhZCIJGXlye35ZzvEk0=");
        assert_eq!(nh_encrypt("{\"pickcode\":\"abc\"}").unwrap(), "Yh9WU41Eh1K3HugApZGRhPhHYaf1qR/J8G/Lmlz7KXV9OhleWQZMdaIX4MxGZUjJBbHjOxSEzRk3EV8sMREIcin//zKOpbYmn78rkZkT1wwMHR8BQ4v5E5jL7eLMhcO+DpgjQ86V54m0dEi5zZaKV9i2JMsHbvBshK6RhjwQKCQ=");
        assert_eq!(nh_encrypt("hello").unwrap(), "Wo2FTEiVl+yLT5jEa7WFXGGv3MB3xw6JyYb1bNdV6cJ+5NOORITtM2c6selLnjMH8mnV7DHqVy1G0Fap5h9P4yTXbN/UTVxgC2UlNLVDMFppR5IlsO5YhGxjySir1KYfEywul2eT7Wb9vv46KNUoniKP87v7ezAnU+FAJhbxu8w=");
        assert_eq!(nh_encrypt("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap(), "BGnNQRh4Hj1rMC2dcntSdAYk0w32rYvlBLKsl4A0V77GXWHZhci0b0ebN9Ie1XxRfKkv8oOqbvEIRZnHivAPgFgBgMi/QKP+7mPR8rYp7o/mP5375TG2Gsh+p+mzEXP4IKuLN4iaQzkvI+GnV7H2O6ejdTUc/Vb8/gPC+1osnBo=");
        assert_eq!(nh_encrypt("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap(), "gtc1X+60hLoCH1bo2ACWiB7MlioJy9Q95ljHWan25qKGjM97OG1z5ULYTrbTefPgLWCKPEVsJiJwha1fF9X5+CevAYo3apUrCI8LBZOUsmAai+6GvuzczX0Birm1NMjNXNvpCpu/SHCNpyxmBAas868dJ+t/zCQWxNaxJez7a/4=");
        assert_eq!(nh_encrypt("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap(), "gtc1X+60hLoCH1bo2ACWiB7MlioJy9Q95ljHWan25qKGjM97OG1z5ULYTrbTefPgLWCKPEVsJiJwha1fF9X5+CevAYo3apUrCI8LBZOUsmAai+6GvuzczX0Birm1NMjNXNvpCpu/SHCNpyxmBAas868dJ+t/zCQWxNaxJez7a/5mTCjI640LLyQ5fW3EQOOyRtDwtM4FodjAAPub95yhAzC1cFTb/EzuSmfHnZj7OohY0SfWrC2rrBwAwbBoVvHT8T9J1yplt0vCYze9PPtkC94HWmbhCnY93BWfqC3aiA048F7+2gML6wtUi8xeht1YYIT1TY5uJUu9v13Is/lrvw==");
        assert_eq!(nh_encrypt("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap(), "fgF00iScYEwIiCuO8X69bK4dhgfLWxR2tx5AkrSv8TG8V1PrOy8bwcyLYmicjI6ubKXDoq9Yq9oKgfLa8Uws3L1MEm45mjuCDBlFtMhErvAF4cL+jPPfD/3H9Qlw9YDc8Vfo9f5KTlOml6UQE5eZQlpBhPm91xKM4QmrcWbn8V8ss4MBSxUdlkIuf7LeqGoIt4gO1zCtN8HNfdnqO2YOwgsVoYWh9fqVeQ8LDuUE7TqZvOtwWXnonDX9ixFLkEnIJ8VCced+0XJ3gXk2n6YeQaNBZj/eAoTlshiLyPJ06vug86+4NCnfjR7X3yfyU7f9LfjnrVj0SoEPudYuBTi5Sw==");
        assert_eq!(nh_encrypt("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap(), "hSP1CNRNVuoww1gwiSJF1W4bXE+PEHyx3OB6o+h6DwpiAFSObfJ4r6bahiCsqiNsg8fT7P2euSjxRjDmeBovPWlhIkolk6fy2jixhPOx/BaQvuNgOrBprqhHKFZxMRjxqIHeqR98DyQ/R74EzULz2oudHRVOCeGiosErPPGFZ2aF7BP5aeZaCJEaFySKykkfVY3qH28Zo7vRxLxRdq6Y/poh78VsvbEJN64tA0+iJeHueEUCR6OGxwHJpcVTkOMgL39MOv0GgCnWRngpxcniVsTukb8WFVXqLtXoW+PBYK2kQYvsdIA2YiitdYQqDRZQD/v5lSBgoF+hQZ5pkz1yWQ==");
        assert_eq!(nh_encrypt("").unwrap(), "gss8BiTOuTPZ6/P8OXHFi87fPxOuUVzEr8cek9pV7LavJ3JiXqIcPr6JNVtIMg8wOP89zPrG5/q8cHRufHEnfzVoMYPEAQrHob6eQ5zUOQcV8hurvDYP96LTEimD8tMwAVd2SeCOUShASNSSOz4pb3DpZwJUzuCs7P/zjvlQOiM=");
    }

    #[test]
    fn jdt_block_shape() {
        let block = jdt_pad(b"hi");
        assert_eq!(block[0], 0);
        assert!(block[1..125].iter().all(|&b| b == 2));
        assert_eq!(block[125], 0);
        assert_eq!(&block[126..], b"hi");
    }

    #[test]
    fn rh_is_own_inverse() {
        let data = b"hello world, this is a test";
        let key = [1u8, 2, 3, 4, 5];
        assert_eq!(rh_xor(&rh_xor(data, &key), &key), data.to_vec());
    }
}
